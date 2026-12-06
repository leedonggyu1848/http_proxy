use std::error::Error;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::time::Instant;

use http::{Method, StatusCode};
use http_inspector_exchange::{BodySide, ExchangeBuilder, ReadBodyOutcome, ResponseFixture};

use super::{Arc, BodySource, DeepReport, DeepSearchWorker, Duration, Exchange, Query, mpsc};
use crate::filter::FilterQuery;
use crate::search::{MatchOptions, SearchScope, SearchWorker, TextTerms};

type TestResult = Result<(), Box<dyn Error>>;
type WorkerHarness = (DeepSearchWorker, Receiver<()>, Receiver<()>);
const TIMEOUT: Duration = Duration::from_secs(5);

struct Exit(Sender<()>);
impl Drop for Exit {
    fn drop(&mut self) {
        let _ = self.0.send(());
    }
}

fn new_worker() -> Result<WorkerHarness, Box<dyn Error>> {
    let (wake, wakes) = mpsc::channel();
    let (exit, exited) = mpsc::channel();
    let exit = Exit(exit);
    let worker = DeepSearchWorker::spawn(move || {
        let _ = &exit;
        let _ = wake.send(());
    })?;
    worker.supersede(1);
    Ok((worker, wakes, exited))
}

fn query(generation: u64) -> Result<Arc<Query>, Box<dyn Error>> {
    Ok(Arc::new(Query {
        generation,
        terms: TextTerms::compile(&FilterQuery::parse("needle").text, MatchOptions::default())?,
        scope: SearchScope::All,
    }))
}

fn record() -> Result<Exchange, Box<dyn Error>> {
    Ok(ExchangeBuilder::http(Method::GET, "http://localhost/api")?
        .respond(ResponseFixture::new(StatusCode::OK))?)
}

struct Source;
impl BodySource for Source {
    fn read(&self, _: &Exchange, _: BodySide, _: usize) -> ReadBodyOutcome {
        ReadBodyOutcome::Complete(b"needle".to_vec())
    }
}

struct Blocked {
    entered: Sender<()>,
    release: Mutex<Receiver<()>>,
    reads: AtomicUsize,
}
impl BodySource for Blocked {
    fn read(&self, _: &Exchange, _: BodySide, _: usize) -> ReadBodyOutcome {
        self.reads.fetch_add(1, Ordering::Relaxed);
        let _ = self.entered.send(());
        assert!(
            self.release
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .recv_timeout(TIMEOUT)
                .is_ok()
        );
        ReadBodyOutcome::Complete(b"needle".to_vec())
    }
}

fn blocked() -> (Arc<Blocked>, Receiver<()>, Sender<()>) {
    let (entered, waiting) = mpsc::channel();
    let (release, released) = mpsc::channel();
    (
        Arc::new(Blocked {
            entered,
            release: Mutex::new(released),
            reads: AtomicUsize::new(0),
        }),
        waiting,
        release,
    )
}

fn next(worker: &DeepSearchWorker, wakes: &Receiver<()>) -> Result<DeepReport, Box<dyn Error>> {
    let until = Instant::now() + TIMEOUT;
    loop {
        if let Some(report) = worker.try_report() {
            return Ok(report);
        }
        wakes.recv_timeout(until.saturating_duration_since(Instant::now()))?;
    }
}

fn submit(
    worker: &mut DeepSearchWorker,
    query: &Arc<Query>,
    records: Vec<Exchange>,
    source: Arc<dyn BodySource>,
) -> TestResult {
    worker
        .submit(query, records, source)
        .map_err(|_| "submission rejected".into())
}

#[test]
fn reports_one_record_at_a_time_then_explicit_finished_including_empty_runs() -> TestResult {
    let (mut worker, wakes, exited) = new_worker()?;
    let records = vec![record()?, record()?];
    let ids: Vec<_> = records.iter().map(Exchange::id).collect();
    submit(&mut worker, &query(1)?, records, Arc::new(Source))?;
    for (index, id) in ids.iter().enumerate() {
        let report = next(&worker, &wakes)?;
        assert!(
            matches!(report, DeepReport::Checked { generation: 1, checked, done, total: 2 } if checked.id == *id && checked.matched && done == index + 1)
        );
    }
    assert_eq!(
        next(&worker, &wakes)?,
        DeepReport::Finished { generation: 1 }
    );
    submit(&mut worker, &query(1)?, Vec::new(), Arc::new(Source))?;
    assert_eq!(
        next(&worker, &wakes)?,
        DeepReport::Finished { generation: 1 }
    );
    drop(worker);
    exited.recv_timeout(TIMEOUT)?;
    Ok(())
}

#[test]
fn cancellation_and_supersession_during_writer_wait_drop_result_and_remaining_records() -> TestResult
{
    for supersede in [false, true] {
        let (mut worker, wakes, exited) = new_worker()?;
        let (source, waiting, release) = blocked();
        submit(
            &mut worker,
            &query(1)?,
            vec![record()?, record()?],
            source.clone(),
        )?;
        waiting.recv_timeout(TIMEOUT)?;
        let generation = if supersede {
            worker.supersede(2);
            2
        } else {
            worker.cancel();
            1
        };
        submit(
            &mut worker,
            &query(generation)?,
            Vec::new(),
            Arc::new(Source),
        )?;
        release.send(())?;
        assert_eq!(next(&worker, &wakes)?, DeepReport::Finished { generation });
        assert_eq!(source.reads.load(Ordering::Relaxed), 1);
        assert!(worker.try_report().is_none());
        drop(worker);
        exited.recv_timeout(TIMEOUT)?;
    }
    Ok(())
}

#[test]
fn blocked_deep_read_does_not_delay_preview_worker() -> TestResult {
    let (mut deep, _, exited) = new_worker()?;
    let (source, waiting, release) = blocked();
    submit(&mut deep, &query(1)?, vec![record()?], source)?;
    waiting.recv_timeout(TIMEOUT)?;
    let (wake, wakes) = mpsc::channel();
    let preview = SearchWorker::spawn(move || {
        let _ = wake.send(());
    })?;
    preview.supersede(1);
    preview
        .submit(&query(1)?, vec![record()?], None)
        .map_err(|_| "preview rejected")?;
    let result = wakes.recv_timeout(TIMEOUT);
    deep.cancel();
    release.send(())?;
    result?;
    assert!(preview.try_report().is_some());
    drop(deep);
    exited.recv_timeout(TIMEOUT)?;
    Ok(())
}

#[test]
fn owned_snapshot_survives_caller_removing_records() -> TestResult {
    let (mut worker, wakes, exited) = new_worker()?;
    let (source, waiting, release) = blocked();
    let mut records = vec![record()?];
    let id = records.first().ok_or("missing record")?.id();
    submit(&mut worker, &query(1)?, records.clone(), source)?;
    waiting.recv_timeout(TIMEOUT)?;
    records.clear();
    release.send(())?;
    waiting.recv_timeout(TIMEOUT)?;
    release.send(())?;
    assert!(
        matches!(next(&worker, &wakes)?, DeepReport::Checked { checked, .. } if checked.id == id && checked.matched)
    );
    assert_eq!(
        next(&worker, &wakes)?,
        DeepReport::Finished { generation: 1 }
    );
    drop(worker);
    exited.recv_timeout(TIMEOUT)?;
    Ok(())
}

#[test]
fn drop_does_not_join_blocked_reader_and_releases_source_after_read_returns() -> TestResult {
    let (mut worker, _, exited) = new_worker()?;
    let (source, waiting, release) = blocked();
    let weak = Arc::downgrade(&source);
    submit(&mut worker, &query(1)?, vec![record()?], source)?;
    waiting.recv_timeout(TIMEOUT)?;
    let (dropped, done) = mpsc::channel();
    std::thread::spawn(move || {
        drop(worker);
        let _ = dropped.send(());
    });
    let result = done.recv_timeout(TIMEOUT);
    release.send(())?;
    result?;
    exited.recv_timeout(TIMEOUT)?;
    assert!(weak.upgrade().is_none());
    Ok(())
}

#[test]
fn queued_stale_jobs_and_late_reports_are_discarded_even_with_same_generation() -> TestResult {
    let (mut worker, wakes, exited) = new_worker()?;
    submit(&mut worker, &query(1)?, vec![record()?], Arc::new(Source))?;
    wakes.recv_timeout(TIMEOUT)?;
    worker.cancel();
    assert!(worker.try_report().is_none());
    submit(&mut worker, &query(1)?, Vec::new(), Arc::new(Source))?;
    assert_eq!(
        next(&worker, &wakes)?,
        DeepReport::Finished { generation: 1 }
    );
    worker.supersede(2);
    assert!(
        worker
            .submit(&query(1)?, vec![record()?], Arc::new(Source))
            .is_err()
    );
    assert!(worker.try_report().is_none());
    drop(worker);
    exited.recv_timeout(TIMEOUT)?;
    Ok(())
}

#[test]
fn full_report_queue_does_not_prevent_cancellation_or_shutdown() -> TestResult {
    let (mut worker, wakes, exited) = new_worker()?;
    submit(
        &mut worker,
        &query(1)?,
        vec![record()?; super::REPORT_CAPACITY + 2],
        Arc::new(Source),
    )?;
    for _ in 0..super::REPORT_CAPACITY {
        wakes.recv_timeout(TIMEOUT)?;
    }
    worker.cancel();
    submit(&mut worker, &query(1)?, Vec::new(), Arc::new(Source))?;
    assert_eq!(
        next(&worker, &wakes)?,
        DeepReport::Finished { generation: 1 }
    );
    drop(worker);
    exited.recv_timeout(TIMEOUT)?;
    let (mut worker, wakes, exited) = new_worker()?;
    submit(
        &mut worker,
        &query(1)?,
        vec![record()?; super::REPORT_CAPACITY + 2],
        Arc::new(Source),
    )?;
    for _ in 0..super::REPORT_CAPACITY {
        wakes.recv_timeout(TIMEOUT)?;
    }
    drop(worker);
    exited.recv_timeout(TIMEOUT)?;
    Ok(())
}

#[test]
fn queued_superseded_snapshot_is_never_read_and_busy_submission_returns_snapshot() -> TestResult {
    let (mut worker, wakes, exited) = new_worker()?;
    let (source, waiting, release) = blocked();
    submit(&mut worker, &query(1)?, vec![record()?], source)?;
    waiting.recv_timeout(TIMEOUT)?;
    let (queued_source, queued_waiting, _) = blocked();
    let queued_weak = Arc::downgrade(&queued_source);
    submit(&mut worker, &query(1)?, vec![record()?], queued_source)?;
    let rejected = record()?;
    let rejected_id = rejected.id();
    let returned = worker
        .submit(&query(1)?, vec![rejected], Arc::new(Source))
        .err()
        .ok_or("expected full queue")?;
    assert_eq!(returned.first().map(Exchange::id), Some(rejected_id));
    worker.supersede(2);
    release.send(())?;
    assert!(queued_waiting.recv_timeout(TIMEOUT).is_err());
    assert!(queued_weak.upgrade().is_none());
    submit(&mut worker, &query(2)?, Vec::new(), Arc::new(Source))?;
    assert_eq!(
        next(&worker, &wakes)?,
        DeepReport::Finished { generation: 2 }
    );
    drop(worker);
    exited.recv_timeout(TIMEOUT)?;
    Ok(())
}

#[test]
fn excluded_only_and_non_body_queries_are_rejected_without_reading() -> TestResult {
    let (mut worker, _, exited) = new_worker()?;
    let (source, waiting, _) = blocked();
    for (text, scope) in [("-needle", SearchScope::All), ("needle", SearchScope::Url)] {
        let query = Arc::new(Query {
            generation: 1,
            terms: TextTerms::compile(&FilterQuery::parse(text).text, MatchOptions::default())?,
            scope,
        });
        assert!(
            worker
                .submit(&query, vec![record()?], source.clone())
                .is_err()
        );
    }
    drop(source);
    assert!(waiting.recv_timeout(TIMEOUT).is_err());
    drop(worker);
    exited.recv_timeout(TIMEOUT)?;
    Ok(())
}

#[test]
fn spawn_failure_returns_error_without_running_work_inline() {
    let result = DeepSearchWorker::spawn_with(
        || {},
        |run| {
            drop(run);
            Err(std::io::Error::other("injected thread creation failure"))
        },
    );
    assert!(
        matches!(result, Err(error) if error.to_string() == "injected thread creation failure")
    );
}
