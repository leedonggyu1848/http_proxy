//! The capture session: the proxy, the retained record list with its memory
//! limit, and the analysis that follows every record in and out of it.

use std::collections::{BTreeSet, HashSet};
use std::sync::Arc;

use http_inspector_analysis::filter::RecordList;
use http_inspector_analysis::pipeline::AnalysisPipeline;
pub use http_inspector_analysis::url::{GraphHost, InvalidGraphHost};
use http_inspector_exchange::{BodyLifecycle, BodySource, Exchange, RecordId};

use crate::Wake;
use crate::capture::Capture;
use crate::storage::Storage;

/// Records a session keeps before the oldest is evicted for each new one.
pub const MAX_RECORDS: usize = 2_000;

/// What changed in the session since the last [`Session::poll`].
#[derive(Debug, Default, PartialEq, Eq)]
pub struct SessionEvents {
    /// Records that arrived from the proxy.
    pub arrived: usize,
    /// Records evicted to keep the list within its limit, oldest first.
    pub evicted: Vec<RecordId>,
    /// The proxy failed and was released; its notice says why.
    pub proxy_failed: bool,
}

/// Snapshot of retained records matched for selective deletion by exact
/// normalized graph host.
///
/// Pass [`Self::record_ids`] to [`Session::delete_records`] after confirmation
/// so records arriving after the preview are preserved.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DomainDeletePreview {
    /// Validated, deduplicated target graph hosts in canonical order.
    pub domains: Vec<GraphHost>,
    /// Snapshot of eligible (non-live) retained record IDs matching
    /// [`Self::domains`], in session order.
    pub record_ids: Vec<RecordId>,
    /// Retained records matching [`Self::domains`] that are currently live
    /// (in-flight HTTP, streaming bodies, open WebSocket connections, or open tunnels)
    /// and will be kept.
    pub skipped_live: usize,
}

/// The proxy, the records it captured, and the analysis over them.
pub struct Session {
    capture: Capture,
    records: RecordList<Exchange>,
    analysis: AnalysisPipeline,
    wake: Wake,
}

impl Session {
    /// Reads the capture settings from the environment and starts the
    /// analysis, which reads stored bodies from `bodies`. `wake` is called
    /// when the proxy or the analysis has something new for [`Session::poll`].
    #[must_use]
    pub fn open(bodies: Arc<dyn BodySource>, wake: Wake) -> Self {
        let analysis_wake = Arc::clone(&wake);
        Self {
            capture: Capture::from_environment(),
            records: RecordList::new(MAX_RECORDS),
            analysis: AnalysisPipeline::start(bodies, move || analysis_wake()),
            wake,
        }
    }

    /// A session keeping at most `max_records`, with a detached capture and
    /// no background analysis.
    #[must_use]
    pub fn detached(max_records: usize) -> Self {
        Self {
            capture: Capture::detached(),
            records: RecordList::new(max_records),
            analysis: AnalysisPipeline::disabled(),
            wake: Arc::new(|| {}),
        }
    }

    /// Takes the records the proxy captured, advances the analysis, and
    /// releases a proxy that failed. Call once per frame.
    pub fn poll(&mut self) -> SessionEvents {
        let mut events = SessionEvents::default();
        self.receive(&mut events);
        let _changed = self.analysis.update();
        if let Some(message) = self.capture.failure() {
            self.release_after_failure(message, &mut events);
        }
        events
    }

    /// Starts the proxy on the typed port, storing bodies in `storage`.
    pub fn start_proxy(&mut self, storage: &Storage) {
        let wake = Arc::clone(&self.wake);
        self.capture.start(storage, move || wake());
    }

    pub fn stop_proxy(&mut self) {
        if let Some(dropped) = self.capture.stop() {
            self.records.proxy_stopped(dropped);
        }
    }

    /// Drops every record and the analysis over them; the proxy keeps running.
    pub fn clear(&mut self) {
        self.records.clear(self.capture.engine_dropped());
        self.capture.credentials().clear();
        self.analysis.session_cleared();
    }

    /// Previews which retained records match the exact normalized graph hosts
    /// in `hosts` and are eligible for selective deletion right now.
    ///
    /// Each input host is validated and normalized via [`GraphHost::parse`],
    /// matching the host extracted from each exchange via
    /// `parse_exchange_target` and `OriginKey::host`. Live HTTP exchanges,
    /// open upgraded WebSocket connections, and open `CONNECT` tunnels are
    /// excluded from [`DomainDeletePreview::record_ids`] and counted in
    /// [`DomainDeletePreview::skipped_live`].
    pub fn preview_delete_domains<I, S>(
        &self,
        hosts: I,
    ) -> Result<DomainDeletePreview, InvalidGraphHost>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut domains = BTreeSet::new();
        for raw in hosts {
            let host = GraphHost::parse(raw.as_ref())?;
            let _ = domains.insert(host);
        }
        if domains.is_empty() {
            return Ok(DomainDeletePreview::default());
        }
        let mut record_ids = Vec::new();
        let mut skipped_live = 0_usize;
        for record in self.records.iter() {
            let Some(host) = GraphHost::from_exchange(record) else {
                continue;
            };
            if !domains.contains(&host) {
                continue;
            }
            if is_exchange_live(record) {
                skipped_live = skipped_live.saturating_add(1);
            } else {
                record_ids.push(record.id());
            }
        }
        Ok(DomainDeletePreview {
            domains: domains.into_iter().collect(),
            record_ids,
            skipped_live,
        })
    }

    /// Deletes the retained records identified by `ids` that are eligible
    /// (not currently live) at confirmation time, returning the IDs that were
    /// actually removed in session order.
    ///
    /// - Records absent from `ids` (including records that arrived after a
    ///   preview snapshot) are preserved.
    /// - Duplicate, unknown, evicted, and already-deleted IDs are ignored
    ///   idempotently.
    /// - Live HTTP exchanges, open upgraded WebSocket connections, and open `CONNECT`
    ///   tunnels are skipped even if listed in `ids`.
    /// - Remaining record order and eviction/drop loss counters are preserved;
    ///   [`RecordList::revision`] is incremented only when at least one record
    ///   is removed.
    /// - Incremental analysis removes only the effects of the deleted records,
    ///   preserving historical aggregates of unrelated evicted records.
    /// - Managed session body-store entries and user-exported body files are
    ///   intentionally left untouched: the body store is an append-only
    ///   session file read concurrently by background saves, deep search,
    ///   detail view, and HLS downloads, and is cleaned up automatically when
    ///   the session ends; exported files are explicit user saves.
    pub fn delete_records(&mut self, ids: impl IntoIterator<Item = RecordId>) -> Vec<RecordId> {
        let targets: HashSet<RecordId> = ids.into_iter().collect();
        if targets.is_empty() {
            return Vec::new();
        }
        let removed = self
            .records
            .remove_where(|record| targets.contains(&record.id()) && !is_exchange_live(record));
        if removed.is_empty() {
            return Vec::new();
        }
        let removed_ids: Vec<RecordId> = removed.iter().map(Exchange::id).collect();
        let _removed = self.analysis.records_removed(&removed_ids);
        removed_ids
    }

    #[must_use]
    pub const fn capture(&self) -> &Capture {
        &self.capture
    }

    pub const fn capture_mut(&mut self) -> &mut Capture {
        &mut self.capture
    }

    #[must_use]
    pub const fn records(&self) -> &RecordList<Exchange> {
        &self.records
    }

    #[must_use]
    pub fn record(&self, id: RecordId) -> Option<&Exchange> {
        self.records.iter().find(|record| record.id() == id)
    }

    #[must_use]
    pub const fn analysis(&self) -> &AnalysisPipeline {
        &self.analysis
    }

    /// Adds `record` as if the proxy had captured it.
    #[cfg(any(test, feature = "test-support"))]
    pub fn push_record(&mut self, record: Exchange) -> SessionEvents {
        let mut events = SessionEvents::default();
        self.add(record, &mut events);
        events
    }

    /// The record list itself, to arrange it without the analysis.
    #[cfg(feature = "test-support")]
    pub const fn records_mut(&mut self) -> &mut RecordList<Exchange> {
        &mut self.records
    }

    /// Replaces the analysis, as with a seeded URL map.
    #[cfg(feature = "test-support")]
    pub fn set_analysis(&mut self, analysis: AnalysisPipeline) {
        self.analysis = analysis;
    }

    fn receive(&mut self, events: &mut SessionEvents) {
        while let Some(record) = self.capture.try_receive() {
            self.add(record, events);
        }
    }

    fn add(&mut self, record: Exchange, events: &mut SessionEvents) {
        self.analysis.record_added(&record);
        events.arrived += 1;
        if let Some(evicted) = self.records.push(record) {
            events.evicted.push(evicted.id());
            self.analysis.record_evicted(&evicted);
        }
    }

    fn release_after_failure(&mut self, message: String, events: &mut SessionEvents) {
        self.receive(events);
        if let Some(dropped) = self.capture.release_failed(message) {
            self.records.proxy_stopped(dropped);
        }
        events.proxy_failed = true;
    }
}

/// Reports whether an exchange still has active protocol work and must not be
/// deleted.
///
/// Extends [`Exchange::is_live`] (in-flight HTTP, streaming response bodies,
/// open upgraded WebSocket connections, and open `CONNECT` tunnels) with
/// request-body streaming so full-duplex exchanges whose response settled
/// early are also preserved until the upload finishes.
fn is_exchange_live(exchange: &Exchange) -> bool {
    exchange.is_live()
        || exchange
            .request()
            .body()
            .is_some_and(|body| body.lifecycle() == BodyLifecycle::Streaming)
}

#[cfg(test)]
mod tests;
