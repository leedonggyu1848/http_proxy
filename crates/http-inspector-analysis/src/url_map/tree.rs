//! Real-time URL map tree with O(depth) insertion, bounded node capacity, and
//! live settlement tracking for in-flight exchanges.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use http::Method;

use super::edges::{RecordedEdge, RelationshipGraph};
use super::stats::{MethodSet, NodeStats, STANDARD_METHODS, StatusBucket};
use crate::url::{NormalizedUrl, OriginKey, PathSegmentPattern, classify_id_segment};
use http_inspector_exchange::{Exchange, RecordId};

mod observe;
mod remove;
mod update;

/// Default upper bound on total tree nodes kept in memory.
///
/// Once reached, new deeper paths are folded into their deepest existing
/// ancestor node instead of allocating additional nodes.
pub const MAX_NODES: usize = 50_000;

/// Maximum number of concurrent in-flight exchanges tracked for live updates.
const MAX_PENDING_EXCHANGES: usize = 4_096;

/// Maximum distinct strings interned across retained request effects (content
/// types and query parameter names).
const MAX_INTERNED_STRINGS: usize = 4_096;

/// Arena handle for a node inside [`UrlMap`].
///
/// Each handle carries a generation counter alongside its arena slot index so
/// pruning a node and reusing its slot never aliases an earlier handle.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct NodeId {
    pub(super) index: usize,
    pub(super) generation: u64,
}

impl NodeId {
    /// Returns the internal arena index.
    #[must_use]
    pub const fn index(self) -> usize {
        self.index
    }
}

/// One node in the raw normalized URL tree (`origin` root or path segment).
#[derive(Clone, Debug)]
pub struct MapNode {
    /// Stable node identifier within the current map session.
    pub id: NodeId,
    /// Parent node, or `None` for an origin root.
    pub parent: Option<NodeId>,
    /// Origin this node belongs to.
    pub origin: OriginKey,
    /// Raw normalized path segment, or empty string for an origin root.
    pub segment: String,
    /// Depth from origin root (`0` for origin root, `1..` for path segments).
    pub depth: usize,
    /// Child lookup table keyed by raw segment for O(1) per-level insertion.
    pub children: HashMap<String, NodeId>,
    /// Statistics for requests landing directly on this node.
    pub direct: NodeStats,
    /// Rolled-up statistics for this node and all of its descendants.
    pub subtree: NodeStats,
    /// Monotonic instant when this node was first inserted (for brief UI highlight).
    pub created_at: Instant,
    /// Latest observation that affected this node or a descendant.
    pub(super) changed_at: u64,
}

/// Self-contained observation record for deterministic tests and benchmarks.
#[derive(Clone, Debug)]
pub struct ObservedInput {
    /// Normalized target URL (query values already stripped).
    pub target: NormalizedUrl,
    /// HTTP request method.
    pub method: Method,
    /// Observed status bucket.
    pub status: StatusBucket,
    /// Observed response Content-Type essence, if any.
    pub content_type: Option<String>,
    /// Observed transferred bytes.
    pub bytes: u64,
    /// Observed duration, if completed.
    pub duration: Option<Duration>,
    /// Wall-clock timestamp of request arrival.
    pub started_at: SystemTime,
    /// Parsed `Referer` URL, if present.
    pub referer: Option<NormalizedUrl>,
    /// Parsed `Origin` header, if present.
    pub origin_header: Option<OriginKey>,
    /// Resolved `3xx` `Location` URL, if present.
    pub redirect_location: Option<NormalizedUrl>,
}

#[derive(Clone, Debug, Default)]
pub(super) struct StatsBookkeeping {
    standard_methods: [u64; STANDARD_METHODS.len()],
    custom_methods: BTreeMap<String, u64>,
    tunnel_count: u64,
}

impl StatsBookkeeping {
    pub(super) fn record_method(&mut self, method: &str) {
        if let Some(index) = MethodSet::standard_index(method)
            && let Some(slot) = self.standard_methods.get_mut(index)
        {
            *slot = slot.saturating_add(1);
        } else {
            let entry = self.custom_methods.entry(method.to_owned()).or_insert(0);
            *entry = entry.saturating_add(1);
        }
    }

    /// Decrements `method`'s count and returns `true` when it reaches zero.
    pub(super) fn unrecord_method(&mut self, method: &str) -> bool {
        if let Some(index) = MethodSet::standard_index(method) {
            if let Some(slot) = self.standard_methods.get_mut(index) {
                *slot = slot.saturating_sub(1);
                return *slot == 0;
            }
            return false;
        }
        if let Some(count) = self.custom_methods.get_mut(method) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                let _ = self.custom_methods.remove(method);
                return true;
            }
        }
        false
    }

    pub(super) const fn record_tunnel(&mut self) {
        self.tunnel_count = self.tunnel_count.saturating_add(1);
    }

    /// Decrements the tunnel count and returns `true` when it reaches zero.
    pub(super) const fn unrecord_tunnel(&mut self) -> bool {
        self.tunnel_count = self.tunnel_count.saturating_sub(1);
        self.tunnel_count == 0
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct DirectExtrema {
    pub(super) first_seen: Option<SystemTime>,
    pub(super) last_seen: Option<SystemTime>,
    pub(super) max_duration_micros: u64,
}

impl DirectExtrema {
    pub(super) fn observe_time(&mut self, at: SystemTime) {
        self.first_seen = Some(self.first_seen.map_or(at, |existing| existing.min(at)));
        self.last_seen = Some(self.last_seen.map_or(at, |existing| existing.max(at)));
    }

    pub(super) fn observe_duration_micros(&mut self, micros: u64) {
        self.max_duration_micros = self.max_duration_micros.max(micros);
    }

    pub(super) fn merge_from(
        &mut self,
        first_seen: Option<SystemTime>,
        last_seen: Option<SystemTime>,
        max_duration_micros: u64,
    ) {
        if let Some(first) = first_seen {
            self.observe_time(first);
        }
        if let Some(last) = last_seen {
            self.observe_time(last);
        }
        self.observe_duration_micros(max_duration_micros);
    }
}

#[derive(Clone, Debug)]
pub(super) struct NodeSlot {
    pub(super) node: MapNode,
    pub(super) direct_meta: StatsBookkeeping,
    pub(super) subtree_meta: StatsBookkeeping,
    pub(super) historical_direct: DirectExtrema,
    pub(super) direct_records: HashSet<RecordId>,
}

impl NodeSlot {
    pub(super) fn for_stats(
        &mut self,
        is_direct: bool,
        mut visit: impl FnMut(&mut NodeStats, &mut StatsBookkeeping),
    ) {
        if is_direct {
            visit(&mut self.node.direct, &mut self.direct_meta);
        }
        visit(&mut self.node.subtree, &mut self.subtree_meta);
    }
}

#[derive(Clone, Debug)]
pub(super) struct ArenaEntry {
    pub(super) generation: u64,
    pub(super) slot: Option<Box<NodeSlot>>,
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct EffectFlags(u8);

impl EffectFlags {
    const THIRD_PARTY: u8 = 1 << 0;
    const TUNNEL_RECORDED: u8 = 1 << 1;
    const OVERFLOWED: u8 = 1 << 2;
    const ERROR_RECORDED: u8 = 1 << 3;
    const DURATION_RECORDED: u8 = 1 << 4;

    pub(super) const fn new(third_party: bool, tunnel_recorded: bool, overflowed: bool) -> Self {
        let mut bits = 0_u8;
        if third_party {
            bits |= Self::THIRD_PARTY;
        }
        if tunnel_recorded {
            bits |= Self::TUNNEL_RECORDED;
        }
        if overflowed {
            bits |= Self::OVERFLOWED;
        }
        Self(bits)
    }

    pub(super) const fn third_party(self) -> bool {
        self.0 & Self::THIRD_PARTY != 0
    }

    pub(super) const fn tunnel_recorded(self) -> bool {
        self.0 & Self::TUNNEL_RECORDED != 0
    }

    pub(super) const fn set_tunnel_recorded(&mut self) {
        self.0 |= Self::TUNNEL_RECORDED;
    }

    pub(super) const fn overflowed(self) -> bool {
        self.0 & Self::OVERFLOWED != 0
    }

    pub(super) const fn error_recorded(self) -> bool {
        self.0 & Self::ERROR_RECORDED != 0
    }

    pub(super) const fn set_error_recorded(&mut self) {
        self.0 |= Self::ERROR_RECORDED;
    }

    pub(super) const fn duration_recorded(self) -> bool {
        self.0 & Self::DURATION_RECORDED != 0
    }

    pub(super) const fn set_duration_recorded(&mut self) {
        self.0 |= Self::DURATION_RECORDED;
    }
}

#[derive(Clone, Debug)]
pub(super) struct RecordedExchangeEffect {
    pub(super) node_id: NodeId,
    pub(super) method: Method,
    pub(super) status_bucket: StatusBucket,
    pub(super) started_at: SystemTime,
    pub(super) flags: EffectFlags,
    pub(super) query_params: Box<[Arc<str>]>,
    pub(super) content_type: Option<Arc<str>>,
    pub(super) recorded_bytes: u64,
    pub(super) recorded_duration_micros: u64,
    pub(super) edges: Vec<RecordedEdge>,
}

impl RecordedExchangeEffect {
    pub(super) const fn recorded_duration_micros(&self) -> Option<u64> {
        if self.flags.duration_recorded() {
            Some(self.recorded_duration_micros)
        } else {
            None
        }
    }

    pub(super) const fn set_recorded_duration_micros(&mut self, micros: u64) {
        self.recorded_duration_micros = micros;
        self.flags.set_duration_recorded();
    }
}

#[derive(Clone, Debug)]
pub(super) enum RecordedEffects {
    One(RecordedExchangeEffect),
    Many(Vec<RecordedExchangeEffect>),
}

impl RecordedEffects {
    pub(super) fn push(&mut self, effect: RecordedExchangeEffect) -> usize {
        match self {
            Self::One(_) => {
                let first = std::mem::replace(self, Self::Many(Vec::new()));
                if let Self::One(first_effect) = first
                    && let Self::Many(list) = self
                {
                    list.push(first_effect);
                    list.push(effect);
                }
                1
            }
            Self::Many(list) => {
                let index = list.len();
                list.push(effect);
                index
            }
        }
    }

    pub(super) fn get_mut(&mut self, index: usize) -> Option<&mut RecordedExchangeEffect> {
        match self {
            Self::One(effect) => (index == 0).then_some(effect),
            Self::Many(list) => list.get_mut(index),
        }
    }

    pub(super) const fn as_slice(&self) -> &[RecordedExchangeEffect] {
        match self {
            Self::One(effect) => std::slice::from_ref(effect),
            Self::Many(list) => list.as_slice(),
        }
    }
}

#[derive(Clone, Debug)]
struct PendingExchange {
    exchange: Exchange,
    node_id: NodeId,
    target: NormalizedUrl,
    status_bucket: StatusBucket,
    settled_recorded: bool,
    tunnel_recorded: bool,
    recorded_bytes: u64,
    error_recorded: bool,
    effect_index: usize,
}

/// Real-time URL tree and domain relationship graph built from captured traffic.
#[derive(Debug)]
pub struct UrlMap {
    nodes: Vec<ArenaEntry>,
    free_slots: Vec<usize>,
    next_generation: u64,
    active_nodes: usize,
    origins: BTreeMap<OriginKey, NodeId>,
    graph: RelationshipGraph,
    max_nodes: usize,
    node_limit_reached: bool,
    version: u64,
    /// Inserting or clearing nodes invalidates cached path membership and ID groups.
    pub(super) structure_changed_at: u64,
    pending: Vec<PendingExchange>,
    recorded: HashMap<RecordId, RecordedEffects>,
    interner: HashSet<Arc<str>>,
}

impl Default for UrlMap {
    fn default() -> Self {
        Self::new()
    }
}

impl UrlMap {
    /// Creates an empty URL map with the default [`MAX_NODES`] node limit.
    #[must_use]
    pub fn new() -> Self {
        Self::with_max_nodes(MAX_NODES)
    }

    /// Creates an empty URL map with an explicit `max_nodes` upper bound.
    #[must_use]
    pub fn with_max_nodes(max_nodes: usize) -> Self {
        Self {
            nodes: Vec::new(),
            free_slots: Vec::new(),
            next_generation: 1,
            active_nodes: 0,
            origins: BTreeMap::new(),
            graph: RelationshipGraph::default(),
            max_nodes: max_nodes.max(1),
            node_limit_reached: false,
            version: 0,
            structure_changed_at: 0,
            pending: Vec::new(),
            recorded: HashMap::new(),
            interner: HashSet::new(),
        }
    }

    /// Resets all nodes, aggregates, edges, and pending trackers.
    pub fn clear(&mut self) {
        self.nodes.clear();
        self.free_slots.clear();
        self.active_nodes = 0;
        self.origins.clear();
        self.graph.clear();
        self.node_limit_reached = false;
        self.pending.clear();
        self.recorded.clear();
        self.interner.clear();
        self.bump_version();
        self.structure_changed_at = self.version;
    }

    /// Monotonic counter incremented whenever nodes, stats, or edges change.
    #[must_use]
    pub const fn version(&self) -> u64 {
        self.version
    }

    /// Total number of active nodes currently in the tree.
    #[must_use]
    pub const fn node_count(&self) -> usize {
        self.active_nodes
    }

    /// Reports whether the node cap was hit at least once since the last clear.
    #[must_use]
    pub const fn node_limit_reached(&self) -> bool {
        self.node_limit_reached
    }

    #[must_use]
    pub const fn max_nodes(&self) -> usize {
        self.max_nodes
    }

    #[must_use]
    pub fn node(&self, id: NodeId) -> Option<&MapNode> {
        self.slot(id).map(|slot| &slot.node)
    }

    /// Returns all origin roots in canonical sorted order.
    #[must_use]
    pub const fn origins(&self) -> &BTreeMap<OriginKey, NodeId> {
        &self.origins
    }

    /// Returns the collected domain/URL relationship graph.
    #[must_use]
    pub const fn graph(&self) -> &RelationshipGraph {
        &self.graph
    }

    /// Returns the cumulative request count matching `key`'s origin and path
    /// prefix (including folded `{id}` patterns) without rebuilding the view.
    #[must_use]
    pub fn matching_request_count(&self, key: &super::view::ViewNodeKey) -> u64 {
        self.matching_node_ids(key)
            .into_iter()
            .filter_map(|id| self.node(id))
            .fold(0_u64, |acc, node| {
                acc.saturating_add(node.subtree.request_count)
            })
    }

    /// Returns the raw nodes whose path matches `key` exactly, with each
    /// folded `{id}` pattern matching every ID-like segment.
    #[must_use]
    pub fn matching_node_ids(&self, key: &super::view::ViewNodeKey) -> Vec<NodeId> {
        let Some(&origin_id) = self.origins.get(&key.origin) else {
            return Vec::new();
        };
        let mut frontier = vec![origin_id];
        for pattern in &key.path {
            let mut next = Vec::new();
            for node_id in frontier {
                let Some(node) = self.node(node_id) else {
                    continue;
                };
                match pattern {
                    PathSegmentPattern::Literal(seg) => {
                        if let Some(&child_id) = node.children.get(seg) {
                            next.push(child_id);
                        }
                    }
                    PathSegmentPattern::FoldedId => {
                        for (seg, &child_id) in &node.children {
                            if classify_id_segment(seg).is_some() {
                                next.push(child_id);
                            }
                        }
                    }
                }
            }
            frontier = next;
            if frontier.is_empty() {
                break;
            }
        }
        frontier
    }

    pub(super) fn slot(&self, id: NodeId) -> Option<&NodeSlot> {
        let entry = self.nodes.get(id.index)?;
        if entry.generation == id.generation {
            entry.slot.as_deref()
        } else {
            None
        }
    }

    pub(super) fn slot_mut(&mut self, id: NodeId) -> Option<&mut NodeSlot> {
        let entry = self.nodes.get_mut(id.index)?;
        if entry.generation == id.generation {
            entry.slot.as_deref_mut()
        } else {
            None
        }
    }

    pub(super) fn intern_str(&mut self, value: &str) -> Arc<str> {
        if let Some(existing) = self.interner.get(value) {
            return Arc::clone(existing);
        }
        let shared: Arc<str> = Arc::from(value);
        if self.interner.len() < MAX_INTERNED_STRINGS {
            let _ = self.interner.insert(Arc::clone(&shared));
        }
        shared
    }
}

#[cfg(test)]
mod tests;
