//! Status and progress are derived from the current state for the download panel and dialogs.
use super::{
    Completion, DashDownloadOutcome, DashDownloadProgress, FileError, FileOutcome,
    HlsDownloadOutcome, HlsDownloadProgress, Job, JobKind, JobProgress, JobResult, JobState, Mode,
    Progress, Status,
};

impl Job {
    #[must_use]
    pub const fn status(&self) -> Status {
        match &self.state {
            JobState::Recording(_) => Status::Recording,
            JobState::Pending { paused: true, .. } => Status::Paused,
            JobState::Pending { paused: false, .. } => Status::Queued,
            JobState::Active(active) => match active.mode {
                Mode::Running => Status::Running,
                Mode::Paused => Status::Paused,
                Mode::Cancelling => Status::Cancelling,
            },
            JobState::Finished(done) => match done.result {
                JobResult::Published { partial: true, .. } => Status::Partial,
                JobResult::Published { .. } | JobResult::Duplicate => Status::Completed,
                JobResult::Failed { .. } => Status::Failed,
                JobResult::Cancelled { .. } => Status::Cancelled,
                JobResult::Auth { .. } => Status::Auth,
                JobResult::Incomplete => Status::Incomplete,
            },
        }
    }

    fn progress(&self) -> &JobProgress {
        match &self.state {
            JobState::Recording(progress) | JobState::Pending { progress, .. } => progress,
            JobState::Active(active) => &active.progress,
            JobState::Finished(done) => &done.progress,
        }
    }

    #[must_use]
    pub fn completed(&self) -> usize {
        self.progress().completed
    }

    #[must_use]
    pub fn reused(&self) -> usize {
        self.progress().reused
    }

    #[must_use]
    pub fn bytes(&self) -> u64 {
        self.progress().bytes
    }

    #[must_use]
    pub const fn is_hls(&self) -> bool {
        matches!(self.kind, JobKind::Hls)
    }

    #[must_use]
    pub fn format_label(&self) -> &str {
        match &self.kind {
            JobKind::File(format) => format,
            JobKind::Hls => "HLS",
            JobKind::Dash => "DASH",
        }
    }

    #[must_use]
    pub fn file_format(&self) -> Option<&str> {
        if let JobKind::File(format) = &self.kind {
            Some(format)
        } else {
            None
        }
    }

    #[must_use]
    pub fn file_error(&self) -> Option<FileError> {
        if let Some(Completion::File(FileOutcome::Failed(error))) = self.outcome() {
            Some(*error)
        } else {
            None
        }
    }

    #[must_use]
    pub fn path(&self) -> Option<&std::path::Path> {
        match self.result()? {
            JobResult::Published { path, .. } => Some(path),
            _ => None,
        }
    }

    pub(super) fn result(&self) -> Option<&JobResult> {
        if let JobState::Finished(done) = &self.state {
            Some(&done.result)
        } else {
            None
        }
    }

    fn outcome(&self) -> Option<&Completion> {
        match self.result()? {
            JobResult::Published { outcome, .. } | JobResult::Failed { outcome, .. } => {
                Some(outcome)
            }
            JobResult::Auth { outcome, .. } | JobResult::Cancelled { outcome, .. } => {
                outcome.as_ref()
            }
            _ => None,
        }
    }

    pub(in crate::media) fn finished_order(&self) -> Option<u64> {
        if let JobState::Finished(done) = &self.state {
            Some(done.order)
        } else {
            None
        }
    }

    #[must_use]
    pub fn hls_progress(&self) -> Option<&HlsDownloadProgress> {
        if let Some(Progress::Hls(progress)) = &self.progress().detail {
            Some(progress)
        } else {
            None
        }
    }

    #[must_use]
    pub fn dash_progress(&self) -> Option<&DashDownloadProgress> {
        if let Some(Progress::Dash(progress)) = &self.progress().detail {
            Some(progress)
        } else {
            None
        }
    }

    #[must_use]
    pub fn hls_outcome(&self) -> Option<&HlsDownloadOutcome> {
        if let Some(Completion::Hls(outcome)) = self.outcome() {
            Some(outcome)
        } else {
            None
        }
    }

    #[must_use]
    pub fn dash_outcome(&self) -> Option<&DashDownloadOutcome> {
        if let Some(Completion::Dash(outcome)) = self.outcome() {
            Some(outcome)
        } else {
            None
        }
    }
}
