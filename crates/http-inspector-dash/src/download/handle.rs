//! Starting a background DASH job and the handle that observes or cancels it.

use std::sync::Arc;

use http_inspector_hls::{ManualCredentials, ManualCredentialsError};
use http_inspector_store::body_store;

use super::assemble::{assemble_track, check_track};
use super::mux::mux;
use super::progress::SharedProgress;
use super::segments::download_missing;
use super::types::{
    DashDownloadConfig, DashDownloadError, DashDownloadOutcome, DashDownloadPhase,
    DashDownloadProgress, DashDownloadSummary, DashStartError,
};
use http_inspector_hls::media::{DownloadNotify, DownloadTotals, DownloadWorker};

/// Handle to a running DASH download. Dropping it cancels the job.
pub struct DashDownloadHandle {
    shared: Arc<SharedProgress>,
    worker: DownloadWorker<DashDownloadOutcome>,
}

impl std::fmt::Debug for DashDownloadHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DashDownloadHandle").finish_non_exhaustive()
    }
}

impl DashDownloadHandle {
    /// Returns a non-blocking progress snapshot.
    #[must_use]
    pub fn progress(&self) -> DashDownloadProgress {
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
        self.worker.set_paused(paused);
    }

    /// Stops fetches, assembly, and `ffmpeg`; temporary files are removed.
    pub fn cancel(&self) {
        self.worker.cancel();
    }

    /// Returns the outcome once the job has finished.
    #[must_use]
    pub fn try_finish(&self) -> Option<DashDownloadOutcome> {
        self.worker.try_finish()
    }

    /// Blocks until the job finishes, after its last notification.
    #[must_use]
    pub fn wait(self) -> DashDownloadOutcome {
        self.worker.wait()
    }
}

fn worker_stopped() -> DashDownloadOutcome {
    DashDownloadOutcome::Failed(DashDownloadError::Io(
        "DASH download worker stopped unexpectedly".to_owned(),
    ))
}

/// Starts downloading the plan's missing resources and muxing the selected
/// tracks into one MP4. No credentials are sent.
///
/// # Errors
///
/// Fails before spawning when a track is empty or fMP4 without an
/// initialization segment, or when the worker thread cannot start.
pub fn start_dash_download(
    config: DashDownloadConfig,
    notify: impl Fn() + Send + Sync + 'static,
) -> Result<DashDownloadHandle, DashDownloadError> {
    start_job(config, None, notify)
}

/// Starts a download that may send manual `credentials`.
///
/// Credentials must have been approved for the HTTPS origin of
/// `config.plan.manifest_url`; otherwise nothing starts. They are attached only
/// to resources on that origin and only while a redirect chain stays there.
/// The worker owns them and drops them when the job ends for any reason.
///
/// # Errors
///
/// Returns [`DashStartError::Credentials`] for credentials approved for
/// another origin, or [`DashStartError::Download`] as [`start_dash_download`].
pub fn start_dash_download_with_manual(
    config: DashDownloadConfig,
    credentials: Option<ManualCredentials>,
    notify: impl Fn() + Send + Sync + 'static,
) -> Result<DashDownloadHandle, DashStartError> {
    if let Some(manual) = &credentials {
        if config.plan.manual_credentials_origin().is_none() {
            return Err(DashStartError::Credentials(
                ManualCredentialsError::NotEligible,
            ));
        }
        if !manual.approves(&config.plan.manifest_url) {
            return Err(DashStartError::Credentials(
                ManualCredentialsError::OriginMismatch,
            ));
        }
    }
    start_job(config, credentials, notify).map_err(DashStartError::Download)
}

fn start_job(
    config: DashDownloadConfig,
    credentials: Option<ManualCredentials>,
    notify: impl Fn() + Send + Sync + 'static,
) -> Result<DashDownloadHandle, DashDownloadError> {
    for track in config.plan.tracks() {
        check_track(track)?;
    }
    let shared = Arc::new(SharedProgress::from_plan(&config.plan));
    let progress = Arc::clone(&shared);
    let worker = DownloadWorker::spawn(
        "dash-download",
        &shared.control,
        notify,
        worker_stopped,
        move |notify| {
            let outcome = run_job(&config, credentials, &progress, notify);
            progress.set_phase(DashDownloadPhase::Finished);
            outcome
        },
    )
    .map_err(|error| DashDownloadError::Io(format!("failed to start download thread: {error}")))?;
    Ok(DashDownloadHandle { shared, worker })
}

pub(super) fn run_job(
    config: &DashDownloadConfig,
    credentials: Option<ManualCredentials>,
    shared: &Arc<SharedProgress>,
    notify: &DownloadNotify,
) -> DashDownloadOutcome {
    let io_failed = |what: &str, error: std::io::Error| {
        DashDownloadOutcome::Failed(DashDownloadError::Io(format!("{what}: {error}")))
    };
    if let Err(error) = std::fs::create_dir_all(&config.output_directory) {
        return io_failed("could not create output directory", error);
    }
    if let Err(error) = config.policy().check_space(&config.output_directory, 0) {
        return io_failed("insufficient disk space", error);
    }
    // Private (0700) job directory beside the output, removed on every exit path.
    let work_dir = match tempfile::Builder::new()
        .prefix(".dash-download-")
        .tempdir_in(&config.output_directory)
    {
        Ok(dir) => dir,
        Err(error) => return io_failed("could not create temporary workspace", error),
    };

    let fetched = download_missing(
        config,
        credentials.as_ref(),
        work_dir.path(),
        shared,
        notify,
    );
    // No request is made after this point.
    drop(credentials);
    if let Some(outcome) = fetched {
        return outcome;
    }
    if !shared.control.before_assembly() {
        shared.mark_remaining_cancelled();
        return DashDownloadOutcome::Cancelled;
    }

    shared.set_phase(DashDownloadPhase::Assembling);
    notify();
    let assembled = match assemble_all_tracks(config, work_dir.path(), shared) {
        Ok(Some(tracks)) => tracks,
        Ok(None) => return DashDownloadOutcome::Cancelled,
        Err(error) => return DashDownloadOutcome::Failed(error),
    };
    if !shared.control.before_assembly() {
        return DashDownloadOutcome::Cancelled;
    }
    let [primary, audio @ ..] = assembled.as_slice() else {
        return DashDownloadOutcome::Failed(DashDownloadError::EmptyTrack(
            config.plan.primary.kind,
        ));
    };

    shared.set_phase(DashDownloadPhase::Muxing);
    notify();
    if shared.control.is_cancelled() {
        return DashDownloadOutcome::Cancelled;
    }
    let (output, total_bytes) = match mux(
        (primary, config.plan.primary.kind),
        audio.first(),
        work_dir.path(),
        shared.control.cancellation_flag(),
    ) {
        Ok(Some(output)) => output,
        Ok(None) => return DashDownloadOutcome::Cancelled,
        Err(error) => return DashDownloadOutcome::Failed(error),
    };
    if shared.control.is_cancelled() {
        return DashDownloadOutcome::Cancelled;
    }
    publish_output(config, output, total_bytes)
}

fn assemble_all_tracks(
    config: &DashDownloadConfig,
    work_dir: &std::path::Path,
    shared: &SharedProgress,
) -> Result<Option<Vec<super::assemble::AssembledTrack>>, DashDownloadError> {
    let mut total = 0_u64;
    let mut assembled = Vec::new();
    for (index, track) in config.plan.tracks().enumerate() {
        let Some(done) = assemble_track(index, track, work_dir, config, shared, &mut total)? else {
            return Ok(None);
        };
        assembled.push(done);
    }
    config
        .policy()
        .check_space(work_dir, total)
        .map_err(|error| DashDownloadError::Io(error.to_string()))?;
    Ok(Some(assembled))
}

fn publish_output(
    config: &DashDownloadConfig,
    output: tempfile::NamedTempFile,
    total_bytes: u64,
) -> DashDownloadOutcome {
    let file_name = body_store::sanitize_file_name(&config.plan.suggested_file_name)
        .unwrap_or_else(|| "dash-stream.mp4".to_owned());
    let path = match body_store::persist_unique_file(output, &config.output_directory, &file_name) {
        Ok(path) => path,
        Err(error) => {
            return DashDownloadOutcome::Failed(DashDownloadError::Io(format!(
                "could not publish output file: {error}"
            )));
        }
    };
    let total_segments: usize = config.plan.tracks().map(|track| track.segments.len()).sum();
    let reused_segments = config
        .plan
        .tracks()
        .flat_map(|track| &track.segments)
        .filter(|seg| seg.is_cached())
        .count();
    DashDownloadOutcome::Completed(DashDownloadSummary {
        path,
        total_bytes,
        total_segments,
        reused_segments,
        downloaded_segments: total_segments.saturating_sub(reused_segments),
    })
}
