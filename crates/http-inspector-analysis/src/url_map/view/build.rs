//! Projection of the raw URL map into view nodes: ID folding, merging,
//! filtering, and sibling sorting.

use std::collections::BTreeMap;
use std::time::Instant;

use super::{SortDirection, TreeFilter, TreeSortField, ViewNode, ViewNodeKey};
use crate::url::{
    ID_FOLD_THRESHOLD, PathSegmentPattern, classify_id_segment, percent_decode_display,
};
use crate::url_map::stats::NodeStats;
use crate::url_map::tree::{MapNode, NodeId, UrlMap};

/// Builds the projected tree roots from `map` applying ID folding, filters, and sorting.
#[must_use]
pub fn build_view_roots(
    map: &UrlMap,
    filter: &TreeFilter,
    sort: TreeSortField,
    direction: SortDirection,
) -> Vec<ViewNode> {
    let host_needle = filter.host_query.trim().to_ascii_lowercase();
    let mut roots = Vec::new();
    for (origin, &root_id) in map.origins() {
        if !host_needle.is_empty()
            && !origin
                .to_string()
                .to_ascii_lowercase()
                .contains(&host_needle)
        {
            continue;
        }
        let Some(root_node) = map.node(root_id) else {
            continue;
        };
        let key = ViewNodeKey {
            origin: origin.clone(),
            path: Vec::new(),
        };
        let spec = MergeSpec {
            key,
            depth: 0,
            folded_count: None,
            fold_ids: filter.fold_ids,
        };
        let mut view = build_merged_node(map, &[root_id], spec);
        view.label = origin.to_string();
        view.is_origin = true;
        view.created_at = root_node.created_at;
        if let Some(filtered) = filter_and_sort_node(view, filter, sort, direction) {
            roots.push(filtered);
        }
    }
    sort_siblings(&mut roots, sort, direction);
    roots
}

#[derive(Clone)]
struct MergeSpec {
    key: ViewNodeKey,
    depth: usize,
    folded_count: Option<usize>,
    fold_ids: bool,
}

fn build_single_node(map: &UrlMap, raw_id: NodeId, spec: MergeSpec) -> Option<ViewNode> {
    let raw = map.node(raw_id)?;
    let is_folded_id = spec.folded_count.is_some();
    let folded_count = spec.folded_count.unwrap_or(0);
    let mut direct = raw.direct.clone();
    let mut subtree = raw.subtree.clone();
    if is_folded_id && let Some(kind) = classify_id_segment(&raw.segment) {
        let _ = direct.observed_id_kinds.insert(kind);
        let _ = subtree.observed_id_kinds.insert(kind);
    }
    let children = if raw.children.is_empty() {
        Vec::new()
    } else {
        let mut grouped: BTreeMap<&str, Vec<NodeId>> = BTreeMap::new();
        for (segment, &child_id) in &raw.children {
            grouped.entry(segment.as_str()).or_default().push(child_id);
        }
        build_projected_children(map, &spec.key, spec.depth, spec.fold_ids, grouped)
    };
    let label = spec.key.row_label();
    Some(ViewNode {
        key: spec.key,
        label,
        depth: spec.depth,
        is_origin: spec.depth == 0,
        is_folded_id,
        folded_count,
        direct,
        subtree,
        created_at: raw.created_at,
        raw_node_ids: vec![raw_id],
        children,
    })
}

fn build_merged_node(map: &UrlMap, raw_ids: &[NodeId], spec: MergeSpec) -> ViewNode {
    if let [only_id] = raw_ids
        && let Some(single) = build_single_node(map, *only_id, spec.clone())
    {
        return single;
    }

    let is_folded_id = spec.folded_count.is_some();
    let folded_count = spec.folded_count.unwrap_or(0);
    let mut direct = NodeStats::default();
    let mut subtree = NodeStats::default();
    let mut newest = Instant::now();
    let mut first_time = true;

    let mut children_by_segment: BTreeMap<&str, Vec<NodeId>> = BTreeMap::new();
    for &raw_id in raw_ids {
        let Some(raw) = map.node(raw_id) else {
            continue;
        };
        merge_stats(&mut direct, &mut subtree, raw, is_folded_id);
        if first_time || raw.created_at > newest {
            newest = raw.created_at;
            first_time = false;
        }
        for (segment, &child_id) in &raw.children {
            children_by_segment
                .entry(segment.as_str())
                .or_default()
                .push(child_id);
        }
    }

    let children = build_projected_children(
        map,
        &spec.key,
        spec.depth,
        spec.fold_ids,
        children_by_segment,
    );
    let label = spec.key.row_label();
    ViewNode {
        key: spec.key,
        label,
        depth: spec.depth,
        is_origin: spec.depth == 0,
        is_folded_id,
        folded_count,
        direct,
        subtree,
        created_at: newest,
        raw_node_ids: raw_ids.to_vec(),
        children,
    }
}

fn merge_stats(direct: &mut NodeStats, subtree: &mut NodeStats, raw: &MapNode, folded: bool) {
    direct.merge(&raw.direct);
    subtree.merge(&raw.subtree);
    if folded && let Some(kind) = classify_id_segment(&raw.segment) {
        let _ = direct.observed_id_kinds.insert(kind);
        let _ = subtree.observed_id_kinds.insert(kind);
    }
}

impl UrlMap {
    /// Refresh a projection built with the same filter and sort since `version`.
    /// Returns false without modifying the roots if paths may have entered or left
    /// the projection. In that case the caller must use [`build_view_roots`].
    #[must_use]
    pub fn refresh_view_stats(
        &self,
        roots: &mut [ViewNode],
        version: u64,
        filter: &TreeFilter,
        sort: TreeSortField,
        direction: SortDirection,
    ) -> bool {
        if version > self.version()
            || version < self.structure_changed_at
            || filter.status != super::StatusFilter::All
            || filter.content_type != super::ContentTypeFilter::All
            || filter.party != super::PartyFilter::All
        {
            return false;
        }
        self.refresh_branches(roots, version, sort, direction);
        true
    }

    fn refresh_branches(
        &self,
        nodes: &mut [ViewNode],
        version: u64,
        sort: TreeSortField,
        direction: SortDirection,
    ) {
        let mut changed = false;
        for node in &mut *nodes {
            // An observation stamps every ancestor, so an unchanged branch can be skipped.
            let sources = node.raw_node_ids.iter().filter_map(|&id| self.node(id));
            if !sources.clone().any(|raw| raw.changed_at > version) {
                continue;
            }
            node.direct = NodeStats::default();
            node.subtree = NodeStats::default();
            for raw in sources {
                merge_stats(&mut node.direct, &mut node.subtree, raw, node.is_folded_id);
            }
            self.refresh_branches(&mut node.children, version, sort, direction);
            changed = true;
        }
        if changed && sort != TreeSortField::Name {
            sort_siblings(nodes, sort, direction);
        }
    }
}

fn build_projected_children(
    map: &UrlMap,
    parent_key: &ViewNodeKey,
    parent_depth: usize,
    fold_ids: bool,
    children_by_segment: BTreeMap<&str, Vec<NodeId>>,
) -> Vec<ViewNode> {
    let id_count = if fold_ids {
        children_by_segment
            .keys()
            .filter(|seg| classify_id_segment(seg).is_some())
            .count()
    } else {
        0
    };
    let should_fold = fold_ids && id_count >= ID_FOLD_THRESHOLD;

    let mut children = Vec::with_capacity(children_by_segment.len());
    let mut folded_ids_raw = Vec::new();
    for (segment, child_raw_ids) in children_by_segment {
        if should_fold && classify_id_segment(segment).is_some() {
            folded_ids_raw.extend(child_raw_ids);
            continue;
        }
        let mut child_path = parent_key.path.clone();
        child_path.push(PathSegmentPattern::Literal(segment.to_owned()));
        let child_key = ViewNodeKey {
            origin: parent_key.origin.clone(),
            path: child_path,
        };
        let mut child_view = build_merged_node(
            map,
            &child_raw_ids,
            MergeSpec {
                key: child_key,
                depth: parent_depth + 1,
                folded_count: None,
                fold_ids,
            },
        );
        child_view.label = format!("/{}", percent_decode_display(segment));
        children.push(child_view);
    }

    if !folded_ids_raw.is_empty() {
        let mut folded_path = parent_key.path.clone();
        folded_path.push(PathSegmentPattern::FoldedId);
        let folded_key = ViewNodeKey {
            origin: parent_key.origin.clone(),
            path: folded_path,
        };
        let folded_view = build_merged_node(
            map,
            &folded_ids_raw,
            MergeSpec {
                key: folded_key,
                depth: parent_depth + 1,
                folded_count: Some(id_count),
                fold_ids,
            },
        );
        children.push(folded_view);
    }

    children
}

fn stats_match_filter(stats: &NodeStats, filter: &TreeFilter) -> bool {
    filter.status.matches(stats)
        && filter.content_type.matches(stats)
        && filter.party.matches(stats)
}

fn filter_and_sort_node(
    mut node: ViewNode,
    filter: &TreeFilter,
    sort: TreeSortField,
    direction: SortDirection,
) -> Option<ViewNode> {
    if !stats_match_filter(&node.subtree, filter) {
        return None;
    }
    let had_children = !node.children.is_empty();
    let mut kept_children = Vec::with_capacity(node.children.len());
    for child in node.children {
        if let Some(kept) = filter_and_sort_node(child, filter, sort, direction) {
            kept_children.push(kept);
        }
    }
    if kept_children.is_empty()
        && had_children
        && (node.direct.request_count == 0 || !stats_match_filter(&node.direct, filter))
    {
        return None;
    }
    sort_siblings(&mut kept_children, sort, direction);
    node.children = kept_children;
    Some(node)
}

fn sort_siblings(nodes: &mut [ViewNode], sort: TreeSortField, direction: SortDirection) {
    nodes.sort_by(|left, right| {
        let a = &left.subtree;
        let b = &right.subtree;
        let ordered = match sort {
            TreeSortField::Name => direction.apply(left.label.cmp(&right.label)),
            TreeSortField::Requests => direction.apply(a.request_count.cmp(&b.request_count)),
            TreeSortField::Errors => direction.apply(a.status.errors().cmp(&b.status.errors())),
            TreeSortField::ErrorRate => direction.compare_error_rates(
                (a.status.errors(), a.status.completed_http()),
                (b.status.errors(), b.status.completed_http()),
            ),
            TreeSortField::Average => {
                direction.compare_optional(a.avg_duration_micros(), b.avg_duration_micros())
            }
            TreeSortField::Bytes => direction.apply(a.total_bytes.cmp(&b.total_bytes)),
        };
        ordered.then_with(|| left.label.cmp(&right.label))
    });
}
