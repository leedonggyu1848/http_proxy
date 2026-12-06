use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TryRecvError, TrySendError};
use std::time::Duration;

use http_inspector_exchange::{BodySource, Exchange};

use super::{DeepChecked, Query, check};

const REPORT_CAPACITY: usize = 64;

/// One record per progress report; completion is always explicit.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DeepReport {
    Checked {
        generation: u64,
        checked: DeepChecked,
        done: usize,
        total: usize,
    },
    Finished {
        generation: u64,
    },
}

impl DeepReport {
    #[must_use]
    pub const fn generation(self) -> u64 {
        match self {
            Self::Checked { generation, .. } | Self::Finished { generation } => generation,
        }
    }
}

struct Job {
    query: Arc<Query>,
    records: Vec<Exchange>,
    source: Arc<dyn BodySource>,
    cancelled: Arc<AtomicBool>,
}

struct Envelope {
    report: DeepReport,
    cancelled: Arc<AtomicBool>,
}

/// Separate from preview search so a blocked store read cannot delay typing.
///
/// Call `supersede` when the query changes and `cancel` for an explicit stop.
/// Neither waits for a pending read. Drop cancels too, without joining a thread
/// which may still be waiting for the body writer.
pub struct DeepSearchWorker {
    jobs: SyncSender<Job>,
    reports: Receiver<Envelope>,
    latest: Arc<AtomicU64>,
    cancelled: Arc<AtomicBool>,
}

impl DeepSearchWorker {
    /// Returns thread creation errors without running body reads inline.
    pub fn spawn(wake: impl Fn() + Send + 'static) -> io::Result<Self> {
        Self::spawn_with(wake, |run| {
            std::thread::Builder::new()
                .name("deep-body-search".to_owned())
                .spawn(run)
                .map(|_| ())
        })
    }

    fn spawn_with(
        wake: impl Fn() + Send + 'static,
        start: impl FnOnce(Box<dyn FnOnce() + Send>) -> io::Result<()>,
    ) -> io::Result<Self> {
        let (jobs, receiver) = mpsc::sync_channel::<Job>(1);
        let (sender, reports) = mpsc::sync_channel(REPORT_CAPACITY);
        let latest = Arc::new(AtomicU64::new(0));
        let thread_latest = Arc::clone(&latest);
        start(Box::new(move || {
            while let Ok(job) = receiver.recv() {
                run(&job, &sender, &thread_latest, &wake);
            }
        }))?;
        Ok(Self {
            jobs,
            reports,
            latest,
            cancelled: Arc::new(AtomicBool::new(true)),
        })
    }

    pub fn supersede(&self, generation: u64) {
        self.cancel();
        self.latest.store(generation, Ordering::Release);
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
    }

    /// Queues a snapshot after preview search has finished. A successful submit
    /// cancels the preceding run, even when it used the same query generation.
    ///
    /// Returns the snapshot if busy, stale, or given only exclusions/a non-body
    /// scope. Retry a busy submission on a later frame; never read inline.
    pub fn submit(
        &mut self,
        query: &Arc<Query>,
        records: Vec<Exchange>,
        source: Arc<dyn BodySource>,
    ) -> Result<(), Vec<Exchange>> {
        if query.generation != self.latest.load(Ordering::Acquire)
            || !query.scope.covers_bodies()
            || !query.terms.supports_deep_search()
        {
            return Err(records);
        }
        let cancelled = Arc::new(AtomicBool::new(false));
        let job = Job {
            query: Arc::clone(query),
            records,
            source,
            cancelled: Arc::clone(&cancelled),
        };
        self.jobs.try_send(job).map_err(|error| match error {
            TrySendError::Full(job) | TrySendError::Disconnected(job) => job.records,
        })?;
        self.cancel();
        self.cancelled = cancelled;
        Ok(())
    }

    /// Discards queued reports from cancelled runs and older generations.
    #[must_use]
    pub fn try_report(&self) -> Option<DeepReport> {
        self.poll_report().ok()
    }

    /// Distinguishes a temporarily empty queue from a stopped worker.
    /// Buffered reports are delivered before disconnection is reported.
    pub fn poll_report(&self) -> Result<DeepReport, TryRecvError> {
        loop {
            let envelope = self.reports.try_recv()?;
            if !envelope.cancelled.load(Ordering::Acquire)
                && envelope.report.generation() == self.latest.load(Ordering::Acquire)
            {
                return Ok(envelope.report);
            }
        }
    }
}

impl Drop for DeepSearchWorker {
    fn drop(&mut self) {
        self.cancel();
    }
}

fn run(job: &Job, reports: &SyncSender<Envelope>, latest: &AtomicU64, wake: &impl Fn()) {
    let current = || {
        !job.cancelled.load(Ordering::Acquire)
            && latest.load(Ordering::Acquire) == job.query.generation
    };
    let send = |report| {
        let mut envelope = Envelope {
            report,
            cancelled: Arc::clone(&job.cancelled),
        };
        while current() {
            match reports.try_send(envelope) {
                Ok(()) => {
                    wake();
                    return true;
                }
                Err(TrySendError::Disconnected(_)) => return false,
                Err(TrySendError::Full(pending)) => envelope = pending,
            }
            // A full result queue must not prevent cancellation or shutdown.
            std::thread::park_timeout(Duration::from_millis(5));
        }
        false
    };
    for (index, record) in job.records.iter().enumerate() {
        let Some(checked) = check(record, &job.query, job.source.as_ref(), &current) else {
            return;
        };
        if !send(DeepReport::Checked {
            generation: job.query.generation,
            checked,
            done: index + 1,
            total: job.records.len(),
        }) {
            return;
        }
    }
    send(DeepReport::Finished {
        generation: job.query.generation,
    });
}

#[cfg(test)]
mod tests;
