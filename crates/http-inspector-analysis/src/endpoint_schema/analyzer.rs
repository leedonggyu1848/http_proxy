//! Background thread that describes finished exchanges.
//!
//! The UI thread only queues exchanges and merges finished observations.
//! This thread reads completed bodies from the [`BodySource`] and parses
//! them, so neither the UI nor the forwarding path waits for disk or parsing.

use std::collections::HashSet;
use std::io;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;

use super::endpoint::EndpointObservation;
use super::observe::observe_exchange;
use super::store::{EndpointKey, EndpointSchemas};
use http_inspector_exchange::{BodySource, Exchange, RecordId};

/// Exchanges that may wait in the queue to the analysis thread.
const JOB_CAPACITY: usize = 4_096;
/// Finished observations that may wait for the UI thread.
const RESULT_CAPACITY: usize = 1_024;

fn lock_recovering<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

struct Job {
    generation: u64,
    record_id: RecordId,
    key: EndpointKey,
    exchange: Exchange,
}

struct Finished {
    generation: u64,
    record_id: RecordId,
    key: EndpointKey,
    observation: EndpointObservation,
}

/// Handle to the schema analysis thread. Dropping it stops the thread
/// after its current exchange.
#[derive(Debug)]
pub struct SchemaAnalyzer {
    jobs: SyncSender<Job>,
    results: Receiver<Finished>,
    generation: Arc<AtomicU64>,
    cancelled: Arc<Mutex<HashSet<RecordId>>>,
    in_flight: HashSet<RecordId>,
    evicted_in_flight: HashSet<RecordId>,
    skipped_records: Vec<RecordId>,
    skipped_historical: u64,
}

impl std::fmt::Debug for Job {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Job")
            .field("generation", &self.generation)
            .finish_non_exhaustive()
    }
}

impl std::fmt::Debug for Finished {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Finished")
            .field("generation", &self.generation)
            .finish_non_exhaustive()
    }
}

impl SchemaAnalyzer {
    /// Starts the analysis thread, which reads structured bodies from
    /// `bodies`. `wake` is called after each finished exchange so the UI
    /// can merge it.
    pub fn spawn(
        bodies: Arc<dyn BodySource>,
        wake: impl Fn() + Send + 'static,
    ) -> io::Result<Self> {
        let (jobs, job_receiver) = sync_channel(JOB_CAPACITY);
        let (result_sender, results) = sync_channel(RESULT_CAPACITY);
        let generation = Arc::new(AtomicU64::new(0));
        let worker_generation = Arc::clone(&generation);
        let cancelled = Arc::new(Mutex::new(HashSet::new()));
        let worker_cancelled = Arc::clone(&cancelled);
        let _detached = thread::Builder::new()
            .name("endpoint-schema".to_owned())
            .spawn(move || {
                Worker {
                    jobs: job_receiver,
                    results: result_sender,
                    generation: worker_generation,
                    cancelled: worker_cancelled,
                    bodies,
                }
                .run(&wake);
            })?;
        Ok(Self {
            jobs,
            results,
            generation,
            cancelled,
            in_flight: HashSet::new(),
            evicted_in_flight: HashSet::new(),
            skipped_records: Vec::new(),
            skipped_historical: 0,
        })
    }

    /// Queues a finished `exchange` for description without waiting. Counts
    /// live exchanges and exchanges that cannot be queued as skipped.
    pub fn submit(&mut self, key: EndpointKey, exchange: Exchange) {
        let record_id = exchange.id();
        if exchange.is_live() {
            self.skipped_records.push(record_id);
            return;
        }
        let job = Job {
            generation: self.generation.load(Ordering::Acquire),
            record_id,
            key,
            exchange,
        };
        if self.jobs.try_send(job).is_err() {
            self.skipped_records.push(record_id);
        } else {
            let _ = self.in_flight.insert(record_id);
        }
    }

    /// Marks `id` as evicted from the retained session list so any in-flight
    /// background result or pending skip folds into permanent history.
    pub(crate) fn evict_record(&mut self, id: RecordId) {
        let before = self.skipped_records.len();
        self.skipped_records.retain(|skipped| *skipped != id);
        let moved = u64::try_from(before.saturating_sub(self.skipped_records.len())).unwrap_or(0);
        self.skipped_historical = self.skipped_historical.saturating_add(moved);
        if self.in_flight.contains(&id) {
            let _ = self.evicted_in_flight.insert(id);
        }
    }

    /// Cancels any queued or in-flight background analysis for `targets` so late
    /// worker results are dropped instead of re-entering [`EndpointSchemas`].
    pub(crate) fn cancel_records(&mut self, targets: &HashSet<RecordId>) {
        if targets.is_empty() {
            return;
        }
        self.skipped_records.retain(|id| !targets.contains(id));
        let mut cancelled = lock_recovering(&self.cancelled);
        for &id in targets {
            let _ = self.evicted_in_flight.remove(&id);
            if self.in_flight.remove(&id) {
                let _ = cancelled.insert(id);
            }
        }
    }

    /// Discards every queued exchange, as on `Clear`.
    pub fn reset(&mut self) {
        let _previous = self.generation.fetch_add(1, Ordering::AcqRel);
        lock_recovering(&self.cancelled).clear();
        self.in_flight.clear();
        self.evicted_in_flight.clear();
        self.skipped_records.clear();
        self.skipped_historical = 0;
        while self.results.try_recv().is_ok() {}
    }

    /// Merges finished observations into `schemas` without waiting.
    /// Returns `true` when anything changed.
    pub fn drain_into(&mut self, schemas: &mut EndpointSchemas) -> bool {
        let current = self.generation.load(Ordering::Acquire);
        let mut changed = false;
        while let Ok(finished) = self.results.try_recv() {
            if finished.generation != current {
                continue;
            }
            if lock_recovering(&self.cancelled).remove(&finished.record_id) {
                continue;
            }
            let _ = self.in_flight.remove(&finished.record_id);
            if self.evicted_in_flight.remove(&finished.record_id) {
                schemas.record(&finished.key, &finished.observation);
            } else {
                schemas.record_retained(finished.record_id, &finished.key, finished.observation);
            }
            changed = true;
        }
        for id in self.skipped_records.drain(..) {
            schemas.note_skipped_record(id);
            changed = true;
        }
        if self.skipped_historical > 0 {
            schemas.note_skipped(std::mem::take(&mut self.skipped_historical));
            changed = true;
        }
        changed
    }
}

struct Worker {
    jobs: Receiver<Job>,
    results: SyncSender<Finished>,
    generation: Arc<AtomicU64>,
    cancelled: Arc<Mutex<HashSet<RecordId>>>,
    bodies: Arc<dyn BodySource>,
}

impl Worker {
    fn run(self, wake: &dyn Fn()) {
        while let Ok(Job {
            generation,
            record_id,
            key,
            exchange,
        }) = self.jobs.recv()
        {
            if generation != self.generation.load(Ordering::Acquire) {
                continue;
            }
            if lock_recovering(&self.cancelled).remove(&record_id) {
                continue;
            }
            let observation = observe_exchange(&exchange, self.bodies.as_ref());
            drop(exchange);
            if generation != self.generation.load(Ordering::Acquire)
                || lock_recovering(&self.cancelled).remove(&record_id)
            {
                continue;
            }
            let finished = Finished {
                generation,
                record_id,
                key,
                observation,
            };
            if self.results.send(finished).is_err() {
                return;
            }
            wake();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::error::Error;

    use http::{Method, StatusCode};
    use http_inspector_exchange::{ExchangeBuilder, ResponseFixture};

    use super::*;
    use crate::url_map::UrlMap;

    #[test]
    fn full_queue_counts_the_exchange_as_skipped() -> Result<(), Box<dyn Error>> {
        let (jobs, pending) = sync_channel(1);
        let (_results, results) = sync_channel(1);
        let mut analyzer = SchemaAnalyzer {
            jobs,
            results,
            generation: Arc::new(AtomicU64::new(0)),
            cancelled: Arc::new(Mutex::new(HashSet::new())),
            in_flight: HashSet::new(),
            evicted_in_flight: HashSet::new(),
            skipped_records: Vec::new(),
            skipped_historical: 0,
        };
        let exchange = ExchangeBuilder::http(Method::GET, "http://fixture.test/api")?
            .respond(ResponseFixture::new(StatusCode::NO_CONTENT))?;
        let node = UrlMap::new()
            .observe_exchange(&exchange)
            .ok_or("missing node")?;
        let key = EndpointKey {
            node,
            method: Method::GET,
        };
        analyzer.submit(key.clone(), exchange.clone());
        analyzer.submit(key, exchange);

        let mut schemas = EndpointSchemas::new();
        assert!(analyzer.drain_into(&mut schemas));
        assert_eq!(schemas.skipped_requests(), 1);
        assert!(!analyzer.drain_into(&mut schemas));
        assert!(pending.try_recv().is_ok());
        assert!(pending.try_recv().is_err());
        Ok(())
    }
}
