//! Incremental per-record removal, eviction folding, extrema recomputation,
//! and empty-node pruning for [`UrlMap`].

use std::collections::{BTreeSet, HashSet};

use http_inspector_exchange::RecordId;

use super::{DirectExtrema, NodeId, RecordedEffects, RecordedExchangeEffect, UrlMap};

impl UrlMap {
    /// Marks `id` as evicted from the retained session list.
    ///
    /// Keeps every historical aggregate contributed by `id` intact and folds
    /// its per-record undo metadata into the permanent node baseline so memory
    /// stays bounded by retained records.
    pub fn record_evicted(&mut self, id: RecordId) {
        let Some(effects) = self.recorded.remove(&id) else {
            return;
        };
        for effect in effects.as_slice() {
            if let Some(slot) = self.slot_mut(effect.node_id) {
                let _ = slot.direct_records.remove(&id);
                slot.historical_direct.observe_time(effect.started_at);
                if let Some(micros) = effect.recorded_duration_micros() {
                    slot.historical_direct.observe_duration_micros(micros);
                }
            }
        }
    }

    /// Reverses the recorded effects of every tracked exchange in `ids`,
    /// pruning empty nodes, edges, and unreferenced domains.
    ///
    /// Unknown, duplicate, and already-evicted IDs are ignored without
    /// changing map state or bumping [`UrlMap::version`]. Returns the count
    /// of distinct tracked records removed.
    ///
    /// When a deleted record held a node's current `first_seen`, `last_seen`,
    /// or `max_duration`, recomputing direct extrema scans that node's
    /// remaining retained records once per batch (`O(retained_on_node)`).
    pub fn remove_records(&mut self, ids: &[RecordId]) -> usize {
        if ids.is_empty() {
            return 0;
        }
        let target_ids: HashSet<RecordId> = ids.iter().copied().collect();
        self.remove_record_set(&target_ids)
    }

    pub(crate) fn remove_record_set(&mut self, target_ids: &HashSet<RecordId>) -> usize {
        if target_ids.is_empty() {
            return 0;
        }
        self.pending
            .retain(|entry| !target_ids.contains(&entry.exchange.id()));

        let mut removed_effects: Vec<(RecordId, RecordedEffects)> = Vec::new();
        for &id in target_ids {
            if let Some(effects) = self.recorded.remove(&id) {
                removed_effects.push((id, effects));
            }
        }
        if removed_effects.is_empty() {
            return 0;
        }

        let removed_count = removed_effects.len();
        let mut affected_nodes = BTreeSet::new();
        let mut extrema_dirty = BTreeSet::new();
        let mut touched_hosts = BTreeSet::new();
        let mut topology_changed = false;

        for (id, effects) in removed_effects {
            for effect in effects.as_slice() {
                if let Some(slot) = self.slot_mut(effect.node_id) {
                    let _ = slot.direct_records.remove(&id);
                    if effect_touches_direct_extrema(&slot.node.direct, effect) {
                        let _ = extrema_dirty.insert(effect.node_id);
                    }
                }
                let _ = affected_nodes.insert(effect.node_id);
                self.undo_effect(effect, &mut touched_hosts, &mut topology_changed);
            }
        }

        self.graph.finish_removal(&touched_hosts, topology_changed);
        self.refresh_extrema_and_prune(&affected_nodes, &extrema_dirty);
        // Pruning frees slots and recomputes extrema outside the ancestor walk,
        // so cached projections must rebuild instead of refreshing stats.
        self.structure_changed_at = self.version.saturating_add(1);
        self.bump_version();
        removed_count
    }

    fn undo_effect(
        &mut self,
        effect: &RecordedExchangeEffect,
        touched_hosts: &mut BTreeSet<String>,
        topology_changed: &mut bool,
    ) {
        let method_name = effect.method.as_str();
        let origin = self.node(effect.node_id).map(|node| node.origin.clone());
        let duration_micros = effect.recorded_duration_micros();
        self.for_slot_and_ancestors(effect.node_id, |slot, is_direct| {
            slot.for_stats(is_direct, |stats, meta| {
                let clear_method = meta.unrecord_method(method_name).then_some(method_name);
                let clear_tunnel = effect.flags.tunnel_recorded() && meta.unrecord_tunnel();
                stats.unrecord_request(
                    effect.status_bucket,
                    effect.flags.third_party(),
                    effect.flags.overflowed(),
                    clear_method,
                    clear_tunnel,
                );
                stats.unrecord_query_params(&effect.query_params);
                if let Some(ct) = effect.content_type.as_deref() {
                    stats.unrecord_content_type(ct);
                }
                if effect.recorded_bytes > 0 {
                    stats.subtract_bytes(effect.recorded_bytes);
                }
                if let Some(micros) = duration_micros {
                    stats.unrecord_duration(micros);
                }
            });
        });

        if let Some(origin) = origin {
            self.graph.unrecord_request(
                &origin,
                effect.flags.third_party(),
                effect.flags.error_recorded(),
                effect.recorded_bytes,
            );
            let _ = touched_hosts.insert(origin.host().to_owned());
        }
        for edge in &effect.edges {
            *topology_changed |= self.graph.unrecord_edge(edge);
            let (from_host, to_host) = edge.hosts();
            let _ = touched_hosts.insert(from_host.to_owned());
            let _ = touched_hosts.insert(to_host.to_owned());
        }
    }

    fn refresh_extrema_and_prune(
        &mut self,
        affected_nodes: &BTreeSet<NodeId>,
        extrema_dirty: &BTreeSet<NodeId>,
    ) {
        for &node_id in extrema_dirty {
            self.recompute_direct_extrema(node_id);
        }

        let mut nodes_by_depth: BTreeSet<(usize, NodeId)> = BTreeSet::new();
        for &start in affected_nodes {
            let mut cursor = Some(start);
            while let Some(id) = cursor {
                let Some(node) = self.node(id) else {
                    break;
                };
                if !nodes_by_depth.insert((node.depth, id)) {
                    break;
                }
                cursor = node.parent;
            }
        }

        for &(_, node_id) in nodes_by_depth.iter().rev() {
            if self.is_prunable(node_id) {
                self.prune_node(node_id);
            } else {
                self.recompute_subtree_extrema(node_id);
            }
        }
    }

    fn recompute_direct_extrema(&mut self, node_id: NodeId) {
        let Some(slot) = self.slot(node_id) else {
            return;
        };
        if slot.node.direct.request_count == 0 {
            if let Some(slot) = self.slot_mut(node_id) {
                slot.node.direct.set_extrema(None, None, 0);
            }
            return;
        }
        let mut extrema = slot.historical_direct;
        for record_id in &slot.direct_records {
            if let Some(effects) = self.recorded.get(record_id) {
                for effect in effects.as_slice() {
                    if effect.node_id == node_id {
                        extrema.observe_time(effect.started_at);
                        if let Some(micros) = effect.recorded_duration_micros() {
                            extrema.observe_duration_micros(micros);
                        }
                    }
                }
            }
        }
        if let Some(slot) = self.slot_mut(node_id) {
            slot.node.direct.set_extrema(
                extrema.first_seen,
                extrema.last_seen,
                extrema.max_duration_micros,
            );
        }
    }

    fn is_prunable(&self, node_id: NodeId) -> bool {
        self.node(node_id).is_some_and(|node| {
            node.subtree.request_count == 0
                && node.direct.request_count == 0
                && node.children.is_empty()
        })
    }

    fn prune_node(&mut self, node_id: NodeId) {
        let Some(entry) = self.nodes.get_mut(node_id.index) else {
            return;
        };
        if entry.generation != node_id.generation {
            return;
        }
        let Some(slot) = entry.slot.take() else {
            return;
        };
        self.free_slots.push(node_id.index);
        self.active_nodes = self.active_nodes.saturating_sub(1);
        if let Some(parent_id) = slot.node.parent {
            if let Some(parent) = self.slot_mut(parent_id) {
                let _ = parent.node.children.remove(&slot.node.segment);
            }
        } else {
            let _ = self.origins.remove(&slot.node.origin);
        }
    }

    fn recompute_subtree_extrema(&mut self, node_id: NodeId) {
        let Some(node) = self.node(node_id) else {
            return;
        };
        let mut extrema = DirectExtrema::default();
        if node.direct.request_count > 0 {
            extrema.merge_from(
                node.direct.first_seen,
                node.direct.last_seen,
                node.direct.max_duration_micros(),
            );
        }
        for &child_id in node.children.values() {
            if let Some(child) = self.node(child_id)
                && child.subtree.request_count > 0
            {
                extrema.merge_from(
                    child.subtree.first_seen,
                    child.subtree.last_seen,
                    child.subtree.max_duration_micros(),
                );
            }
        }
        if let Some(slot) = self.slot_mut(node_id) {
            slot.node.subtree.set_extrema(
                extrema.first_seen,
                extrema.last_seen,
                extrema.max_duration_micros,
            );
        }
    }
}

fn effect_touches_direct_extrema(
    direct: &crate::url_map::stats::NodeStats,
    effect: &RecordedExchangeEffect,
) -> bool {
    direct.request_count <= 1
        || direct.first_seen == Some(effect.started_at)
        || direct.last_seen == Some(effect.started_at)
        || effect
            .recorded_duration_micros()
            .is_some_and(|micros| micros >= direct.max_duration_micros() && micros > 0)
}
