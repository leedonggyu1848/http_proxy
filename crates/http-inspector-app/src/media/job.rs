//! A job retains its engine handle while the dialog is closed. Only an active
//! engine can own credentials. A retry always starts with a fresh decision.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use http_inspector_dash::{
    DashDownloadConfig, DashDownloadError, DashDownloadHandle, DashDownloadOutcome,
    DashDownloadProgress, DashStartError, start_dash_download, start_dash_download_with_manual,
};
use http_inspector_hls::{
    HlsDownloadConfig, HlsDownloadError, HlsDownloadHandle, HlsDownloadOutcome,
    HlsDownloadProgress, ManualCredentials, ManualCredentialsError, ManualStartError, Origin,
    start_hls_download, start_hls_download_with_manual,
};

use super::files::{FileHandle, FileOutcome, FilePlan};
use super::observe::{Plan, Ready, Recording};
use crate::Wake;
use crate::exchange::RecordId;
use crate::hls::ManualAuth;
use crate::storage::Storage;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct JobId(pub(super) u64);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Status {
    Recording,
    Queued,
    Running,
    Paused,
    Cancelling,
    Auth,
    Failed,
    Cancelled,
    Completed,
    Partial,
    Incomplete,
}

impl Status {
    #[must_use]
    pub const fn active(self) -> bool {
        matches!(
            self,
            Self::Recording | Self::Queued | Self::Running | Self::Paused | Self::Cancelling
        )
    }
}

#[derive(Clone)]
pub(super) struct Target {
    pub directory: PathBuf,
    pub storage: Storage,
    pub proxy_addr: Option<SocketAddr>,
    pub wake: Wake,
}

enum Source {
    Stream(Plan),
    File(Box<FilePlan>),
}

struct Request {
    source: Source,
    target: Target,
    // None for a manual download. Some([]) forbids all network access.
    origins: Option<Vec<Origin>>,
}

enum Handle {
    File(FileHandle),
    Hls(HlsDownloadHandle),
    Dash(DashDownloadHandle),
}

enum Progress {
    Hls(HlsDownloadProgress),
    Dash(DashDownloadProgress),
}

enum Completion {
    File(FileOutcome),
    Hls(HlsDownloadOutcome),
    Dash(DashDownloadOutcome),
}

/// Errors shown for an individual response, without untrusted URLs or headers.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FileError {
    Missing,
    Decode,
    Space,
    Write,
}

// Both states belong to the same row as the full download. Only the
// detector can produce the cache-only plan, including on proxy shutdown.
pub(super) enum Playback {
    Collecting(Recording),
    Captured(Ready, Target),
}

/// A read-only view for the panel and the originating dialog.
pub struct Job {
    pub id: JobId,
    pub status: Status,
    pub name: String,
    pub hls: bool,
    pub file_format: Option<String>,
    pub file_error: Option<FileError>,
    pub automatic: bool,
    pub live: bool,
    pub quality: Option<u32>,
    pub duration_secs: Option<u64>,
    pub completed: usize,
    pub total: usize,
    pub reused: usize,
    pub bytes: u64,
    pub path: Option<PathBuf>,
    pub directory: PathBuf,
    pub origin: Option<String>,
    pub(super) recording: Option<RecordId>,
    pub(super) playback: Option<Playback>,
    pub(super) finished_order: Option<u64>,
    success: Status,
    request: Option<Request>,
    handle: Option<Handle>,
    progress: Option<Progress>,
    outcome: Option<Completion>,
}

impl Job {
    pub(super) const fn new(id: JobId, directory: PathBuf) -> Self {
        Self {
            id,
            status: Status::Queued,
            name: String::new(),
            hls: false,
            file_format: None,
            file_error: None,
            automatic: false,
            live: false,
            quality: None,
            duration_secs: None,
            completed: 0,
            total: 0,
            reused: 0,
            bytes: 0,
            path: None,
            directory,
            origin: None,
            recording: None,
            playback: None,
            finished_order: None,
            success: Status::Completed,
            request: None,
            handle: None,
            progress: None,
            outcome: None,
        }
    }

    pub(super) fn can_flush(&self) -> bool {
        if self.file_format.is_some() {
            return true;
        }
        let Some(Request {
            source: Source::Stream(plan),
            ..
        }) = &self.request
        else {
            return false;
        };
        self.recording.is_some() && super::cached(plan)
    }

    pub(super) fn fall_back(&mut self) -> bool {
        if !matches!(self.status, Status::Failed | Status::Auth) {
            return false;
        }
        let Some(playback) = self.playback.take() else {
            return false;
        };
        self.forget_request();
        self.retry();
        self.total = 0;
        self.duration_secs = None;
        match playback {
            Playback::Collecting(info) => self.record(info),
            Playback::Captured(ready, target) => self.ready(ready, target),
        }
        true
    }

    pub(super) fn record(&mut self, recording: Recording) {
        self.status = Status::Recording;
        self.automatic = true;
        self.recording = Some(recording.id);
        self.live = recording.live;
        self.quality = recording.quality;
        self.hls = recording.hls;
        self.name = recording.name;
        self.completed = recording.segments;
        self.reused = recording.segments;
        self.bytes = recording.bytes;
    }

    pub(super) fn ready(&mut self, job: Ready, target: Target) {
        self.automatic = true;
        self.success = if job.partial {
            Status::Partial
        } else {
            Status::Completed
        };
        self.quality = job.quality;
        self.queue(job.plan, target, Some(job.origins));
    }

    pub(super) fn queue(&mut self, plan: Plan, target: Target, origins: Option<Vec<Origin>>) {
        self.status = Status::Queued;
        self.hls = matches!(plan, Plan::Hls(_));
        match &plan {
            Plan::Hls(media) => {
                self.name.clone_from(&media.suggested_file_name);
                self.total = media.segments.len();
                self.duration_secs =
                    Duration::try_from_secs_f64(media.playlist.total_duration_secs())
                        .ok()
                        .map(|duration| duration.as_secs());
                self.origin = media.manual_credentials_origin();
            }
            Plan::Dash(dash) => {
                self.name.clone_from(&dash.suggested_file_name);
                self.total = dash.tracks().map(|track| track.segments.len()).sum();
                let ms = dash
                    .primary
                    .segments
                    .iter()
                    .filter_map(|segment| segment.duration_ms)
                    .fold(0_u64, u64::saturating_add);
                self.duration_secs = (ms > 0).then_some(ms / 1000);
                self.origin = dash.manual_credentials_origin();
            }
        }
        self.request = Some(Request {
            source: Source::Stream(plan),
            target,
            origins,
        });
    }

    pub(super) fn queue_file(&mut self, file: Box<FilePlan>, target: Target) {
        self.status = Status::Queued;
        self.name.clone_from(&file.name);
        self.file_format = Some(file.format.clone());
        self.request = Some(Request {
            source: Source::File(file),
            target,
            origins: None,
        });
    }

    #[must_use]
    pub const fn can_retry(&self) -> bool {
        self.request.is_some()
            && matches!(
                self.status,
                Status::Failed | Status::Auth | Status::Cancelled
            )
    }

    pub(super) fn forget_request(&mut self) {
        self.request = None;
        self.origin = None;
        if self.status == Status::Auth {
            self.status = if self.outcome.is_some() {
                Status::Failed
            } else {
                Status::Cancelled
            };
        }
    }

    /// Stamp the transition itself. Several jobs can finish or be cancelled
    /// between two UI polls, in a different order from their creation.
    pub(super) fn finish_as(&mut self, status: Status) {
        static NEXT_RESULT: AtomicU64 = AtomicU64::new(1);
        debug_assert!(!status.active());
        self.status = status;
        self.finished_order = Some(NEXT_RESULT.fetch_add(1, Ordering::Relaxed));
    }

    pub(super) fn retry(&mut self) {
        self.finished_order = None;
        self.status = Status::Queued;
        self.progress = None;
        self.outcome = None;
        self.file_error = None;
        self.completed = 0;
        self.reused = 0;
        self.bytes = 0;
    }

    pub(super) const fn running(&self) -> bool {
        self.handle.is_some()
    }

    pub(super) fn pause(&mut self, paused: bool) {
        if !matches!(
            self.status,
            Status::Queued | Status::Running | Status::Paused
        ) {
            return;
        }
        self.status = if paused {
            Status::Paused
        } else if self.running() {
            Status::Running
        } else {
            Status::Queued
        };
        match &self.handle {
            Some(Handle::File(handle)) => handle.set_paused(paused),
            Some(Handle::Hls(handle)) => handle.set_paused(paused),
            Some(Handle::Dash(handle)) => handle.set_paused(paused),
            None => (),
        }
    }

    pub(super) fn cancel(&mut self) {
        match &self.handle {
            Some(Handle::File(handle)) => handle.cancel(),
            Some(Handle::Hls(handle)) => handle.cancel(),
            Some(Handle::Dash(handle)) => handle.cancel(),
            None => {
                if self.status.active() || self.status == Status::Auth {
                    self.finish_as(Status::Cancelled);
                    self.outcome = Some(if self.file_format.is_some() {
                        Completion::File(FileOutcome::Cancelled)
                    } else if self.hls {
                        Completion::Hls(HlsDownloadOutcome::Cancelled)
                    } else {
                        Completion::Dash(DashDownloadOutcome::Cancelled)
                    });
                }
                return;
            }
        }
        self.status = Status::Cancelling;
    }

    pub(super) fn credentials(
        &self,
        auth: &ManualAuth,
    ) -> Result<Option<ManualCredentials>, ManualCredentialsError> {
        let url = match &self
            .request
            .as_ref()
            .ok_or(ManualCredentialsError::NotEligible)?
            .source
        {
            Source::Stream(Plan::Hls(media)) => &media.playlist.url,
            Source::Stream(Plan::Dash(dash)) => &dash.manifest_url,
            Source::File(_) => return Err(ManualCredentialsError::NotEligible),
        };
        ManualCredentials::for_url_origin(
            self.origin.as_ref().map(|_| url),
            &auth.displayed_origin,
            &auth.cookie,
            &auth.authorization,
        )
    }

    pub(super) fn start(
        &mut self,
        auth: Option<ManualCredentials>,
    ) -> Result<(), ManualCredentialsError> {
        let Some(request) = self.request.as_ref() else {
            self.finish_as(Status::Incomplete);
            return Ok(());
        };
        let target = &request.target;
        let directory = target.directory.clone();
        let store = target.storage.store().cloned();
        let wake = target.wake.clone();
        let started = match &request.source {
            Source::File(plan) => {
                FileHandle::start((**plan).clone(), directory, target.storage.clone(), wake)
                    .map(Handle::File)
                    .map_err(|error| Completion::File(FileOutcome::Failed(error)))
            }
            Source::Stream(Plan::Hls(plan)) => {
                let mut config = HlsDownloadConfig::new((**plan).clone(), directory, store)
                    .with_proxy_addr(target.proxy_addr);
                if let Some(origins) = &request.origins {
                    config = config.with_automatic_origins(origins.clone());
                }
                let started = if auth.is_some() {
                    start_hls_download_with_manual(config, auth, move || wake())
                } else {
                    start_hls_download(config, move || wake()).map_err(ManualStartError::Download)
                };
                match started {
                    Ok(handle) => Ok(Handle::Hls(handle)),
                    Err(ManualStartError::Credentials(error)) => return Err(error),
                    Err(ManualStartError::Download(error)) => {
                        Err(Completion::Hls(HlsDownloadOutcome::Failed(error)))
                    }
                }
            }
            Source::Stream(Plan::Dash(plan)) => {
                let mut config = DashDownloadConfig::new((**plan).clone(), directory, store)
                    .with_proxy_addr(target.proxy_addr);
                if let Some(origins) = &request.origins {
                    config = config.with_automatic_origins(origins.clone());
                }
                let started = if auth.is_some() {
                    start_dash_download_with_manual(config, auth, move || wake())
                } else {
                    start_dash_download(config, move || wake()).map_err(DashStartError::Download)
                };
                match started {
                    Ok(handle) => Ok(Handle::Dash(handle)),
                    Err(DashStartError::Credentials(error)) => return Err(error),
                    Err(DashStartError::Download(error)) => {
                        Err(Completion::Dash(DashDownloadOutcome::Failed(error)))
                    }
                }
            }
        };
        match started {
            Ok(handle) => {
                self.retry();
                self.status = Status::Running;
                self.handle = Some(handle);
                self.snapshot();
            }
            Err(completion) => self.finish(completion),
        }
        Ok(())
    }

    fn snapshot(&mut self) {
        if self.automatic {
            // Only the manual inspection dialogs render individual segments.
            let totals = match &self.handle {
                Some(Handle::File(handle)) => {
                    self.bytes = handle.bytes();
                    return;
                }
                Some(Handle::Hls(handle)) => handle.totals(),
                Some(Handle::Dash(handle)) => handle.totals(),
                None => return,
            };
            self.completed = totals.completed;
            self.reused = totals.reused;
            self.bytes = totals.downloaded_bytes;
            return;
        }
        match &self.handle {
            Some(Handle::Hls(handle)) => {
                let progress = handle.progress();
                self.completed = progress.completed_segments;
                self.reused = progress.reused_segments;
                self.bytes = progress.downloaded_bytes;
                self.progress = Some(Progress::Hls(progress));
            }
            Some(Handle::Dash(handle)) => {
                let progress = handle.progress();
                self.completed = progress.tracks.iter().map(|track| track.completed).sum();
                self.reused = progress.tracks.iter().map(|track| track.reused).sum();
                self.bytes = progress.downloaded_bytes;
                self.progress = Some(Progress::Dash(progress));
            }
            None | Some(Handle::File(_)) => (),
        }
    }

    pub(super) const fn duplicate(&self) -> bool {
        matches!(self.outcome, Some(Completion::File(FileOutcome::Duplicate)))
    }

    pub(super) fn poll(&mut self) -> bool {
        let outcome = match &self.handle {
            Some(Handle::File(handle)) => handle.try_finish().map(Completion::File),
            Some(Handle::Hls(handle)) => handle.try_finish().map(Completion::Hls),
            Some(Handle::Dash(handle)) => handle.try_finish().map(Completion::Dash),
            None => return false,
        };
        self.snapshot();
        if let Some(completion) = outcome {
            self.handle = None;
            self.finish(completion);
            return true;
        }
        false
    }

    pub(super) fn wait(&mut self) {
        let outcome = match self.handle.take() {
            Some(Handle::File(handle)) => Completion::File(handle.wait()),
            Some(Handle::Hls(handle)) => Completion::Hls(handle.wait()),
            Some(Handle::Dash(handle)) => Completion::Dash(handle.wait()),
            None => return,
        };
        self.finish(outcome);
    }

    fn finish(&mut self, mut outcome: Completion) {
        if let Completion::Hls(HlsDownloadOutcome::Failed(HlsDownloadError::HttpStatus {
            segment_url,
            ..
        })) = &mut outcome
        {
            // The dialog only needs the segment number and HTTP status.
            *segment_url = String::new();
        }
        let status = match &outcome {
            Completion::File(FileOutcome::Completed(path, bytes)) => {
                self.published(path, *bytes, 0)
            }
            Completion::File(FileOutcome::Duplicate) => Status::Completed,
            Completion::File(FileOutcome::Failed(error)) => {
                self.file_error = Some(*error);
                Status::Failed
            }
            Completion::Hls(HlsDownloadOutcome::Completed(result)) => {
                self.published(&result.path, result.total_bytes, result.reused_segments)
            }
            Completion::Dash(DashDownloadOutcome::Completed(result)) => {
                self.published(&result.path, result.total_bytes, result.reused_segments)
            }
            Completion::File(FileOutcome::Cancelled)
            | Completion::Hls(HlsDownloadOutcome::Cancelled)
            | Completion::Dash(DashDownloadOutcome::Cancelled) => Status::Cancelled,
            Completion::Hls(HlsDownloadOutcome::Failed(HlsDownloadError::HttpStatus {
                status: 401 | 403,
                ..
            }))
            | Completion::Dash(DashDownloadOutcome::Failed(DashDownloadError::HttpStatus {
                status: 401 | 403,
                ..
            })) if self.origin.is_some() => Status::Auth,
            _ => Status::Failed,
        };
        self.finish_as(status);
        self.outcome = Some(outcome);
    }

    fn published(&mut self, path: &std::path::Path, bytes: u64, reused: usize) -> Status {
        self.forget_request();
        self.path = Some(path.to_owned());
        if let Some(file_name) = path.file_name() {
            self.name = file_name.to_string_lossy().into_owned();
        }
        self.bytes = bytes;
        self.completed = self.total;
        self.reused = reused;
        self.success
    }

    #[must_use]
    pub const fn hls_progress(&self) -> Option<&HlsDownloadProgress> {
        if let Some(Progress::Hls(progress)) = &self.progress {
            Some(progress)
        } else {
            None
        }
    }

    #[must_use]
    pub const fn dash_progress(&self) -> Option<&DashDownloadProgress> {
        if let Some(Progress::Dash(progress)) = &self.progress {
            Some(progress)
        } else {
            None
        }
    }

    #[must_use]
    pub const fn hls_outcome(&self) -> Option<&HlsDownloadOutcome> {
        if let Some(Completion::Hls(outcome)) = &self.outcome {
            Some(outcome)
        } else {
            None
        }
    }

    #[must_use]
    pub const fn dash_outcome(&self) -> Option<&DashDownloadOutcome> {
        if let Some(Completion::Dash(outcome)) = &self.outcome {
            Some(outcome)
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_approved_origins_offer_authentication_and_history_drops_query_strings() {
        let mut job = Job::new(JobId(1), PathBuf::new());
        for (status, origin, expected) in [
            (401, None, Status::Failed),
            (403, Some("https://example.test"), Status::Auth),
            (404, Some("https://example.test"), Status::Failed),
        ] {
            job.origin = origin.map(str::to_owned);
            job.finish(Completion::Hls(HlsDownloadOutcome::Failed(
                HlsDownloadError::HttpStatus {
                    segment_index: 0,
                    segment_number: 1,
                    segment_name: "a.ts".into(),
                    segment_url: "https://example.test/a.ts?sig=secret".into(),
                    status,
                    reason: String::new(),
                },
            )));
            assert_eq!(job.status, expected);
            assert!(!format!("{:?}", job.hls_outcome()).contains("secret"));
        }
    }
}
