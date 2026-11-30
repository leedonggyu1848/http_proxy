//! Real-time URL map tree with O(depth) insertion, bounded node capacity, and
//! live settlement tracking for in-flight exchanges.

use std::collections::{BTreeMap, HashMap};
use std::time::{Duration, Instant, SystemTime};

use http::Method;

use super::edges::RelationshipGraph;
use super::stats::{NodeStats, StatusBucket};
use crate::url::{NormalizedUrl, OriginKey, PathSegmentPattern, classify_id_segment};
use http_inspector_exchange::Exchange;

mod observe;
mod update;

/// Default upper bound on total tree nodes kept in memory.
///
/// Once reached, new deeper paths are folded into their deepest existing
/// ancestor node instead of allocating additional nodes.
pub const MAX_NODES: usize = 50_000;

/// Maximum number of concurrent in-flight exchanges tracked for live updates.
const MAX_PENDING_EXCHANGES: usize = 4_096;

/// Arena handle for a node inside [`UrlMap`].
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct NodeId(usize);

impl NodeId {
    /// Returns the internal arena index.
    #[must_use]
    pub const fn index(self) -> usize {
        self.0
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

#[derive(Clone, Debug)]
struct PendingExchange {
    exchange: Exchange,
    node_id: NodeId,
    target: NormalizedUrl,
    status_bucket: StatusBucket,
    settled_recorded: bool,
    recorded_bytes: u64,
    error_recorded: bool,
}

/// Real-time URL tree and domain relationship graph built from captured traffic.
#[derive(Debug)]
pub struct UrlMap {
    nodes: Vec<MapNode>,
    origins: BTreeMap<OriginKey, NodeId>,
    graph: RelationshipGraph,
    max_nodes: usize,
    node_limit_reached: bool,
    version: u64,
    pending: Vec<PendingExchange>,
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
            origins: BTreeMap::new(),
            graph: RelationshipGraph::default(),
            max_nodes: max_nodes.max(1),
            node_limit_reached: false,
            version: 0,
            pending: Vec::new(),
        }
    }

    /// Resets all nodes, aggregates, edges, and pending trackers.
    pub fn clear(&mut self) {
        self.nodes.clear();
        self.origins.clear();
        self.graph.clear();
        self.node_limit_reached = false;
        self.pending.clear();
        self.bump_version();
    }

    /// Monotonic counter incremented whenever nodes, stats, or edges change.
    #[must_use]
    pub const fn version(&self) -> u64 {
        self.version
    }

    /// Total number of nodes currently allocated in the tree.
    #[must_use]
    pub const fn node_count(&self) -> usize {
        self.nodes.len()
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
        self.nodes.get(id.0)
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
            .filter_map(|id| self.nodes.get(id.0))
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
                let Some(node) = self.nodes.get(node_id.0) else {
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
}

#[cfg(test)]
mod tests;
