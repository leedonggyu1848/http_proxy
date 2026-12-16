//! Feeding exchanges into the URL map and tracking their live progress until
//! they settle.

use std::collections::hash_map::Entry;
use std::sync::Arc;

use super::{
    EffectFlags, MAX_PENDING_EXCHANGES, NodeId, ObservedInput, PendingExchange, RecordedEffects,
    RecordedExchangeEffect, UrlMap,
};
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
        let edges =
            self.record_request_edges_tracked(&target, referer.as_ref(), origin_header.as_ref());
        let query_params = self.intern_query_params(target.query_param_names());
        let record_id = exchange.id();
        let effect = RecordedExchangeEffect {
            node_id,
            method: exchange.request().method().clone(),
            status_bucket: initial_bucket,
            started_at: exchange.started_at(),
            flags: EffectFlags::new(third_party, is_opaque_tunnel, overflowed),
            query_params,
            content_type: None,
            recorded_bytes: 0,
            recorded_duration_micros: 0,
            edges,
        };
        let effect_index = self.record_effect(record_id, effect);

        let mut tracker = PendingExchange {
            exchange: exchange.clone(),
            node_id,
            target,
            status_bucket: initial_bucket,
            settled_recorded: false,
            tunnel_recorded: is_opaque_tunnel,
            recorded_bytes: 0,
            error_recorded: false,
            effect_index,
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
        if let Some(slot) = self.slot_mut(node_id) {
            slot.historical_direct.observe_time(input.started_at);
        }
        let _edges = self.record_request_edges_tracked(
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
            self.for_slot_and_ancestors(node_id, |slot, is_direct| {
                slot.for_stats(is_direct, |stats, _| stats.record_content_type(ct));
            });
        }
        if input.bytes > 0 {
            self.add_bytes_upward(node_id, input.target.origin().host(), input.bytes);
        }
        if let Some(duration) = input.duration {
            let micros = self.record_duration_upward(node_id, duration);
            if let Some(slot) = self.slot_mut(node_id) {
                slot.historical_direct.observe_duration_micros(micros);
            }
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
        let record_id = entry.exchange.id();
        let outcome = entry.exchange.outcome();
        let next_bucket = StatusBucket::from_outcome(outcome);

        if next_bucket != entry.status_bucket {
            let prev = entry.status_bucket;
            self.for_slot_and_ancestors(entry.node_id, |slot, is_direct| {
                slot.for_stats(is_direct, |stats, _| {
                    stats.transition_status(prev, next_bucket);
                });
            });
            entry.status_bucket = next_bucket;
            if let Some(effect) = self.effect_mut(record_id, entry.effect_index) {
                effect.status_bucket = next_bucket;
            }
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
            if let Some(effect) = self.effect_mut(record_id, entry.effect_index) {
                effect.flags.set_error_recorded();
            }
            changed = true;
        }

        if !entry.settled_recorded && !outcome.is_in_flight() {
            entry.settled_recorded = true;
            if self.record_settlement_outcome(entry) {
                changed = true;
            }
        }

        if let Some(bytes) = entry.exchange.received_bytes()
            && bytes > entry.recorded_bytes
        {
            let delta = bytes - entry.recorded_bytes;
            entry.recorded_bytes = bytes;
            self.add_bytes_upward(entry.node_id, entry.target.origin().host(), delta);
            if let Some(effect) = self.effect_mut(record_id, entry.effect_index) {
                effect.recorded_bytes = bytes;
            }
            changed = true;
        }

        if !entry.exchange.is_live() {
            let timing = entry.exchange.timing();
            if let Some(duration) = timing.complete().or_else(|| timing.settled()) {
                let micros = self.record_duration_upward(entry.node_id, duration);
                if let Some(effect) = self.effect_mut(record_id, entry.effect_index) {
                    effect.set_recorded_duration_micros(micros);
                } else if let Some(slot) = self.slot_mut(entry.node_id) {
                    slot.historical_direct.observe_duration_micros(micros);
                }
                changed = true;
            }
        }
        changed
    }

    fn record_settlement_outcome(&mut self, entry: &mut PendingExchange) -> bool {
        let record_id = entry.exchange.id();
        let node_id = entry.node_id;
        let outcome = entry.exchange.outcome();
        let mut changed = false;
        match outcome {
            Outcome::Response(response) => {
                if let Some(media) = response.media_type() {
                    let essence = self.intern_str(media.essence());
                    self.for_slot_and_ancestors(node_id, |slot, is_direct| {
                        slot.for_stats(is_direct, |stats, _| stats.record_content_type(&essence));
                    });
                    if let Some(effect) = self.effect_mut(record_id, entry.effect_index) {
                        effect.content_type = Some(essence);
                    }
                    changed = true;
                }
                if response.status().is_redirection()
                    && let Some(location) = response.headers().get("location").next()
                    && let Some(dest) = resolve_location(&entry.target, location)
                {
                    if let Some(edge) = self.graph.record_edge_tracked(
                        entry.target.origin().host(),
                        dest.origin().host(),
                        entry.target.path_only(),
                        dest.path_only(),
                        EdgeKind::Redirect,
                    ) && let Some(effect) = self.effect_mut(record_id, entry.effect_index)
                    {
                        effect.edges.push(edge);
                    }
                    changed = true;
                }
            }
            Outcome::Tunnel(_) => {
                if !entry.tunnel_recorded {
                    entry.tunnel_recorded = true;
                    self.for_slot_and_ancestors(node_id, |slot, is_direct| {
                        slot.for_stats(is_direct, |stats, meta| {
                            stats.has_tunnel = true;
                            meta.record_tunnel();
                        });
                    });
                    if let Some(effect) = self.effect_mut(record_id, entry.effect_index) {
                        effect.flags.set_tunnel_recorded();
                    }
                    changed = true;
                }
            }
            Outcome::InFlight
            | Outcome::InspectionEstablished
            | Outcome::Failed { .. }
            | Outcome::Cancelled
            | Outcome::Incomplete => {}
        }
        changed
    }

    fn intern_query_params(&mut self, names: &[String]) -> Box<[Arc<str>]> {
        if names.is_empty() {
            return Box::new([]);
        }
        names
            .iter()
            .map(|name| self.intern_str(name))
            .collect::<Vec<_>>()
            .into_boxed_slice()
    }

    fn record_effect(
        &mut self,
        record_id: http_inspector_exchange::RecordId,
        effect: RecordedExchangeEffect,
    ) -> usize {
        let node_id = effect.node_id;
        let effect_index = match self.recorded.entry(record_id) {
            Entry::Vacant(slot) => {
                let _ = slot.insert(RecordedEffects::One(effect));
                0
            }
            Entry::Occupied(mut slot) => slot.get_mut().push(effect),
        };
        if let Some(slot) = self.slot_mut(node_id) {
            let _ = slot.direct_records.insert(record_id);
        }
        effect_index
    }

    fn effect_mut(
        &mut self,
        record_id: http_inspector_exchange::RecordId,
        index: usize,
    ) -> Option<&mut RecordedExchangeEffect> {
        self.recorded.get_mut(&record_id)?.get_mut(index)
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
