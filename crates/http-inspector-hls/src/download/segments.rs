//! Concurrent fetching of segments missing from the capture into temporary
//! files, with bounded concurrency, cancellation, and failure mapping.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use tempfile::TempDir;
use tokio::runtime::Builder as RuntimeBuilder;
use tokio::sync::{Semaphore, watch};
use tokio::task::JoinSet;

use super::super::fetch::{FetchError, FetchRequest, SegmentFetcher, fetch_segment_to_file};
use super::super::headers::SafeRequestHeaders;
use super::super::manual::ManualCredentials;
use super::super::plan::SegmentSource;
use super::super::url::HlsUrl;
use super::merge::{segment_display_name, segment_temp_path};
use super::progress::SharedProgress;
use super::types::{HlsDownloadConfig, HlsDownloadError, HlsDownloadOutcome, SegmentStatus};

const MAX_ALLOWED_CONCURRENCY: usize = 8;

struct FetchJob {
    index: usize,
    name: String,
    url: HlsUrl,
    headers: SafeRequestHeaders,
    manual: Option<ManualCredentials>,
    automatic: bool,
    temp_path: PathBuf,
}

struct FetchRunnerContext {
    concurrency: usize,
    base_fetcher: SegmentFetcher,
    shared: Arc<SharedProgress>,
    cancel_tx: watch::Sender<bool>,
    cancel_rx: watch::Receiver<bool>,
    notify: Arc<dyn Fn() + Send + Sync>,
}

/// Download configuration plus the manual credentials owned by the worker.
pub(super) struct JobInputs<'a> {
    pub(super) config: &'a HlsDownloadConfig,
    pub(super) manual: Option<&'a ManualCredentials>,
}

pub(super) fn download_missing_segments(
    inputs: &JobInputs<'_>,
    work_dir: &TempDir,
    shared: &Arc<SharedProgress>,
    cancel_tx: &watch::Sender<bool>,
    cancel_rx: watch::Receiver<bool>,
    notify: &Arc<dyn Fn() + Send + Sync>,
) -> Option<HlsDownloadOutcome> {
    let JobInputs { config, manual } = *inputs;
    let jobs: Vec<FetchJob> = config
        .plan
        .segments
        .iter()
        .filter_map(|seg| match &seg.source {
            SegmentSource::Cached(_) => None,
            SegmentSource::Fetch { headers } => Some(FetchJob {
                index: seg.segment.index,
                name: segment_display_name(seg, config),
                url: seg.segment.url.clone(),
                automatic: config.policy().is_automatic(),
                headers: if config.policy().is_automatic() {
                    headers.for_cross_origin_redirect()
                } else {
                    headers.clone()
                },
                manual: manual
                    .filter(|manual| {
                        manual.approves_plan(&config.plan) && manual.approves(&seg.segment.url)
                    })
                    .cloned(),
                temp_path: segment_temp_path(work_dir.path(), seg.segment.index),
            }),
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
            return Some(HlsDownloadOutcome::Failed(HlsDownloadError::Io(format!(
                "failed to create async runtime: {error}"
            ))));
        }
    };

    let mut base_fetcher =
        SegmentFetcher::new(config.additional_upstream_root.clone(), config.proxy_addr);
    base_fetcher.policy = config.policy().clone();
    let ctx = FetchRunnerContext {
        concurrency: config.max_concurrency.clamp(1, MAX_ALLOWED_CONCURRENCY),
        base_fetcher,
        shared: Arc::clone(shared),
        cancel_tx: cancel_tx.clone(),
        cancel_rx,
        notify: Arc::clone(notify),
    };

    runtime.block_on(run_concurrent_fetches(jobs, ctx))
}

async fn run_concurrent_fetches(
    jobs: Vec<FetchJob>,
    ctx: FetchRunnerContext,
) -> Option<HlsDownloadOutcome> {
    let semaphore = Arc::new(Semaphore::new(ctx.concurrency));
    let mut set = JoinSet::new();

    for job in jobs {
        spawn_segment_job(&mut set, job, &semaphore, &ctx);
    }

    let mut first_error: Option<HlsDownloadError> = None;
    let mut saw_cancel = false;

    while let Some(joined) = set.join_next().await {
        match joined {
            Ok(Ok(())) => {}
            Ok(Err(TaskFailure::Error(error))) => {
                if first_error.is_none() {
                    first_error = Some(error);
                    let _ = ctx.cancel_tx.send(true);
                    set.abort_all();
                }
            }
            Err(join_err) if !join_err.is_cancelled() => {
                if first_error.is_none() {
                    first_error = Some(HlsDownloadError::Io(format!(
                        "segment task panicked: {join_err}"
                    )));
                    let _ = ctx.cancel_tx.send(true);
                    set.abort_all();
                }
            }
            Ok(Err(TaskFailure::Cancelled)) | Err(_) => {
                saw_cancel = true;
            }
        }
    }

    if let Some(error) = first_error {
        ctx.shared.mark_remaining_cancelled();
        return Some(HlsDownloadOutcome::Failed(error));
    }
    if ctx.shared.cancelled.load(Ordering::Acquire) || saw_cancel {
        ctx.shared.mark_remaining_cancelled();
        return Some(HlsDownloadOutcome::Cancelled);
    }
    None
}

fn spawn_segment_job(
    set: &mut JoinSet<Result<(), TaskFailure>>,
    job: FetchJob,
    semaphore: &Arc<Semaphore>,
    ctx: &FetchRunnerContext,
) {
    let permit_sem = Arc::clone(semaphore);
    let fetcher = ctx.base_fetcher.clone();
    let mut task_cancel = ctx.cancel_rx.clone();
    let task_shared = Arc::clone(&ctx.shared);
    let task_notify = Arc::clone(&ctx.notify);

    set.spawn(async move {
        let Ok(_permit) = permit_sem.acquire_owned().await else {
            return Err(TaskFailure::Cancelled);
        };
        if !task_shared.pause.before_fetch(&task_shared.cancelled).await || *task_cancel.borrow() {
            return Err(TaskFailure::Cancelled);
        }
        task_shared.set_segment_status(job.index, SegmentStatus::Downloading);
        task_notify();

        let bytes_shared = Arc::clone(&task_shared);
        let bytes_notify = Arc::clone(&task_notify);
        let result = fetch_segment_to_file(
            &fetcher,
            FetchRequest {
                url: &job.url,
                headers: &job.headers,
                manual: job.manual.as_ref(),
            },
            &job.temp_path,
            &mut task_cancel,
            move |delta| {
                bytes_shared
                    .downloaded_bytes
                    .fetch_add(delta, Ordering::Relaxed);
                bytes_notify();
            },
        )
        .await;

        record_segment_fetch_result(&task_shared, &task_notify, &job, result)
    });
}

fn record_segment_fetch_result(
    shared: &SharedProgress,
    notify: &Arc<dyn Fn() + Send + Sync>,
    job: &FetchJob,
    result: Result<u64, FetchError>,
) -> Result<(), TaskFailure> {
    match result {
        Ok(_) => {
            shared.set_segment_status(job.index, SegmentStatus::Done);
            shared.downloaded_segments.fetch_add(1, Ordering::AcqRel);
            shared.completed_segments.fetch_add(1, Ordering::AcqRel);
            notify();
            Ok(())
        }
        Err(FetchError::Cancelled) => {
            shared.set_segment_status(job.index, SegmentStatus::Cancelled);
            notify();
            Err(TaskFailure::Cancelled)
        }
        Err(error) => {
            let mapped = map_fetch_error(job, error);
            let status_code = match &mapped {
                HlsDownloadError::HttpStatus { status, .. } => Some(*status),
                _ => None,
            };
            shared.set_segment_status(
                job.index,
                SegmentStatus::Failed {
                    status: status_code,
                    message: mapped.to_string(),
                },
            );
            notify();
            Err(TaskFailure::Error(mapped))
        }
    }
}

enum TaskFailure {
    Cancelled,
    Error(HlsDownloadError),
}

fn map_fetch_error(job: &FetchJob, error: FetchError) -> HlsDownloadError {
    let segment_index = job.index;
    let segment_number = segment_index + 1;
    let name = job.name.clone();
    match error {
        FetchError::HttpStatus { status, reason } => HlsDownloadError::HttpStatus {
            segment_index,
            segment_number,
            segment_name: name,
            segment_url: if job.automatic {
                String::new()
            } else {
                job.url.as_str().to_owned()
            },
            status,
            reason,
        },
        FetchError::TooManyRedirects => HlsDownloadError::TooManyRedirects {
            segment_index,
            segment_number,
            segment_name: name,
        },
        FetchError::InvalidRedirect(detail) => HlsDownloadError::InvalidRedirect {
            segment_index,
            segment_number,
            segment_name: name,
            detail,
        },
        FetchError::Network(detail) => HlsDownloadError::Network {
            segment_index,
            segment_number,
            segment_name: name,
            detail,
        },
        FetchError::Decode(detail) => HlsDownloadError::Decode {
            segment_index,
            segment_number,
            segment_name: name,
            detail,
        },
        FetchError::TlsSetup(detail) => HlsDownloadError::TlsSetup(detail),
        FetchError::Io(err) => HlsDownloadError::Io(err.to_string()),
        FetchError::Cancelled => HlsDownloadError::Network {
            segment_index,
            segment_number,
            segment_name: name,
            detail: "cancelled".to_owned(),
        },
    }
}
