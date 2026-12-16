//! Incremental per-record removal, eviction folding, extrema recomputation,
//! and empty-node pruning for [`UrlMap`].

use std::collections::{BTreeSet, HashSet};

use http_inspector_exchange::RecordId;

use super::{DirectExtrema, NodeId, RecordedExchangeEffect, UrlMap};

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
        for effect in effects {
            if let Some(slot) = self.slot_mut(effect.node_id) {
                let _ = slot.direct_records.remove(&id);
                slot.historical_direct.observe_time(effect.started_at);
                if let Some(micros) = effect.recorded_duration_micros {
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

        let mut removed_effects: Vec<(RecordId, Vec<RecordedExchangeEffect>)> = Vec::new();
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
        let mut touched_hosts = BTreeSet::new();
        let mut topology_changed = false;

        for (id, effects) in removed_effects {
            for effect in effects {
                if let Some(slot) = self.slot_mut(effect.node_id) {
                    let _ = slot.direct_records.remove(&id);
                }
                let _ = affected_nodes.insert(effect.node_id);
                self.undo_effect(&effect, &mut touched_hosts, &mut topology_changed);
            }
        }

        self.graph.finish_removal(&touched_hosts, topology_changed);
        self.refresh_extrema_and_prune(&affected_nodes);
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
                if let Some(micros) = effect.recorded_duration_micros {
                    stats.unrecord_duration(micros);
                }
            });
        });

        self.graph.unrecord_request(
            &effect.origin,
            effect.flags.third_party(),
            effect.flags.error_recorded(),
            effect.recorded_bytes,
        );
        let _ = touched_hosts.insert(effect.origin.host().to_owned());
        for edge in &effect.edges {
            *topology_changed |= self.graph.unrecord_edge(edge);
            let _ = touched_hosts.insert(edge.from_host.clone());
            let _ = touched_hosts.insert(edge.to_host.clone());
        }
    }

    fn refresh_extrema_and_prune(&mut self, affected_nodes: &BTreeSet<NodeId>) {
        for &node_id in affected_nodes {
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
                for effect in effects {
                    if effect.node_id == node_id {
                        extrema.observe_time(effect.started_at);
                        if let Some(micros) = effect.recorded_duration_micros {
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
        let Some(slot) = self.nodes.get_mut(node_id.0).and_then(Option::take) else {
            return;
        };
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
