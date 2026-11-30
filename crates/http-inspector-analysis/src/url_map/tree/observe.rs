//! Feeding exchanges into the URL map and tracking their live progress until
//! they settle.

use super::{MAX_PENDING_EXCHANGES, NodeId, ObservedInput, PendingExchange, UrlMap};
use crate::url::{
    NormalizedUrl, OriginKey, is_third_party, parse_exchange_target, parse_origin_header,
    parse_url, resolve_location,
};
use crate::url_map::edges::EdgeKind;
use crate::url_map::stats::StatusBucket;
use http_inspector_exchange::{Exchange, Outcome};

impl UrlMap {
    /// Inserts a newly received [`Exchange`] into the map and registers it for
    /// live settlement/streaming updates until it finishes.
    pub fn observe_exchange(&mut self, exchange: &Exchange) -> Option<NodeId> {
        let target = parse_exchange_target(exchange.request().target(), exchange.source())?;
        let referer = exchange
            .request()
            .headers()
            .get("referer")
            .next()
            .and_then(parse_url);
        let origin_header = exchange
            .request()
            .headers()
            .get("origin")
            .next()
            .and_then(parse_origin_header);

        let third_party = detect_third_party(
            target.origin().host(),
            referer.as_ref(),
            origin_header.as_ref(),
        );
        let initial_bucket = StatusBucket::from_outcome(exchange.outcome());
        let is_opaque_tunnel = matches!(exchange.outcome(), Outcome::Tunnel(_));

        let (node_id, overflowed) = self.ensure_path(&target)?;
        self.record_arrival(
            node_id,
            &target,
            exchange.request().method(),
            initial_bucket,
            exchange.started_at(),
            third_party,
            is_opaque_tunnel,
            overflowed,
        );
        self.record_request_edges(&target, referer.as_ref(), origin_header.as_ref());

        let mut tracker = PendingExchange {
            exchange: exchange.clone(),
            node_id,
            target,
            status_bucket: initial_bucket,
            settled_recorded: false,
            recorded_bytes: 0,
            error_recorded: false,
        };
        self.apply_live_progress(&mut tracker);
        if tracker.exchange.is_live() && self.pending.len() < MAX_PENDING_EXCHANGES {
            self.pending.push(tracker);
        }
        self.bump_version();
        Some(node_id)
    }

    /// Polls currently live exchanges for newly arrived responses, streamed
    /// bytes, redirect headers, and final durations.
    ///
    /// Returns `true` if any map state changed.
    pub fn sync_live(&mut self) -> bool {
        if self.pending.is_empty() {
            return false;
        }
        let mut changed = false;
        let mut remaining = Vec::with_capacity(self.pending.len());
        let pending = std::mem::take(&mut self.pending);
        for mut entry in pending {
            if self.apply_live_progress(&mut entry) {
                changed = true;
            }
            if entry.exchange.is_live() {
                remaining.push(entry);
            }
        }
        self.pending = remaining;
        if changed {
            self.bump_version();
        }
        changed
    }

    /// Inserts a complete [`ObservedInput`] directly (used in tests and benchmarks).
    pub fn observe(&mut self, input: ObservedInput) -> Option<NodeId> {
        let third_party = detect_third_party(
            input.target.origin().host(),
            input.referer.as_ref(),
            input.origin_header.as_ref(),
        );
        let (node_id, overflowed) = self.ensure_path(&input.target)?;
        self.record_arrival(
            node_id,
            &input.target,
            &input.method,
            input.status,
            input.started_at,
            third_party,
            input.target.is_tunnel(),
            overflowed,
        );
        self.record_request_edges(
            &input.target,
            input.referer.as_ref(),
            input.origin_header.as_ref(),
        );
        if matches!(
            input.status,
            StatusBucket::S4xx | StatusBucket::S5xx | StatusBucket::Failed
        ) {
            self.graph.record_error(input.target.origin().host());
        }
        if let Some(ct) = input.content_type.as_deref() {
            self.for_node_and_ancestors(node_id, |node, _| node.subtree.record_content_type(ct));
            if let Some(node) = self.nodes.get_mut(node_id.0) {
                node.direct.record_content_type(ct);
            }
        }
        if input.bytes > 0 {
            self.add_bytes_upward(node_id, input.target.origin().host(), input.bytes);
        }
        if let Some(duration) = input.duration {
            self.record_duration_upward(node_id, duration);
        }
        if let Some(dest) = input.redirect_location {
            self.graph.record_edge(
                input.target.origin().host(),
                dest.origin().host(),
                input.target.path_only(),
                dest.path_only(),
                EdgeKind::Redirect,
            );
        }
        self.bump_version();
        Some(node_id)
    }

    fn apply_live_progress(&mut self, entry: &mut PendingExchange) -> bool {
        let mut changed = false;
        let outcome = entry.exchange.outcome();
        let next_bucket = StatusBucket::from_outcome(outcome);

        if next_bucket != entry.status_bucket {
            let prev = entry.status_bucket;
            self.for_node_and_ancestors(entry.node_id, |node, is_direct| {
                if is_direct {
                    node.direct.transition_status(prev, next_bucket);
                }
                node.subtree.transition_status(prev, next_bucket);
            });
            entry.status_bucket = next_bucket;
            changed = true;
        }

        if !entry.error_recorded
            && matches!(
                next_bucket,
                StatusBucket::S4xx | StatusBucket::S5xx | StatusBucket::Failed
            )
        {
            self.graph.record_error(entry.target.origin().host());
            entry.error_recorded = true;
            changed = true;
        }

        if !entry.settled_recorded && !outcome.is_in_flight() {
            entry.settled_recorded = true;
            if self.record_settlement_outcome(entry.node_id, &entry.target, outcome) {
                changed = true;
            }
        }

        if let Some(bytes) = entry.exchange.received_bytes()
            && bytes > entry.recorded_bytes
        {
            let delta = bytes - entry.recorded_bytes;
            entry.recorded_bytes = bytes;
            self.add_bytes_upward(entry.node_id, entry.target.origin().host(), delta);
            changed = true;
        }

        if !entry.exchange.is_live() {
            let timing = entry.exchange.timing();
            if let Some(duration) = timing.complete().or_else(|| timing.settled()) {
                self.record_duration_upward(entry.node_id, duration);
                changed = true;
            }
        }
        changed
    }

    fn record_settlement_outcome(
        &mut self,
        node_id: NodeId,
        target: &NormalizedUrl,
        outcome: &Outcome,
    ) -> bool {
        let mut changed = false;
        match outcome {
            Outcome::Response(response) => {
                if let Some(media) = response.media_type() {
                    let essence = media.essence().to_owned();
                    self.for_node_and_ancestors(node_id, |node, is_direct| {
                        if is_direct {
                            node.direct.record_content_type(&essence);
                        }
                        node.subtree.record_content_type(&essence);
                    });
                    changed = true;
                }
                if response.status().is_redirection()
                    && let Some(location) = response.headers().get("location").next()
                    && let Some(dest) = resolve_location(target, location)
                {
                    self.graph.record_edge(
                        target.origin().host(),
                        dest.origin().host(),
                        target.path_only(),
                        dest.path_only(),
                        EdgeKind::Redirect,
                    );
                    changed = true;
                }
            }
            Outcome::Tunnel(_) => {
                self.for_node_and_ancestors(node_id, |node, is_direct| {
                    if is_direct {
                        node.direct.has_tunnel = true;
                    }
                    node.subtree.has_tunnel = true;
                });
                changed = true;
            }
            Outcome::InFlight
            | Outcome::InspectionEstablished
            | Outcome::Failed { .. }
            | Outcome::Cancelled
            | Outcome::Incomplete => {}
        }
        changed
    }
}

fn detect_third_party(
    target_host: &str,
    referer: Option<&NormalizedUrl>,
    origin_header: Option<&OriginKey>,
) -> bool {
    referer.is_some_and(|url| is_third_party(target_host, url.origin().host()))
        || origin_header.is_some_and(|origin| is_third_party(target_host, origin.host()))
}
