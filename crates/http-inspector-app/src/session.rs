//! The capture session: the proxy, the retained record list with its memory
//! limit, and the analysis that follows every record in and out of it.

use std::sync::Arc;

use http_inspector_analysis::filter::RecordList;
use http_inspector_analysis::pipeline::AnalysisPipeline;
use http_inspector_core::recording::BodyStore;
use http_inspector_exchange::{BodySource, Exchange, RecordId};

use crate::Wake;
use crate::capture::Capture;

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

    /// Starts the proxy on the typed port, storing bodies in `store`.
    pub fn start_proxy(&mut self, store: Option<&BodyStore>) {
        let wake = Arc::clone(&self.wake);
        self.capture.start(store, move || wake());
    }

    pub fn stop_proxy(&mut self) {
        if let Some(dropped) = self.capture.stop() {
            self.records.proxy_stopped(dropped);
        }
    }

    /// Drops every record and the analysis over them; the proxy keeps running.
    pub fn clear(&mut self) {
        self.records.clear(self.capture.engine_dropped());
        self.analysis.session_cleared();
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
    #[cfg(feature = "test-support")]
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

#[cfg(test)]
mod tests;
