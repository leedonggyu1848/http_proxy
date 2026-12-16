//! Caching and selection persistence for the Map detail pane's endpoint list.
//!
//! Collects subtree endpoint rows without cloning schemas via
//! [`EndpointSchemas::node_endpoints`], and merges the full [`EndpointSchema`]
//! only for the single selected `(ViewNodeKey, method)` pair.

use http_inspector_app::analysis::endpoint_schema::{EndpointSchema, EndpointSchemas};
use http_inspector_app::analysis::url_map::{ViewNode, ViewNodeKey};
use http_inspector_ui_model::endpoint_view::{
    EndpointRow, collect_roots, default_selection, refresh_metrics,
};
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
    pub(super) paths: usize,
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
    revision: u64,
    selected: Option<usize>,
    merged_index: Option<usize>,
    /// Endpoint named by a history entry, resolved on the next sync.
    restoring: Option<(ViewNodeKey, String)>,
    merged_schema: Option<EndpointSchema>,
}

impl EndpointCache {
    pub(super) fn clear(&mut self) {
        *self = Self::default();
    }

    /// Forces the next sync to rebuild endpoint rows and merged schemas while
    /// keeping the previously selected endpoint key if it survives.
    pub(super) fn invalidate(&mut self) {
        self.version = None;
        self.merged_index = None;
        self.merged_schema = None;
    }

    pub(super) fn restore_selection(&mut self, endpoint: Option<(ViewNodeKey, String)>) {
        self.restoring = endpoint;
    }

    /// The selected `(path, method)` pair, for navigation history.
    pub(super) fn selected_endpoint(&self) -> Option<(ViewNodeKey, String)> {
        self.rows
            .get(self.selected?)
            .map(|row| (row.key.clone(), row.method.clone()))
    }

    pub(super) fn rows(&self) -> &[EndpointRow] {
        &self.rows
    }

    pub(super) fn selected_key(&self) -> Option<&ViewNodeKey> {
        self.rows.get(self.selected?).map(|row| &row.key)
    }

    pub(super) const fn revision(&self) -> u64 {
        self.revision
    }

    pub(super) fn sync_list(
        &mut self,
        node: &ViewNode,
        schemas: &EndpointSchemas,
        stamp: ProjectionStamp,
    ) -> (bool, Option<usize>) {
        self.sync_roots(
            std::slice::from_ref(node),
            Some(&node.key),
            None,
            schemas,
            stamp,
        )
    }

    pub(super) fn sync_multi(
        &mut self,
        roots: &[ViewNode],
        hosts: &BTreeSet<String>,
        schemas: &EndpointSchemas,
        stamp: ProjectionStamp,
    ) -> (bool, Option<usize>) {
        self.sync_roots(roots, None, Some(hosts), schemas, stamp)
    }

    pub(super) fn sync_overview(
        &mut self,
        roots: &[ViewNode],
        schemas: &EndpointSchemas,
        stamp: ProjectionStamp,
    ) -> Option<usize> {
        self.sync_roots(roots, None, None, schemas, stamp).1
    }

    /// Only scan the roots and relocate the selected method on a new projection.
    /// Moving between the overview and the selected path preserves that method.
    fn sync_roots(
        &mut self,
        roots: &[ViewNode],
        node: Option<&ViewNodeKey>,
        hosts: Option<&BTreeSet<String>>,
        schemas: &EndpointSchemas,
        stamp: ProjectionStamp,
    ) -> (bool, Option<usize>) {
        let changed = self.node_key.as_ref() != node || self.hosts.as_ref() != hosts;
        let restore = self.restoring.take();
        if changed || self.stamp != stamp || self.version != Some(schemas.version()) {
            let previous = self
                .selected
                .and_then(|index| self.rows.get(index))
                .map(|row| (row.key.clone(), row.method.clone()));
            let from_overview = self.node_key.is_none() && self.hosts.is_none();
            let keep = !changed
                || (node.is_none() && hosts.is_none())
                || (from_overview && previous.as_ref().is_some_and(|(key, _)| Some(key) == node));
            if !changed
                && self.stamp == stamp
                && self
                    .version
                    .is_some_and(|version| schemas.same_endpoints_since(version))
            {
                refresh_metrics(&mut self.rows, schemas);
            } else {
                self.rows = collect_roots(
                    roots.iter().filter(|root| {
                        hosts.is_none_or(|set| set.contains(root.key.origin.host()))
                    }),
                    schemas,
                );
            }
            self.selected = resolve_selection(&self.rows, !keep, previous.as_ref());
            self.node_key = node.cloned();
            self.hosts = hosts.cloned();
            self.stamp = stamp;
            self.version = Some(schemas.version());
            self.revision = self.revision.wrapping_add(1);
            self.merged_index = None;
            self.merged_schema = None;
        }
        if let Some(endpoint) = restore {
            // History names an endpoint in the destination even if the
            // previous frame showed another node. Resolve against live rows.
            self.selected = resolve_selection(&self.rows, false, Some(&endpoint));
            self.revision = self.revision.wrapping_add(1);
            self.merged_index = None;
            self.merged_schema = None;
        }
        (changed, self.selected)
    }

    /// Merge at most one schema per selection and source revision.
    pub(super) fn sync_selected(
        &mut self,
        selected: Option<usize>,
        schemas: &EndpointSchemas,
    ) -> Option<SelectedEndpoint<'_>> {
        self.selected = selected;
        let row = self.rows.get(selected?)?;
        if self.merged_index != selected {
            let mut merged = EndpointSchema::default();
            for &id in &row.sources {
                merged.merge(schemas.get(id, &row.method)?);
            }
            self.merged_index = selected;
            self.merged_schema = Some(merged);
        }
        Some(SelectedEndpoint {
            key: &row.key,
            method: &row.method,
            schema: self.merged_schema.as_ref()?,
            paths: row.sources.len(),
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
