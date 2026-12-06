//! Caching and selection persistence for the Map detail pane's endpoint list.
//!
//! Collects subtree endpoint rows without cloning schemas via
//! [`EndpointSchemas::node_endpoints`], and merges the full [`EndpointSchema`]
//! only for the single selected `(ViewNodeKey, method)` pair.

use http_inspector_app::analysis::endpoint_schema::{EndpointSchema, EndpointSchemas};
use http_inspector_app::analysis::url_map::{NodeId, ViewNode, ViewNodeKey};
use http_inspector_ui_model::endpoint_view::{EndpointRow, collect, default_selection};

/// Identifies which projected tree snapshot the cached endpoint list came from.
#[derive(Clone, Copy, Default, Eq, PartialEq)]
pub(super) struct ProjectionStamp {
    pub(super) generation: u64,
    pub(super) unfiltered: bool,
}

/// Borrowed view of the single selected endpoint passed to the document section.
pub(super) struct SelectedEndpoint<'a> {
    pub(super) key: &'a ViewNodeKey,
    pub(super) method: &'a str,
    pub(super) schema: &'a EndpointSchema,
}

/// Subtree endpoint list, persisted selection key, and merged schema for the
/// single selected endpoint.
#[derive(Default)]
pub(super) struct EndpointCache {
    node_key: Option<ViewNodeKey>,
    stamp: ProjectionStamp,
    version: Option<u64>,
    rows: Vec<EndpointRow>,
    selected_endpoint: Option<(ViewNodeKey, String)>,
    merged_key: Option<(ViewNodeKey, String)>,
    merged_stamp: ProjectionStamp,
    merged_version: Option<u64>,
    merged_schema: Option<EndpointSchema>,
}

impl EndpointCache {
    pub(super) fn clear(&mut self) {
        *self = Self::default();
    }

    pub(super) fn rows(&self) -> &[EndpointRow] {
        &self.rows
    }

    /// Rebuilds the cached subtree list when the selected node, projection, or
    /// schema store version changed. Returns `(node_changed, selected_index)`.
    pub(super) fn sync_list(
        &mut self,
        node: &ViewNode,
        schemas: &EndpointSchemas,
        stamp: ProjectionStamp,
    ) -> (bool, Option<usize>) {
        let node_changed = self.node_key.as_ref() != Some(&node.key);
        let fresh = !node_changed && self.stamp == stamp && self.version == Some(schemas.version());
        if !fresh {
            self.node_key = Some(node.key.clone());
            self.stamp = stamp;
            self.version = Some(schemas.version());
            self.rows = collect(node, schemas);
        }
        let selected_idx =
            resolve_selection(&self.rows, node_changed, self.selected_endpoint.as_ref());
        (node_changed, selected_idx)
    }

    /// Persists the active `(ViewNodeKey, method)` for `selected_idx` and merges
    /// its schema if not already cached for the current projection and version.
    pub(super) fn sync_selected(
        &mut self,
        node: &ViewNode,
        selected_idx: Option<usize>,
        schemas: &EndpointSchemas,
        stamp: ProjectionStamp,
    ) -> Option<SelectedEndpoint<'_>> {
        let Some(idx) = selected_idx else {
            self.selected_endpoint = None;
            return None;
        };
        let row = self.rows.get(idx)?;
        self.selected_endpoint = Some((row.key.clone(), row.method.clone()));

        let needs_merge = self
            .merged_key
            .as_ref()
            .is_none_or(|(key, method)| key != &row.key || method != &row.method)
            || self.merged_stamp != stamp
            || self.merged_version != Some(schemas.version());
        if needs_merge {
            self.merged_key = Some((row.key.clone(), row.method.clone()));
            self.merged_stamp = stamp;
            self.merged_version = Some(schemas.version());
            self.merged_schema = find_descendant(node, &row.key)
                .and_then(|target| merge_method(&target.raw_node_ids, &row.method, schemas));
        }
        let row = self.rows.get(idx)?;
        let schema = self.merged_schema.as_ref()?;
        Some(SelectedEndpoint {
            key: &row.key,
            method: &row.method,
            schema,
        })
    }
}

/// Resolves which row in `rows` should be selected: resets to the default
/// (most requested) row when the tree node changes or the previous selection
/// disappears, and keeps the same `(ViewNodeKey, method)` otherwise.
pub(super) fn resolve_selection(
    rows: &[EndpointRow],
    node_changed: bool,
    current: Option<&(ViewNodeKey, String)>,
) -> Option<usize> {
    if rows.is_empty() {
        return None;
    }
    if !node_changed
        && let Some((key, method)) = current
        && let Some(idx) = rows
            .iter()
            .position(|row| &row.key == key && row.method == *method)
    {
        return Some(idx);
    }
    default_selection(rows)
}

fn find_descendant<'a>(node: &'a ViewNode, key: &ViewNodeKey) -> Option<&'a ViewNode> {
    if &node.key == key {
        return Some(node);
    }
    let mut stack: Vec<&'a ViewNode> = node.children.iter().collect();
    while let Some(current) = stack.pop() {
        if &current.key == key {
            return Some(current);
        }
        stack.extend(current.children.iter());
    }
    None
}

fn merge_method(
    raw_node_ids: &[NodeId],
    method: &str,
    schemas: &EndpointSchemas,
) -> Option<EndpointSchema> {
    let mut merged: Option<EndpointSchema> = None;
    for &id in raw_node_ids {
        for (observed, schema) in schemas.node_endpoints(id) {
            if observed == method {
                merged
                    .get_or_insert_with(EndpointSchema::default)
                    .merge(schema);
            }
        }
    }
    merged
}
