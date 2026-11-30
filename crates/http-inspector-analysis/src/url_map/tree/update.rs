//! Arena updates of the URL map: path insertion, node allocation, and
//! statistics propagated up the ancestor chain.

use std::collections::HashMap;
use std::time::{Duration, Instant, SystemTime};

use http::Method;

use super::{MapNode, NodeId, UrlMap};
use crate::url::{NormalizedUrl, OriginKey};
use crate::url_map::edges::EdgeKind;
use crate::url_map::stats::{NodeStats, StatusBucket};

impl UrlMap {
    pub(super) fn ensure_path(&mut self, target: &NormalizedUrl) -> Option<(NodeId, bool)> {
        let now = Instant::now();
        let origin_id = if let Some(&id) = self.origins.get(target.origin()) {
            id
        } else {
            if self.nodes.len() >= self.max_nodes {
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
                .nodes
                .get(current.0)
                .and_then(|node| node.children.get(segment).copied());
            if let Some(child_id) = existing {
                current = child_id;
                continue;
            }
            if self.nodes.len() >= self.max_nodes {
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
            if let Some(parent_node) = self.nodes.get_mut(current.0) {
                let _ = parent_node.children.insert(segment.clone(), child_id);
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
        let id = NodeId(self.nodes.len());
        self.nodes.push(MapNode {
            id,
            parent,
            origin,
            segment,
            depth,
            children: HashMap::new(),
            direct: NodeStats::default(),
            subtree: NodeStats::default(),
            created_at,
        });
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
        self.for_node_and_ancestors(node_id, |node, is_direct| {
            if is_direct {
                node.direct.record_request(
                    method,
                    initial_bucket,
                    started_at,
                    third_party,
                    is_opaque_tunnel,
                );
                node.direct.record_query_params(query_names);
                if overflowed {
                    node.direct.overflow_merged = node.direct.overflow_merged.saturating_add(1);
                }
            }
            node.subtree.record_request(
                method,
                initial_bucket,
                started_at,
                third_party,
                is_opaque_tunnel,
            );
            node.subtree.record_query_params(query_names);
            if overflowed {
                node.subtree.overflow_merged = node.subtree.overflow_merged.saturating_add(1);
            }
        });
    }

    pub(super) fn record_request_edges(
        &mut self,
        target: &NormalizedUrl,
        referer: Option<&NormalizedUrl>,
        origin_header: Option<&OriginKey>,
    ) {
        let target_host = target.origin().host();
        let target_path = target.path_only();
        if let Some(ref_url) = referer {
            self.graph.record_edge(
                ref_url.origin().host(),
                target_host,
                ref_url.path_only(),
                target_path.clone(),
                EdgeKind::Referer,
            );
        }
        if let Some(origin) = origin_header
            && origin != target.origin()
        {
            self.graph.record_edge(
                origin.host(),
                target_host,
                origin.to_string(),
                target_path,
                EdgeKind::Origin,
            );
        }
    }

    pub(super) fn add_bytes_upward(&mut self, node_id: NodeId, host: &str, delta: u64) {
        self.graph.add_bytes(host, delta);
        self.for_node_and_ancestors(node_id, |node, is_direct| {
            if is_direct {
                node.direct.add_bytes(delta);
            }
            node.subtree.add_bytes(delta);
        });
    }

    pub(super) fn record_duration_upward(&mut self, node_id: NodeId, duration: Duration) {
        self.for_node_and_ancestors(node_id, |node, is_direct| {
            if is_direct {
                node.direct.record_duration(duration);
            }
            node.subtree.record_duration(duration);
        });
    }

    pub(super) fn for_node_and_ancestors(
        &mut self,
        start: NodeId,
        mut visit: impl FnMut(&mut MapNode, bool),
    ) {
        let mut cursor = Some(start);
        let mut is_direct = true;
        while let Some(id) = cursor {
            let Some(node) = self.nodes.get_mut(id.0) else {
                break;
            };
            visit(node, is_direct);
            cursor = node.parent;
            is_direct = false;
        }
    }

    pub(super) const fn bump_version(&mut self) {
        self.version = self.version.saturating_add(1);
    }
}
