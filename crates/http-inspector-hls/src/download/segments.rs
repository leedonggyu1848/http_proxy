//! Concurrent fetching of segments missing from the capture into temporary
//! files, with bounded concurrency, cancellation, and failure mapping.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;

use tokio::sync::watch;

use super::super::fetch::{FetchError, FetchRequest, SegmentFetcher, fetch_segment_to_file};
use super::super::headers::SafeRequestHeaders;
use super::super::manual::ManualCredentials;
use super::super::plan::SegmentSource;
use super::super::url::HlsUrl;
use super::merge::{segment_display_name, segment_temp_path};
use super::progress::SharedProgress;
use super::types::{HlsDownloadConfig, HlsDownloadError, HlsDownloadOutcome, SegmentStatus};
use crate::media::{DownloadNotify, FetchFailure};

type TaskFailure = FetchFailure<HlsDownloadError>;

struct FetchJob {
    index: usize,
    name: String,
    url: HlsUrl,
    headers: SafeRequestHeaders,
    manual: Option<ManualCredentials>,
    automatic: bool,
    temp_path: PathBuf,
}

pub(super) fn download_missing_segments(
    config: &HlsDownloadConfig,
    manual: Option<&ManualCredentials>,
    work_dir: &Path,
    shared: &Arc<SharedProgress>,
    notify: &DownloadNotify,
) -> Option<HlsDownloadOutcome> {
    let automatic = config.policy().is_automatic();
    let manual = manual.filter(|manual| manual.approves_plan(&config.plan));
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
                automatic,
                headers: if automatic {
                    headers.for_cross_origin_redirect()
                } else {
                    headers.clone()
                },
                manual: manual
                    .filter(|manual| manual.approves(&seg.segment.url))
                    .cloned(),
                temp_path: segment_temp_path(work_dir, seg.segment.index),
            }),
        })
        .collect();

    if jobs.is_empty() {
        return None;
    }

    let mut fetcher =
        SegmentFetcher::new(config.additional_upstream_root.clone(), config.proxy_addr);
    fetcher.policy = config.policy().clone();
    let result = shared.control.fetch_all(
        jobs,
        config.max_concurrency,
        |job, cancel| {
            fetch_segment(
                job,
                fetcher.clone(),
                cancel,
                Arc::clone(shared),
                Arc::clone(notify),
            )
        },
        || Ok(()),
    );
    let failure = result.err()?;
    if !matches!(failure, TaskFailure::Runtime(_)) {
        shared.mark_remaining_cancelled();
    }
    let error = match failure {
        TaskFailure::Cancelled => return Some(HlsDownloadOutcome::Cancelled),
        TaskFailure::Failed(error) => error,
        TaskFailure::Panicked(error) => {
            HlsDownloadError::Io(format!("segment task panicked: {error}"))
        }
        TaskFailure::Runtime(error) => {
            HlsDownloadError::Io(format!("failed to create async runtime: {error}"))
        }
    };
    Some(HlsDownloadOutcome::Failed(error))
}

async fn fetch_segment(
    job: FetchJob,
    fetcher: SegmentFetcher,
    mut cancel: watch::Receiver<bool>,
    shared: Arc<SharedProgress>,
    notify: DownloadNotify,
) -> Result<(), TaskFailure> {
    shared.set_segment_status(job.index, SegmentStatus::Downloading);
    notify();
    let result = fetch_segment_to_file(
        &fetcher,
        FetchRequest {
            url: &job.url,
            headers: &job.headers,
            manual: job.manual.as_ref(),
        },
        &job.temp_path,
        &mut cancel,
        |delta| {
            shared.downloaded_bytes.fetch_add(delta, Ordering::Relaxed);
            notify();
        },
    )
    .await;
    record_segment_fetch_result(&shared, &notify, &job, result)
}

fn record_segment_fetch_result(
    shared: &SharedProgress,
    notify: &DownloadNotify,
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
            Err(TaskFailure::Failed(mapped))
        }
    }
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
