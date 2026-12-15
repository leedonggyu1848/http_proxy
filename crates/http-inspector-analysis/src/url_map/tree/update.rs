//! Arena updates of the URL map: path insertion, node allocation, and
//! statistics propagated up the ancestor chain.

use std::collections::HashMap;
use std::time::{Duration, Instant, SystemTime};

use http::Method;

use super::{ArenaEntry, DirectExtrema, MapNode, NodeId, NodeSlot, StatsBookkeeping, UrlMap};
use crate::url::{NormalizedUrl, OriginKey};
use crate::url_map::edges::{EdgeKind, RecordedEdge};
use crate::url_map::stats::{NodeStats, StatusBucket};

impl UrlMap {
    pub(super) fn ensure_path(&mut self, target: &NormalizedUrl) -> Option<(NodeId, bool)> {
        let now = Instant::now();
        let origin_id = if let Some(&id) = self.origins.get(target.origin()) {
            id
        } else {
            if self.active_nodes >= self.max_nodes {
                self.node_limit_reached = true;
                return None;
            }
            let id = self.alloc_node(None, target.origin().clone(), String::new(), 0, now);
            let _ = self.origins.insert(target.origin().clone(), id);
            id
        };

        if target.is_tunnel() {
            return Some((origin_id, false));
        }

        let mut current = origin_id;
        let mut overflowed = false;
        for (depth_offset, segment) in target.segments().iter().enumerate() {
            let existing = self
                .node(current)
                .and_then(|node| node.children.get(segment).copied());
            if let Some(child_id) = existing {
                current = child_id;
                continue;
            }
            if self.active_nodes >= self.max_nodes {
                self.node_limit_reached = true;
                overflowed = true;
                break;
            }
            let child_id = self.alloc_node(
                Some(current),
                target.origin().clone(),
                segment.clone(),
                depth_offset + 1,
                now,
            );
            if let Some(parent_slot) = self.slot_mut(current) {
                let _ = parent_slot.node.children.insert(segment.clone(), child_id);
            }
            current = child_id;
        }
        Some((current, overflowed))
    }

    fn alloc_node(
        &mut self,
        parent: Option<NodeId>,
        origin: OriginKey,
        segment: String,
        depth: usize,
        created_at: Instant,
    ) -> NodeId {
        let generation = self.next_generation;
        self.next_generation = self.next_generation.wrapping_add(1);
        let index = self.free_slots.pop().unwrap_or(self.nodes.len());
        let id = NodeId { index, generation };
        self.structure_changed_at = self.version.saturating_add(1);
        let slot = Box::new(NodeSlot {
            node: MapNode {
                id,
                parent,
                origin,
                segment,
                depth,
                children: HashMap::new(),
                direct: NodeStats::default(),
                subtree: NodeStats::default(),
                created_at,
                changed_at: self.structure_changed_at,
            },
            direct_meta: StatsBookkeeping::default(),
            subtree_meta: StatsBookkeeping::default(),
            historical_direct: DirectExtrema::default(),
            direct_records: std::collections::HashSet::new(),
        });
        if let Some(entry) = self.nodes.get_mut(index) {
            entry.generation = generation;
            entry.slot = Some(slot);
        } else {
            self.nodes.push(ArenaEntry {
                generation,
                slot: Some(slot),
            });
        }
        self.active_nodes = self.active_nodes.saturating_add(1);
        id
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "internal helper writing validated request arrival fields"
    )]
    pub(super) fn record_arrival(
        &mut self,
        node_id: NodeId,
        target: &NormalizedUrl,
        method: &Method,
        initial_bucket: StatusBucket,
        started_at: SystemTime,
        third_party: bool,
        is_opaque_tunnel: bool,
        overflowed: bool,
    ) {
        self.graph.record_request(target.origin(), third_party);
        let query_names = target.query_param_names();
        let method_name = method.as_str();
        self.for_slot_and_ancestors(node_id, |slot, is_direct| {
            slot.for_stats(is_direct, |stats, meta| {
                stats.record_request(
                    method,
                    initial_bucket,
                    started_at,
                    third_party,
                    is_opaque_tunnel,
                );
                meta.record_method(method_name);
                if is_opaque_tunnel {
                    meta.record_tunnel();
                }
                stats.record_query_params(query_names);
                if overflowed {
                    stats.overflow_merged = stats.overflow_merged.saturating_add(1);
                }
            });
        });
    }

    pub(super) fn record_request_edges_tracked(
        &mut self,
        target: &NormalizedUrl,
        referer: Option<&NormalizedUrl>,
        origin_header: Option<&OriginKey>,
    ) -> Vec<RecordedEdge> {
        let mut edges = Vec::new();
        let target_host = target.origin().host();
        let target_path = target.path_only();
        if let Some(ref_url) = referer
            && let Some(edge) = self.graph.record_edge_tracked(
                ref_url.origin().host(),
                target_host,
                ref_url.path_only(),
                target_path.clone(),
                EdgeKind::Referer,
            )
        {
            edges.push(edge);
        }
        if let Some(origin) = origin_header
            && origin != target.origin()
            && let Some(edge) = self.graph.record_edge_tracked(
                origin.host(),
                target_host,
                origin.to_string(),
                target_path,
                EdgeKind::Origin,
            )
        {
            edges.push(edge);
        }
        edges
    }

    pub(super) fn add_bytes_upward(&mut self, node_id: NodeId, host: &str, delta: u64) {
        self.graph.add_bytes(host, delta);
        self.for_slot_and_ancestors(node_id, |slot, is_direct| {
            slot.for_stats(is_direct, |stats, _| stats.add_bytes(delta));
        });
    }

    pub(super) fn record_duration_upward(&mut self, node_id: NodeId, duration: Duration) -> u64 {
        let micros = NodeStats::duration_micros(duration);
        self.for_slot_and_ancestors(node_id, |slot, is_direct| {
            slot.for_stats(is_direct, |stats, _| stats.record_duration_micros(micros));
        });
        micros
    }

    pub(super) fn for_slot_and_ancestors(
        &mut self,
        start: NodeId,
        mut visit: impl FnMut(&mut NodeSlot, bool),
    ) {
        // Stamp every ancestor so unchanged branches can skip refreshing.
        let version = self.version.saturating_add(1);
        let mut cursor = Some(start);
        let mut is_direct = true;
        while let Some(id) = cursor {
            let Some(slot) = self.slot_mut(id) else {
                break;
            };
            slot.node.changed_at = version;
            visit(slot, is_direct);
            cursor = slot.node.parent;
            is_direct = false;
        }
    }

    pub(super) const fn bump_version(&mut self) {
        self.version = self.version.saturating_add(1);
    }
}
