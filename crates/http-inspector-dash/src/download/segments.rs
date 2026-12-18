//! Concurrent fetching of resources missing from the capture into the job's
//! private directory.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;

use http_inspector_hls::media::{DownloadNotify, FetchFailure};
use http_inspector_hls::transport::{MediaFetcher, TransportError, fetch_to_file};
use http_inspector_hls::{HlsUrl, ManualCredentials, SegmentStatus};
use tokio::sync::watch;

use super::assemble::MAX_TOTAL_BYTES;
use super::progress::SharedProgress;
use super::types::{DashDownloadConfig, DashDownloadError, DashDownloadOutcome, DashResource};
use crate::plan::DashSegmentSource;

type TaskFailure = FetchFailure<DashDownloadError>;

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

/// Fetches every missing resource. An outcome ends the job early.
pub(super) fn download_missing(
    config: &DashDownloadConfig,
    manual: Option<&ManualCredentials>,
    work_dir: &Path,
    shared: &Arc<SharedProgress>,
    notify: &DownloadNotify,
) -> Option<DashDownloadOutcome> {
    let jobs: Vec<FetchJob> = config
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
                    temp_path: fetched_path(work_dir, track, index),
                })
        })
        .collect();
    if jobs.is_empty() {
        return None;
    }
    let fetcher = MediaFetcher::new(config.additional_upstream_root.clone(), config.proxy_addr)
        .with_policy(config.policy().clone());
    let result = shared.control.fetch_all(
        jobs,
        config.max_concurrency,
        |job, cancel| {
            // Only the approved origin may receive credentials. The transport
            // also strips them permanently on any cross-origin redirect.
            let credentials = manual.filter(|m| m.approves(&job.url)).cloned();
            fetch_segment(
                job,
                fetcher.clone(),
                credentials,
                cancel,
                Arc::clone(shared),
                Arc::clone(notify),
            )
        },
        || {
            if shared.downloaded_bytes.load(Ordering::Relaxed) > MAX_TOTAL_BYTES {
                Err(DashDownloadError::TooLarge)
            } else {
                Ok(())
            }
        },
    );
    if !matches!(result, Err(TaskFailure::Runtime(_))) {
        notify();
    }
    let failure = result.err()?;
    if !matches!(failure, TaskFailure::Runtime(_)) {
        shared.mark_remaining_cancelled();
    }
    let error = match failure {
        TaskFailure::Cancelled => return Some(DashDownloadOutcome::Cancelled),
        TaskFailure::Failed(error) => error,
        TaskFailure::Panicked(_) => DashDownloadError::Io("segment task panicked".to_owned()),
        TaskFailure::Runtime(error) => {
            DashDownloadError::Io(format!("failed to create async runtime: {error}"))
        }
    };
    Some(DashDownloadOutcome::Failed(error))
}

async fn fetch_segment(
    job: FetchJob,
    fetcher: MediaFetcher,
    manual: Option<ManualCredentials>,
    mut cancel: watch::Receiver<bool>,
    shared: Arc<SharedProgress>,
    notify: DownloadNotify,
) -> Result<(), TaskFailure> {
    shared.set_status(job.track, job.index, SegmentStatus::Downloading);
    notify();
    let result = fetch_to_file(
        &fetcher,
        &job.url,
        manual.as_ref(),
        &job.temp_path,
        &mut cancel,
        |delta| {
            shared.downloaded_bytes.fetch_add(delta, Ordering::Relaxed);
            notify();
        },
    )
    .await;
    drop(manual);
    record_result(&shared, &job, result).inspect(|()| notify())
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
    Err(TaskFailure::Failed(error))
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
