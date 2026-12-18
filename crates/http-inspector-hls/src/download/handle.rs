//! Starting a background download job and the handle that observes or
//! cancels it; the job runs segment fetches and then the merge.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;

use tokio::sync::watch;

use super::super::manual::{ManualCredentials, ManualCredentialsError, ManualStartError};
use super::super::plan::HlsBlockedReason;
use super::merge::merge_segments_in_order;
use super::progress::SharedProgress;
use super::segments::{JobInputs, download_missing_segments};
use super::types::{
    HlsDownloadConfig, HlsDownloadError, HlsDownloadOutcome, HlsDownloadPhase, HlsDownloadProgress,
};
use crate::media::DownloadTotals;

/// Handle to a running background HLS download job.
pub struct HlsDownloadHandle {
    shared: Arc<SharedProgress>,
    cancel_tx: watch::Sender<bool>,
    done: Receiver<HlsDownloadOutcome>,
}

impl HlsDownloadHandle {
    /// Returns a non-blocking snapshot of download progress and per-segment states.
    #[must_use]
    pub fn progress(&self) -> HlsDownloadProgress {
        self.shared.snapshot()
    }

    /// Reads the counters without cloning the per-segment statuses.
    #[must_use]
    pub fn totals(&self) -> DownloadTotals {
        self.shared.totals()
    }

    /// Pauses or resumes between segments. In-flight requests and an already
    /// running ffmpeg process can finish.
    pub fn set_paused(&self, paused: bool) {
        self.shared.pause.set_paused(paused);
    }

    /// Requests cancellation of any in-flight segment fetches and merge work.
    pub fn cancel(&self) {
        self.shared.cancelled.store(true, Ordering::Release);
        self.set_paused(false);
        let _ = self.cancel_tx.send(true);
    }

    /// Returns the final outcome if the job has finished, or `None` while running.
    #[must_use]
    pub fn try_finish(&self) -> Option<HlsDownloadOutcome> {
        match self.done.try_recv() {
            Ok(outcome) => Some(outcome),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(HlsDownloadOutcome::Failed(
                HlsDownloadError::Io("HLS download worker stopped unexpectedly".to_owned()),
            )),
        }
    }

    /// Blocks until the download finishes, after its last notification, and
    /// returns its final outcome.
    #[must_use]
    pub fn wait(self) -> HlsDownloadOutcome {
        // The worker sends one result, then closes the channel after notifying.
        // Iterating to disconnect also waits for that final callback to return.
        self.done.iter().last().unwrap_or_else(|| {
            HlsDownloadOutcome::Failed(HlsDownloadError::Io(
                "HLS download worker stopped unexpectedly".to_owned(),
            ))
        })
    }
}

impl Drop for HlsDownloadHandle {
    fn drop(&mut self) {
        // Dropping the UI handle cancels any still-running background fetch.
        self.cancel();
    }
}

/// Starts downloading missing segments and merging all segments in playlist order into one media file.
pub fn start_hls_download(
    config: HlsDownloadConfig,
    notify: impl Fn() + Send + Sync + 'static,
) -> Result<HlsDownloadHandle, HlsDownloadError> {
    start_job(config, None, notify)
}

/// Starts a download that may send manual `credentials`.
///
/// They go only to the HTTPS origin of `config.plan`'s playlist. Credentials approved for a different origin are
/// rejected before anything starts. The worker owns them until it ends.
pub fn start_hls_download_with_manual(
    config: HlsDownloadConfig,
    credentials: Option<ManualCredentials>,
    notify: impl Fn() + Send + Sync + 'static,
) -> Result<HlsDownloadHandle, ManualStartError> {
    if credentials
        .as_ref()
        .is_some_and(|manual| !manual.approves_plan(&config.plan))
    {
        return Err(ManualStartError::Credentials(
            ManualCredentialsError::OriginMismatch,
        ));
    }
    start_job(config, credentials, notify).map_err(ManualStartError::Download)
}

fn start_job(
    config: HlsDownloadConfig,
    credentials: Option<ManualCredentials>,
    notify: impl Fn() + Send + Sync + 'static,
) -> Result<HlsDownloadHandle, HlsDownloadError> {
    if let Some(reason) = config.plan.blocked.clone() {
        return Err(HlsDownloadError::NotReady(reason));
    }
    if config.plan.segments.is_empty() {
        return Err(HlsDownloadError::NotReady(HlsBlockedReason::NoSegments));
    }

    let shared = Arc::new(SharedProgress::from_plan(&config.plan));
    let (cancel_tx, cancel_rx) = watch::channel(false);
    let (done_tx, done_rx) = mpsc::channel();
    let worker_shared = Arc::clone(&shared);
    let worker_cancel_tx = cancel_tx.clone();
    let notify: Arc<dyn Fn() + Send + Sync> = Arc::new(notify);

    thread::Builder::new()
        .name("hls-download".to_owned())
        .spawn(move || {
            let outcome = run_download_job(
                &config,
                credentials.as_ref(),
                &worker_shared,
                &worker_cancel_tx,
                cancel_rx,
                &notify,
            );
            worker_shared.set_phase(HlsDownloadPhase::Finished);
            // A UI awakened by the callback must be able to poll the result.
            let _ = done_tx.send(outcome);
            notify();
            drop(done_tx);
        })
        .map_err(|error| {
            HlsDownloadError::Io(format!("failed to start download thread: {error}"))
        })?;

    Ok(HlsDownloadHandle {
        shared,
        cancel_tx,
        done: done_rx,
    })
}

fn run_download_job(
    config: &HlsDownloadConfig,
    manual: Option<&ManualCredentials>,
    shared: &Arc<SharedProgress>,
    cancel_tx: &watch::Sender<bool>,
    cancel_rx: watch::Receiver<bool>,
    notify: &Arc<dyn Fn() + Send + Sync>,
) -> HlsDownloadOutcome {
    if !config.output_directory.is_dir()
        && let Err(error) = std::fs::create_dir_all(&config.output_directory)
    {
        return HlsDownloadOutcome::Failed(HlsDownloadError::Io(format!(
            "could not create output directory: {error}"
        )));
    }
    if let Err(error) = config.policy().check_space(&config.output_directory, 0) {
        return HlsDownloadOutcome::Failed(HlsDownloadError::Io(error.to_string()));
    }
    let work_dir = match tempfile::tempdir_in(&config.output_directory) {
        Ok(dir) => dir,
        Err(error) => {
            return HlsDownloadOutcome::Failed(HlsDownloadError::Io(format!(
                "could not create temporary workspace: {error}"
            )));
        }
    };

    if let Some(early_outcome) = download_missing_segments(
        &JobInputs { config, manual },
        &work_dir,
        shared,
        cancel_tx,
        cancel_rx,
        notify,
    ) {
        return early_outcome;
    }

    if !shared.pause.before_assembly(&shared.cancelled) {
        shared.mark_remaining_cancelled();
        return HlsDownloadOutcome::Cancelled;
    }

    shared.set_phase(HlsDownloadPhase::Merging);
    notify();

    merge_segments_in_order(config, &work_dir, shared, notify.as_ref())
}
