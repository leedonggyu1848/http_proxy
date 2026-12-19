//! A job retains its engine handle while the dialog is closed. Only an active
//! engine can own credentials. A retry always starts with a fresh decision.

mod view;

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use http_inspector_dash::{
    DashDownloadError, DashDownloadHandle, DashDownloadOutcome, DashDownloadProgress,
    DashStartError, start_dash_download_with_manual,
};
use http_inspector_hls::media::DownloadConfig;
use http_inspector_hls::{
    HlsDownloadError, HlsDownloadHandle, HlsDownloadOutcome, HlsDownloadProgress,
    ManualCredentials, ManualCredentialsError, ManualStartError, Origin,
    start_hls_download_with_manual,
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

impl Request {
    fn stream_config<P: Clone>(&self, plan: &P) -> DownloadConfig<P> {
        let target = &self.target;
        let config = DownloadConfig::new(
            plan.clone(),
            target.directory.clone(),
            target.storage.store().cloned(),
        )
        .with_proxy_addr(target.proxy_addr);
        match &self.origins {
            Some(origins) => config.with_automatic_origins(origins.clone()),
            None => config,
        }
    }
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

enum JobKind {
    Hls,
    Dash,
    File(String),
}

#[derive(Default)]
struct JobProgress {
    completed: usize,
    reused: usize,
    bytes: u64,
    detail: Option<Progress>,
}

// Only Active owns a worker and occupies a slot, even while paused.
// Playback can continue alongside the full download, so it stays on Job.
enum JobState {
    Recording(JobProgress),
    Pending {
        request: Box<Request>,
        paused: bool,
        progress: JobProgress,
    },
    Active(Box<ActiveJob>),
    Finished(Box<FinishedJob>),
}

enum Mode {
    Running,
    Paused,
    Cancelling,
}

struct ActiveJob {
    request: Box<Request>,
    handle: Handle,
    mode: Mode,
    progress: JobProgress,
}

struct FinishedJob {
    order: u64,
    progress: JobProgress,
    result: JobResult,
}

enum JobResult {
    Published {
        path: PathBuf,
        partial: bool,
        outcome: Completion,
    },
    Duplicate,
    Failed {
        retry: Option<Box<Request>>,
        outcome: Completion,
    },
    Cancelled {
        retry: Option<Box<Request>>,
        outcome: Option<Completion>,
    },
    Auth {
        request: Box<Request>,
        outcome: Option<Completion>,
    },
    Incomplete,
}

impl JobState {
    fn request(&self) -> Option<&Request> {
        match self {
            Self::Pending { request, .. } => Some(request),
            Self::Active(active) => Some(&active.request),
            Self::Finished(done) => match &done.result {
                JobResult::Auth { request, .. } => Some(request),
                JobResult::Failed { retry, .. } | JobResult::Cancelled { retry, .. } => {
                    retry.as_deref()
                }
                _ => None,
            },
            Self::Recording(_) => None,
        }
    }

    fn into_parts(self) -> (Option<Box<Request>>, JobProgress) {
        match self {
            Self::Pending {
                request, progress, ..
            } => (Some(request), progress),
            Self::Recording(progress) => (None, progress),
            Self::Active(active) => (Some(active.request), active.progress),
            Self::Finished(done) => {
                let request = match done.result {
                    JobResult::Auth { request, .. } => Some(request),
                    JobResult::Failed { retry, .. } | JobResult::Cancelled { retry, .. } => retry,
                    _ => None,
                };
                (request, done.progress)
            }
        }
    }
}

impl JobKind {
    const fn cancelled(&self) -> Completion {
        match self {
            Self::File(_) => Completion::File(FileOutcome::Cancelled),
            Self::Hls => Completion::Hls(HlsDownloadOutcome::Cancelled),
            Self::Dash => Completion::Dash(DashDownloadOutcome::Cancelled),
        }
    }
}

/// A read-only view for the panel and the originating dialog.
pub struct Job {
    pub id: JobId,
    pub name: String,
    pub automatic: bool,
    pub live: bool,
    pub quality: Option<u32>,
    pub duration_secs: Option<u64>,
    pub total: usize,
    pub directory: PathBuf,
    pub origin: Option<String>,
    pub(super) recording: Option<RecordId>,
    pub(super) playback: Option<Playback>,
    kind: JobKind,
    partial: bool,
    state: JobState,
}

impl Job {
    const fn new(id: JobId, directory: PathBuf, kind: JobKind, state: JobState) -> Self {
        Self {
            id,
            directory,
            name: String::new(),
            automatic: false,
            live: false,
            quality: None,
            duration_secs: None,
            total: 0,
            origin: None,
            recording: None,
            playback: None,
            kind,
            partial: false,
            state,
        }
    }

    pub(super) fn can_flush(&self) -> bool {
        if self.file_format().is_some() {
            return true;
        }
        let Some(Request {
            source: Source::Stream(plan),
            ..
        }) = self.state.request()
        else {
            return false;
        };
        self.recording.is_some() && super::cached(plan)
    }

    pub(super) fn fall_back(&mut self) -> bool {
        if !matches!(self.status(), Status::Failed | Status::Auth) {
            return false;
        }
        let Some(playback) = self.playback.take() else {
            return false;
        };
        match playback {
            Playback::Collecting(info) => self.record(info),
            Playback::Captured(ready, target) => self.ready(ready, target),
        }
        true
    }

    pub(super) fn from_recording(id: JobId, directory: PathBuf, info: Recording) -> Self {
        let kind = if info.hls {
            JobKind::Hls
        } else {
            JobKind::Dash
        };
        let progress = JobProgress {
            completed: info.segments,
            reused: info.segments,
            bytes: info.bytes,
            detail: None,
        };
        Self {
            automatic: true,
            recording: Some(info.id),
            live: info.live,
            quality: info.quality,
            name: info.name,
            ..Self::new(id, directory, kind, JobState::Recording(progress))
        }
    }

    pub(super) fn record(&mut self, info: Recording) {
        *self = Self::from_recording(self.id, std::mem::take(&mut self.directory), info);
    }

    pub(super) fn ready(&mut self, ready: Ready, target: Target) {
        let mut next = Self::automatic(self.id, ready, target);
        next.recording = self.recording;
        next.live = self.live;
        // Keep the captured counts visible until a worker starts saving.
        if let JobState::Recording(captured) = &mut self.state
            && let JobState::Pending { progress, .. } = &mut next.state
        {
            *progress = std::mem::take(captured);
        }
        *self = next;
    }

    pub(super) fn automatic(id: JobId, ready: Ready, target: Target) -> Self {
        Self {
            partial: ready.partial,
            quality: ready.quality,
            ..Self::stream(id, ready.plan, target, Some(ready.origins))
        }
    }

    pub(super) fn stream(
        id: JobId,
        plan: Plan,
        target: Target,
        origins: Option<Vec<Origin>>,
    ) -> Self {
        let (kind, name, total, duration_secs, origin) = match &plan {
            Plan::Hls(media) => (
                JobKind::Hls,
                media.suggested_file_name.clone(),
                media.segments.len(),
                Duration::try_from_secs_f64(media.playlist.total_duration_secs())
                    .ok()
                    .map(|duration| duration.as_secs()),
                media.manual_credentials_origin(),
            ),
            Plan::Dash(dash) => {
                let ms = dash
                    .primary
                    .segments
                    .iter()
                    .filter_map(|segment| segment.duration_ms)
                    .fold(0_u64, u64::saturating_add);
                (
                    JobKind::Dash,
                    dash.suggested_file_name.clone(),
                    dash.segments().count(),
                    (ms > 0).then_some(ms / 1000),
                    dash.manual_credentials_origin(),
                )
            }
        };
        Self {
            name,
            total,
            duration_secs,
            origin,
            automatic: origins.is_some(),
            ..Self::pending(
                id,
                kind,
                Request {
                    source: Source::Stream(plan),
                    target,
                    origins,
                },
            )
        }
    }

    pub(super) fn file(id: JobId, file: Box<FilePlan>, target: Target) -> Self {
        let kind = JobKind::File(file.format.clone());
        Self {
            automatic: true,
            name: file.name.clone(),
            ..Self::pending(
                id,
                kind,
                Request {
                    source: Source::File(file),
                    target,
                    origins: None,
                },
            )
        }
    }

    fn pending(id: JobId, kind: JobKind, request: Request) -> Self {
        Self::new(
            id,
            request.target.directory.clone(),
            kind,
            JobState::Pending {
                request: Box::new(request),
                paused: false,
                progress: JobProgress::default(),
            },
        )
    }

    #[must_use]
    pub fn can_retry(&self) -> bool {
        matches!(
            self.result(),
            Some(
                JobResult::Auth { .. }
                    | JobResult::Failed { retry: Some(_), .. }
                    | JobResult::Cancelled { retry: Some(_), .. }
            )
        )
    }

    pub(super) fn forget_request(&mut self) {
        let JobState::Finished(done) = &mut self.state else {
            return;
        };
        self.origin = None;
        match &mut done.result {
            JobResult::Failed { retry, .. } | JobResult::Cancelled { retry, .. } => *retry = None,
            JobResult::Auth { outcome, .. } => {
                done.result = outcome.take().map_or_else(
                    || JobResult::Cancelled {
                        retry: None,
                        outcome: None,
                    },
                    |outcome| JobResult::Failed {
                        retry: None,
                        outcome,
                    },
                );
            }
            _ => (),
        }
    }

    // Move the request and handle without cloning a plan. The caller replaces
    // the empty state before returning control to the manager.
    fn take_state(&mut self) -> JobState {
        std::mem::replace(&mut self.state, JobState::Recording(JobProgress::default()))
    }

    fn finish_with(&mut self, result: JobResult, progress: JobProgress) {
        // A late result belongs after newer jobs that finished first.
        static NEXT_RESULT: AtomicU64 = AtomicU64::new(1);
        self.state = JobState::Finished(Box::new(FinishedJob {
            order: NEXT_RESULT.fetch_add(1, Ordering::Relaxed),
            progress,
            result,
        }));
    }

    pub(super) fn incomplete(&mut self) {
        let (_, progress) = self.take_state().into_parts();
        self.origin = None;
        self.finish_with(JobResult::Incomplete, progress);
    }

    pub(super) fn require_auth(&mut self) {
        match self.take_state() {
            JobState::Pending {
                request, progress, ..
            } => self.finish_with(
                JobResult::Auth {
                    request,
                    outcome: None,
                },
                progress,
            ),
            state => self.state = state,
        }
    }

    pub(super) fn retry(&mut self) {
        if !self.can_retry() {
            return;
        }
        if let (Some(request), _) = self.take_state().into_parts() {
            self.state = JobState::Pending {
                request,
                paused: false,
                progress: JobProgress::default(),
            };
        }
    }

    pub(super) const fn running(&self) -> bool {
        matches!(self.state, JobState::Active(_))
    }

    pub(super) fn pause(&mut self, paused: bool) {
        match &mut self.state {
            JobState::Pending { paused: value, .. } => *value = paused,
            JobState::Active(active) if !matches!(active.mode, Mode::Cancelling) => {
                active.mode = if paused { Mode::Paused } else { Mode::Running };
                match &active.handle {
                    Handle::File(handle) => handle.set_paused(paused),
                    Handle::Hls(handle) => handle.set_paused(paused),
                    Handle::Dash(handle) => handle.set_paused(paused),
                }
            }
            _ => (),
        }
    }

    pub(super) fn cancel(&mut self) {
        if let JobState::Active(active) = &mut self.state {
            match &active.handle {
                Handle::File(handle) => handle.cancel(),
                Handle::Hls(handle) => handle.cancel(),
                Handle::Dash(handle) => handle.cancel(),
            }
            active.mode = Mode::Cancelling;
        } else if self.status().active() || self.status() == Status::Auth {
            self.finish(self.kind.cancelled());
        }
    }
    pub(super) fn credentials(
        &self,
        auth: ManualAuth,
    ) -> Result<Option<ManualCredentials>, ManualCredentialsError> {
        let url = match &self
            .state
            .request()
            .ok_or(ManualCredentialsError::NotEligible)?
            .source
        {
            Source::Stream(Plan::Hls(media)) => &media.playlist.url,
            Source::Stream(Plan::Dash(dash)) => &dash.manifest_url,
            Source::File(_) => return Err(ManualCredentialsError::NotEligible),
        };
        auth.into_credentials(self.origin.as_ref().map(|_| url))
    }

    pub(super) fn start(
        &mut self,
        auth: Option<ManualCredentials>,
    ) -> Result<(), ManualCredentialsError> {
        if !matches!(self.status(), Status::Queued | Status::Auth) {
            return Ok(());
        }
        let request = self
            .state
            .request()
            .ok_or(ManualCredentialsError::NotEligible)?;
        let target = &request.target;
        let wake = target.wake.clone();
        let started = match &request.source {
            Source::File(plan) => FileHandle::start(
                (**plan).clone(),
                target.directory.clone(),
                target.storage.clone(),
                wake,
            )
            .map(Handle::File)
            .map_err(|error| Completion::File(FileOutcome::Failed(error))),
            Source::Stream(Plan::Hls(plan)) => {
                let config = request.stream_config(plan.as_ref());
                let started = start_hls_download_with_manual(config, auth, move || wake());
                match started {
                    Ok(handle) => Ok(Handle::Hls(handle)),
                    Err(ManualStartError::Credentials(error)) => return Err(error),
                    Err(ManualStartError::Download(error)) => {
                        Err(Completion::Hls(HlsDownloadOutcome::Failed(error)))
                    }
                }
            }
            Source::Stream(Plan::Dash(plan)) => {
                let config = request.stream_config(plan.as_ref());
                let started = start_dash_download_with_manual(config, auth, move || wake());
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
                if let (Some(request), _) = self.take_state().into_parts() {
                    self.state = JobState::Active(Box::new(ActiveJob {
                        request,
                        handle,
                        mode: Mode::Running,
                        progress: JobProgress::default(),
                    }));
                    self.snapshot();
                }
            }
            Err(completion) => self.finish(completion),
        }
        Ok(())
    }

    fn snapshot(&mut self) {
        let JobState::Active(active) = &mut self.state else {
            return;
        };
        let progress_info = &mut active.progress;
        if self.automatic {
            // Only the manual inspection dialogs render individual segments.
            let totals = match &active.handle {
                Handle::File(handle) => {
                    progress_info.bytes = handle.bytes();
                    return;
                }
                Handle::Hls(handle) => handle.totals(),
                Handle::Dash(handle) => handle.totals(),
            };
            progress_info.completed = totals.completed;
            progress_info.reused = totals.reused;
            progress_info.bytes = totals.downloaded_bytes;
            return;
        }
        match &active.handle {
            Handle::Hls(handle) => {
                let progress = handle.progress();
                progress_info.completed = progress.completed_segments;
                progress_info.reused = progress.reused_segments;
                progress_info.bytes = progress.downloaded_bytes;
                progress_info.detail = Some(Progress::Hls(progress));
            }
            Handle::Dash(handle) => {
                let progress = handle.progress();
                progress_info.completed = progress.tracks.iter().map(|track| track.completed).sum();
                progress_info.reused = progress.tracks.iter().map(|track| track.reused).sum();
                progress_info.bytes = progress.downloaded_bytes;
                progress_info.detail = Some(Progress::Dash(progress));
            }
            Handle::File(_) => (),
        }
    }

    pub(super) fn duplicate(&self) -> bool {
        matches!(self.result(), Some(JobResult::Duplicate))
    }

    pub(super) fn poll(&mut self) -> bool {
        let JobState::Active(active) = &self.state else {
            return false;
        };
        let outcome = match &active.handle {
            Handle::File(handle) => handle.try_finish().map(Completion::File),
            Handle::Hls(handle) => handle.try_finish().map(Completion::Hls),
            Handle::Dash(handle) => handle.try_finish().map(Completion::Dash),
        };
        self.snapshot();
        let Some(outcome) = outcome else { return false };
        self.finish(outcome);
        true
    }

    pub(super) fn wait(&mut self) {
        match self.take_state() {
            JobState::Active(active) => {
                let outcome = match active.handle {
                    Handle::File(handle) => Completion::File(handle.wait()),
                    Handle::Hls(handle) => Completion::Hls(handle.wait()),
                    Handle::Dash(handle) => Completion::Dash(handle.wait()),
                };
                self.complete(outcome, Some(active.request), active.progress);
            }
            state => self.state = state,
        }
    }

    fn finish(&mut self, outcome: Completion) {
        let (request, progress) = self.take_state().into_parts();
        self.complete(outcome, request, progress);
    }

    fn complete(
        &mut self,
        mut outcome: Completion,
        request: Option<Box<Request>>,
        mut progress: JobProgress,
    ) {
        if let Completion::Hls(HlsDownloadOutcome::Failed(HlsDownloadError::HttpStatus {
            segment_url,
            ..
        })) = &mut outcome
        {
            // The dialog only needs the segment number and HTTP status.
            *segment_url = String::new();
        }

        let published = match &outcome {
            Completion::File(FileOutcome::Completed(path, bytes)) => Some((path, *bytes, 0)),
            Completion::Hls(HlsDownloadOutcome::Completed(result)) => {
                Some((&result.path, result.total_bytes, result.reused_segments))
            }
            Completion::Dash(DashDownloadOutcome::Completed(result)) => {
                Some((&result.path, result.total_bytes, result.reused_segments))
            }
            _ => None,
        };
        let result = if let Some((path, bytes, reused)) = published {
            self.origin = None;
            if let Some(file_name) = path.file_name() {
                self.name = file_name.to_string_lossy().into_owned();
            }
            progress.bytes = bytes;
            progress.completed = self.total;
            progress.reused = reused;
            JobResult::Published {
                path: path.clone(),
                partial: self.partial,
                outcome,
            }
        } else {
            match (outcome, request) {
                (Completion::File(FileOutcome::Duplicate), _) => JobResult::Duplicate,
                (
                    outcome @ (Completion::File(FileOutcome::Cancelled)
                    | Completion::Hls(HlsDownloadOutcome::Cancelled)
                    | Completion::Dash(DashDownloadOutcome::Cancelled)),
                    retry,
                ) => JobResult::Cancelled {
                    retry,
                    outcome: Some(outcome),
                },
                (
                    outcome @ (Completion::Hls(HlsDownloadOutcome::Failed(
                        HlsDownloadError::HttpStatus {
                            status: 401 | 403, ..
                        },
                    ))
                    | Completion::Dash(DashDownloadOutcome::Failed(
                        DashDownloadError::HttpStatus {
                            status: 401 | 403, ..
                        },
                    ))),
                    Some(request),
                ) if self.origin.is_some() => JobResult::Auth {
                    request,
                    outcome: Some(outcome),
                },
                (outcome, retry) => JobResult::Failed { retry, outcome },
            }
        };
        self.finish_with(result, progress);
    }
}

#[cfg(test)]
mod tests;
