//! Projection of the raw URL map into view nodes: ID folding, merging,
//! filtering, and sibling sorting.

use std::collections::BTreeMap;
use std::time::Instant;

use super::{SortDirection, TreeFilter, TreeSortField, ViewNode, ViewNodeKey};
use crate::url::{ID_FOLD_THRESHOLD, PathSegmentPattern, classify_id_segment};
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
    let projection = Projection {
        map,
        filter,
        sort,
        direction,
    };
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
        let key = ViewNodeKey {
            origin: origin.clone(),
            path: Vec::new(),
        };
        if let Some(root) = projection.node(key, vec![root_id], 0) {
            roots.push(root);
        }
    }
    sort_siblings(&mut roots, sort, direction);
    roots
}

struct Projection<'a> {
    map: &'a UrlMap,
    filter: &'a TreeFilter,
    sort: TreeSortField,
    direction: SortDirection,
}

impl Projection<'_> {
    fn node(
        &self,
        key: ViewNodeKey,
        raw_node_ids: Vec<NodeId>,
        folded_count: usize,
    ) -> Option<ViewNode> {
        let sources = raw_node_ids.iter().filter_map(|&id| self.map.node(id));
        let is_folded_id = folded_count != 0;
        let (direct, subtree, created_at) = projected_stats(sources.clone(), is_folded_id)?;
        if !self.filter.matches(&subtree) {
            return None;
        }

        let mut grouped = BTreeMap::new();
        for raw in sources {
            for (segment, &child_id) in &raw.children {
                grouped
                    .entry(segment.as_str())
                    .or_insert_with(Vec::new)
                    .push(child_id);
            }
        }
        let had_children = !grouped.is_empty();
        let children = self.children(&key, grouped);
        // Different descendants may satisfy different parts of a compound
        // filter. Keep an empty branch only when the parent itself matches.
        if had_children
            && children.is_empty()
            && (direct.request_count == 0 || !self.filter.matches(&direct))
        {
            return None;
        }

        Some(ViewNode {
            label: key.row_label(),
            depth: key.path.len(),
            is_origin: key.path.is_empty(),
            key,
            is_folded_id,
            folded_count,
            direct,
            subtree,
            created_at,
            raw_node_ids,
            children,
        })
    }

    fn children(
        &self,
        parent: &ViewNodeKey,
        grouped: BTreeMap<&str, Vec<NodeId>>,
    ) -> Vec<ViewNode> {
        // Count distinct sibling segments before filtering. Several raw paths
        // can share one segment under a previously folded parent.
        let id_count = if self.filter.fold_ids {
            grouped
                .keys()
                .filter(|segment| classify_id_segment(segment).is_some())
                .count()
        } else {
            0
        };
        let mut children = Vec::with_capacity(grouped.len());
        let mut folded = Vec::new();
        for (segment, ids) in grouped {
            if id_count >= ID_FOLD_THRESHOLD && classify_id_segment(segment).is_some() {
                folded.extend(ids);
                continue;
            }
            let key = parent.child(PathSegmentPattern::Literal(segment.to_owned()));
            if let Some(child) = self.node(key, ids, 0) {
                children.push(child);
            }
        }

        if !folded.is_empty()
            && let Some(child) =
                self.node(parent.child(PathSegmentPattern::FoldedId), folded, id_count)
        {
            children.push(child);
        }
        sort_siblings(&mut children, self.sort, self.direction);
        children
    }
}

/// A full build and a live refresh must combine raw nodes in the same order.
fn projected_stats<'a>(
    mut nodes: impl Iterator<Item = &'a MapNode>,
    folded: bool,
) -> Option<(NodeStats, NodeStats, Instant)> {
    let first = nodes.next()?;
    let mut direct = first.direct.clone();
    let mut subtree = first.subtree.clone();
    let mut created_at = first.created_at;
    if folded {
        record_id_kind(first, &mut direct, &mut subtree);
    }
    for node in nodes {
        direct.merge(&node.direct);
        subtree.merge(&node.subtree);
        created_at = created_at.max(node.created_at);
        if folded {
            record_id_kind(node, &mut direct, &mut subtree);
        }
    }
    Some((direct, subtree, created_at))
}

fn record_id_kind(node: &MapNode, direct: &mut NodeStats, subtree: &mut NodeStats) {
    if let Some(kind) = classify_id_segment(&node.segment) {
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
        if version > self.version() || version < self.structure_changed_at || filter.filters_stats()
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
            if let Some((direct, subtree, _)) = projected_stats(sources, node.is_folded_id) {
                node.direct = direct;
                node.subtree = subtree;
            }
            self.refresh_branches(&mut node.children, version, sort, direction);
            changed = true;
        }
        if changed && sort != TreeSortField::Name {
            sort_siblings(nodes, sort, direction);
        }
    }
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
