//! Concurrent fetching of resources missing from the capture into the job's
//! private directory.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;

use http_inspector_hls::transport::{MediaFetcher, TransportError, fetch_to_file};
use http_inspector_hls::{HlsUrl, ManualCredentials, SegmentStatus};
use tokio::runtime::Builder as RuntimeBuilder;
use tokio::sync::{Semaphore, watch};
use tokio::task::JoinSet;

use super::assemble::MAX_TOTAL_BYTES;
use super::progress::SharedProgress;
use super::types::{DashDownloadConfig, DashDownloadError, DashDownloadOutcome, DashResource};
use crate::plan::DashSegmentSource;

const MAX_ALLOWED_CONCURRENCY: usize = 8;

/// Fetched bytes of track `track`, resource `index` (initialization first).
pub(super) fn fetched_path(dir: &Path, track: usize, index: usize) -> PathBuf {
    dir.join(format!("t{track}-{index:06}.part"))
}

struct FetchJob {
    track: usize,
    index: usize,
    resource: DashResource,
    url: HlsUrl,
    temp_path: PathBuf,
}

enum TaskFailure {
    Cancelled,
    Error(DashDownloadError),
}

pub(super) struct FetchContext<'a> {
    pub(super) config: &'a DashDownloadConfig,
    pub(super) manual: Option<&'a ManualCredentials>,
    pub(super) work_dir: &'a Path,
    pub(super) shared: &'a Arc<SharedProgress>,
    pub(super) cancel_tx: &'a watch::Sender<bool>,
    pub(super) notify: &'a Arc<dyn Fn() + Send + Sync>,
}

/// Fetches every `Fetch` resource; `Some` ends the job early.
pub(super) fn download_missing(
    ctx: &FetchContext<'_>,
    cancel_rx: watch::Receiver<bool>,
) -> Option<DashDownloadOutcome> {
    let jobs: Vec<FetchJob> = ctx
        .config
        .plan
        .tracks()
        .enumerate()
        .flat_map(|(track, plan)| {
            plan.segments
                .iter()
                .enumerate()
                .filter(|(_, seg)| matches!(seg.source, DashSegmentSource::Fetch))
                .map(move |(index, seg)| FetchJob {
                    track,
                    index,
                    resource: DashResource {
                        track: plan.kind,
                        role: seg.role,
                    },
                    url: seg.url.clone(),
                    temp_path: fetched_path(ctx.work_dir, track, index),
                })
        })
        .collect();
    if jobs.is_empty() {
        return None;
    }
    let runtime = match RuntimeBuilder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            return Some(DashDownloadOutcome::Failed(DashDownloadError::Io(format!(
                "failed to create async runtime: {error}"
            ))));
        }
    };
    runtime.block_on(run_fetches(jobs, ctx, cancel_rx))
}

async fn run_fetches(
    jobs: Vec<FetchJob>,
    ctx: &FetchContext<'_>,
    cancel_rx: watch::Receiver<bool>,
) -> Option<DashDownloadOutcome> {
    let fetcher = MediaFetcher::new(
        ctx.config.additional_upstream_root.clone(),
        ctx.config.proxy_addr,
    )
    .with_policy(ctx.config.policy().clone());
    let semaphore = Arc::new(Semaphore::new(
        ctx.config.max_concurrency.clamp(1, MAX_ALLOWED_CONCURRENCY),
    ));
    let mut set = JoinSet::new();
    for job in jobs {
        spawn_fetch_job(&mut set, job, &fetcher, &semaphore, ctx, &cancel_rx);
    }

    let mut first_error = None;
    let mut saw_cancel = false;
    while let Some(joined) = set.join_next().await {
        let error = match joined {
            Ok(Ok(())) => {
                if ctx.shared.downloaded_bytes.load(Ordering::Relaxed) > MAX_TOTAL_BYTES {
                    DashDownloadError::TooLarge
                } else {
                    continue;
                }
            }
            Ok(Err(TaskFailure::Error(error))) => error,
            Err(join) if join.is_panic() => {
                DashDownloadError::Io("segment task panicked".to_owned())
            }
            Ok(Err(TaskFailure::Cancelled)) | Err(_) => {
                saw_cancel = true;
                continue;
            }
        };
        if first_error.is_none() {
            first_error = Some(error);
            let _ = ctx.cancel_tx.send(true);
            set.abort_all();
        }
    }
    (ctx.notify)();
    if let Some(error) = first_error {
        ctx.shared.mark_remaining_cancelled();
        return Some(DashDownloadOutcome::Failed(error));
    }
    if saw_cancel || ctx.shared.is_cancelled() {
        ctx.shared.mark_remaining_cancelled();
        return Some(DashDownloadOutcome::Cancelled);
    }
    None
}

fn spawn_fetch_job(
    set: &mut JoinSet<Result<(), TaskFailure>>,
    job: FetchJob,
    fetcher: &MediaFetcher,
    semaphore: &Arc<Semaphore>,
    ctx: &FetchContext<'_>,
    cancel_rx: &watch::Receiver<bool>,
) {
    let semaphore = Arc::clone(semaphore);
    let fetcher = fetcher.clone();
    // Attach only for resources on the approved manifest origin;
    // `fetch_to_file` also strips them permanently on any cross-origin or
    // downgrade redirect.
    let manual = ctx.manual.filter(|m| m.approves(&job.url)).cloned();
    let mut cancel = cancel_rx.clone();
    let shared = Arc::clone(ctx.shared);
    let notify = Arc::clone(ctx.notify);
    set.spawn(async move {
        let Ok(_permit) = semaphore.acquire_owned().await else {
            return Err(TaskFailure::Cancelled);
        };
        if !shared.pause.before_fetch(&shared.cancelled).await || *cancel.borrow() {
            return Err(TaskFailure::Cancelled);
        }
        shared.set_status(job.track, job.index, SegmentStatus::Downloading);
        notify();
        let bytes_shared = Arc::clone(&shared);
        let bytes_notify = Arc::clone(&notify);
        let result = fetch_to_file(
            &fetcher,
            &job.url,
            manual.as_ref(),
            &job.temp_path,
            &mut cancel,
            move |delta| {
                bytes_shared
                    .downloaded_bytes
                    .fetch_add(delta, Ordering::Relaxed);
                bytes_notify();
            },
        )
        .await;
        drop(manual);
        record_result(&shared, &job, result).inspect(|()| notify())
    });
}

fn record_result(
    shared: &SharedProgress,
    job: &FetchJob,
    result: Result<u64, TransportError>,
) -> Result<(), TaskFailure> {
    let error = match result {
        Ok(_) => {
            shared.set_status(job.track, job.index, SegmentStatus::Done);
            return Ok(());
        }
        Err(TransportError::Cancelled) => {
            shared.set_status(job.track, job.index, SegmentStatus::Cancelled);
            return Err(TaskFailure::Cancelled);
        }
        Err(error) => map_error(job.resource, error),
    };
    let status = match &error {
        DashDownloadError::HttpStatus { status, .. } => Some(*status),
        _ => None,
    };
    shared.set_status(
        job.track,
        job.index,
        SegmentStatus::Failed {
            status,
            message: error.to_string(),
        },
    );
    Err(TaskFailure::Error(error))
}

fn map_error(resource: DashResource, error: TransportError) -> DashDownloadError {
    match error {
        TransportError::HttpStatus { status } => DashDownloadError::HttpStatus { resource, status },
        TransportError::TlsSetup(detail) => DashDownloadError::TlsSetup(detail),
        TransportError::Io(error) => DashDownloadError::Io(error.to_string()),
        other @ (TransportError::Cancelled
        | TransportError::TooManyRedirects
        | TransportError::InvalidRedirect
        | TransportError::Network(_)
        | TransportError::Decode(_)) => DashDownloadError::Transfer {
            resource,
            detail: other.to_string(),
        },
    }
}
