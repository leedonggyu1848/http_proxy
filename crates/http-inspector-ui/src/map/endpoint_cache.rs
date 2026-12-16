//! Caching and selection persistence for the Map detail pane's endpoint list.
//!
//! Collects subtree endpoint rows without cloning schemas via
//! [`EndpointSchemas::node_endpoints`], and merges the full [`EndpointSchema`]
//! only for the single selected `(ViewNodeKey, method)` pair.

use http_inspector_app::analysis::endpoint_schema::{EndpointSchema, EndpointSchemas};
use http_inspector_app::analysis::url_map::{NodeId, ViewNode, ViewNodeKey};
use http_inspector_ui_model::endpoint_view::{EndpointRow, collect, default_selection};
use std::collections::BTreeSet;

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
    hosts: Option<BTreeSet<String>>,
    stamp: ProjectionStamp,
    version: Option<u64>,
    rows: Vec<EndpointRow>,
    pub(super) selected_endpoint: Option<(ViewNodeKey, String)>,
    restoring_selection: bool,
    merged_key: Option<(ViewNodeKey, String)>,
    merged_stamp: ProjectionStamp,
    merged_version: Option<u64>,
    merged_schema: Option<EndpointSchema>,
}

impl EndpointCache {
    pub(super) fn clear(&mut self) {
        *self = Self::default();
    }

    pub(super) fn restore_selection(&mut self, endpoint: Option<(ViewNodeKey, String)>) {
        self.restoring_selection = endpoint.is_some();
        self.selected_endpoint = endpoint;
    }

    fn selected_index(&mut self, changed: bool) -> Option<usize> {
        // History names an endpoint in the destination, even if the previous
        // frame showed another node. Resolve against the current live rows.
        let restoring = std::mem::take(&mut self.restoring_selection);
        resolve_selection(
            &self.rows,
            changed && !restoring,
            self.selected_endpoint.as_ref(),
        )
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
        let node_changed = self.hosts.is_some() || self.node_key.as_ref() != Some(&node.key);
        let fresh = !node_changed && self.stamp == stamp && self.version == Some(schemas.version());
        if !fresh {
            self.node_key = Some(node.key.clone());
            self.hosts = None;
            self.stamp = stamp;
            self.version = Some(schemas.version());
            self.rows = collect(node, schemas);
        }
        (node_changed, self.selected_index(node_changed))
    }

    pub(super) fn sync_multi(
        &mut self,
        roots: &[ViewNode],
        hosts: &BTreeSet<String>,
        schemas: &EndpointSchemas,
        stamp: ProjectionStamp,
    ) -> (bool, Option<usize>) {
        let changed = self.hosts.as_ref() != Some(hosts);
        if changed || self.stamp != stamp || self.version != Some(schemas.version()) {
            self.hosts = Some(hosts.clone());
            self.node_key = None;
            self.stamp = stamp;
            self.version = Some(schemas.version());
            self.rows = roots
                .iter()
                .filter(|root| hosts.contains(root.key.origin.host()))
                .flat_map(|root| collect(root, schemas))
                .collect();
            self.rows.sort_by(|a, b| {
                b.requests
                    .cmp(&a.requests)
                    .then_with(|| a.key.cmp(&b.key))
                    .then_with(|| a.method.cmp(&b.method))
            });
        }
        (changed, self.selected_index(changed))
    }

    pub(super) fn sync_selected_multi(
        &mut self,
        roots: &[ViewNode],
        selected_idx: Option<usize>,
        schemas: &EndpointSchemas,
        stamp: ProjectionStamp,
    ) -> Option<SelectedEndpoint<'_>> {
        let row = self.rows.get(selected_idx?)?;
        self.selected_endpoint = Some((row.key.clone(), row.method.clone()));
        let needs_merge = self.merged_key.as_ref() != self.selected_endpoint.as_ref()
            || self.merged_stamp != stamp
            || self.merged_version != Some(schemas.version());
        if needs_merge {
            self.merged_key = self.selected_endpoint.clone();
            self.merged_stamp = stamp;
            self.merged_version = Some(schemas.version());
            self.merged_schema = roots
                .iter()
                .find(|root| root.key.origin == row.key.origin)
                .and_then(|root| find_descendant(root, &row.key))
                .and_then(|node| merge_method(&node.raw_node_ids, &row.method, schemas));
        }
        let row = self.rows.get(selected_idx?)?;
        Some(SelectedEndpoint {
            key: &row.key,
            method: &row.method,
            schema: self.merged_schema.as_ref()?,
        })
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
