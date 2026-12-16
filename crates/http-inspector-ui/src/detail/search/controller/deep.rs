use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::mpsc::TryRecvError;

use eframe::egui;
use http_inspector_app::analysis::search::{Query, SearchScope};
use http_inspector_app::exchange::{BodySide, BodySource, Exchange, Outcome, RecordId};
use http_inspector_app::search::{
    DeepChecked, DeepOutcome, DeepReport, DeepSearchWorker, spawn_deep_worker,
};

use std::time::Duration;

const HEALTH_CHECK: Duration = Duration::from_millis(300);

#[derive(Default)]
enum Phase {
    #[default]
    Idle,
    Pending(Vec<Exchange>, Arc<dyn BodySource>),
    Running {
        done: usize,
        total: usize,
    },
    Done,
    Unavailable,
}

#[derive(Default)]
pub(super) struct DeepSearch {
    phase: Phase,
    worker: Option<DeepSearchWorker>,
    results: HashMap<RecordId, RecordResult>,
}

impl DeepSearch {
    pub(super) const fn can_start(&self) -> bool {
        matches!(self.phase, Phase::Idle | Phase::Done)
    }

    pub(super) const fn is_unavailable(&self) -> bool {
        matches!(self.phase, Phase::Unavailable)
    }

    pub(super) fn start(
        &mut self,
        generation: u64,
        records: Vec<Exchange>,
        source: Arc<dyn BodySource>,
        context: &egui::Context,
    ) -> bool {
        if records.is_empty() || !self.can_start() {
            return false;
        }
        if self.worker.is_none() {
            match spawn_deep_worker(crate::dialogs::background_task::wake(context)) {
                Ok(worker) => self.worker = Some(worker),
                Err(error) => {
                    tracing::warn!(%error, "could not start full-body search worker");
                    self.phase = Phase::Unavailable;
                    return false;
                }
            }
        }
        if let Some(worker) = &self.worker {
            worker.supersede(generation);
        }
        self.phase = Phase::Pending(records, source);
        context.request_repaint();
        true
    }

    pub(super) fn cancel(&mut self) {
        if let Some(worker) = &self.worker {
            worker.cancel();
        }
        self.results.clear();
        if !matches!(self.phase, Phase::Unavailable) {
            self.phase = Phase::Idle;
        }
    }

    pub(super) fn reset(&mut self) {
        self.cancel();
    }

    pub(super) fn supersede(&mut self, generation: u64) {
        self.reset();
        if let Some(worker) = &self.worker {
            worker.supersede(generation);
        }
    }

    pub(super) fn checked(&self, id: RecordId) -> bool {
        self.results.contains_key(&id)
    }

    pub(super) fn matches(&self, id: RecordId) -> bool {
        self.results.get(&id).is_some_and(|result| result.matched)
    }

    pub(super) fn records_removed(&mut self, removed: &HashSet<RecordId>) {
        self.results.retain(|id, _| !removed.contains(id));
        if let Phase::Pending(records, _) = &mut self.phase {
            records.retain(|record| !removed.contains(&record.id()));
            if records.is_empty() {
                self.phase = Phase::Idle;
            }
        }
    }

    pub(super) fn update(
        &mut self,
        present: &HashMap<RecordId, &Exchange>,
        query: Option<&Arc<Query>>,
        context: &egui::Context,
    ) {
        self.results.retain(|id, _| present.contains_key(id));
        if !self.can_poll() {
            return;
        }
        let (Some(worker), Some(query)) = (&mut self.worker, query) else {
            return;
        };
        loop {
            match worker.poll_report() {
                Ok(report) if report.generation() == query.generation => match report {
                    DeepReport::Checked {
                        checked,
                        done,
                        total,
                        ..
                    } => {
                        self.phase = Phase::Running { done, total };
                        if let Some(record) = present.get(&checked.id) {
                            self.results.insert(
                                checked.id,
                                RecordResult::new(record, query.scope, checked),
                            );
                        }
                    }
                    DeepReport::Finished { .. } => {
                        self.phase = Phase::Done;
                        return;
                    }
                },
                Ok(_) => {}
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.worker = None;
                    self.results.clear();
                    self.phase = Phase::Unavailable;
                    return;
                }
            }
        }
        if let Phase::Pending(records, source) = &mut self.phase {
            records.retain(|record| present.contains_key(&record.id()));
            let total = records.len();
            if total == 0 {
                self.phase = Phase::Idle;
                return;
            }
            match worker.submit(query, std::mem::take(records), Arc::clone(source)) {
                Ok(()) => self.phase = Phase::Running { done: 0, total },
                Err(returned) => *records = returned,
            }
        }
        // A worker can exit before it posts a report or wakes the UI.
        if self.can_poll() {
            context.request_repaint_after(HEALTH_CHECK);
        }
    }

    const fn can_poll(&self) -> bool {
        matches!(self.phase, Phase::Pending(..) | Phase::Running { .. })
    }

    pub(super) const fn progress(&self) -> Option<(usize, usize)> {
        match self.phase {
            Phase::Pending(ref records, _) => Some((0, records.len())),
            Phase::Running { done, total } => Some((done, total)),
            _ => None,
        }
    }

    pub(super) fn summary(&self) -> Option<Counts> {
        matches!(self.phase, Phase::Done).then(|| {
            self.results
                .values()
                .fold(Counts::default(), |mut counts, result| {
                    counts.extra_matches += usize::from(result.matched);
                    counts.partly_stored += result.partly_stored;
                    counts.missing += result.missing;
                    counts
                })
        })
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Counts {
    pub(super) extra_matches: usize,
    pub(super) partly_stored: usize,
    missing: usize,
}

struct RecordResult {
    matched: bool,
    partly_stored: usize,
    missing: usize,
}

impl RecordResult {
    fn new(record: &Exchange, scope: SearchScope, checked: DeepChecked) -> Self {
        let mut result = Self {
            matched: checked.matched,
            partly_stored: 0,
            missing: 0,
        };
        let request = record.request().body();
        let response = match record.outcome() {
            Outcome::Response(response) => Some(response.body()),
            _ => None,
        };
        for (side, body, outcome) in [
            (BodySide::Request, request, checked.request),
            (BodySide::Response, response, checked.response),
        ] {
            let Some(body) = body.filter(|_| scope.covers_body(side)) else {
                continue;
            };
            result.partly_stored += usize::from(outcome == DeepOutcome::Incomplete);
            result.missing +=
                usize::from(outcome == DeepOutcome::NotFound && body.observed_bytes() > 0);
        }
        result
    }
}

#[cfg(test)]
mod tests;
