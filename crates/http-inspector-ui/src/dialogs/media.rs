//! Inspection and download state shared by the HLS and DASH dialogs.

use std::io;
use std::time::Duration;

use eframe::egui;
use http_inspector_app::media::{Job, JobId, MediaManager};

use super::background_task::{BackgroundTask, TaskPoll};

pub(super) mod segments;
pub(super) mod widgets;

pub(super) enum InspectFailure<E> {
    Inspect(E),
    WorkerDisconnected,
    Io(io::Error),
}

/// A pending inspection keeps its receiver and schedules the next fallback poll.
pub(super) fn poll_inspection<T, E>(
    task: &mut Option<BackgroundTask<Result<T, E>>>,
    context: &egui::Context,
) -> Option<Result<T, InspectFailure<E>>> {
    let result = match task.as_ref()?.poll() {
        TaskPoll::Pending => {
            context.request_repaint_after(Duration::from_millis(100));
            return None;
        }
        TaskPoll::Ready(Ok(result)) => result.map_err(InspectFailure::Inspect),
        TaskPoll::Ready(Err(error)) => Err(InspectFailure::Io(error)),
        TaskPoll::Disconnected => Err(InspectFailure::WorkerDisconnected),
    };
    *task = None;
    Some(result)
}

/// The manager owns the job. Closing a dialog only detaches its view of it.
#[derive(Default)]
pub(super) enum Download<S, O, P> {
    #[default]
    Idle,
    Active {
        selection: S,
        id: JobId,
    },
    Finished(FinishedDownload<S, O, P>),
}

pub(super) struct FinishedDownload<S, O, P> {
    pub(super) selection: S,
    // Busy jobs with manual credentials need a fresh submission in Downloads.
    pub(super) outcome: Option<O>,
    pub(super) statuses: P,
}

impl<S: Copy + Eq, O, P> Download<S, O, P> {
    pub(super) const fn active_id(&self) -> Option<JobId> {
        match self {
            Self::Active { id, .. } => Some(*id),
            _ => None,
        }
    }

    pub(super) fn finished_for(&self, selection: Option<S>) -> Option<&FinishedDownload<S, O, P>> {
        match self {
            Self::Finished(result) if selection == Some(result.selection) => Some(result),
            _ => None,
        }
    }

    pub(super) fn can_start(&self, selection: Option<S>) -> bool {
        self.active_id().is_none()
            && self
                .finished_for(selection)
                .is_none_or(|result| result.outcome.is_some())
    }

    pub(super) fn clear_finished(&mut self) {
        if matches!(self, Self::Finished(_)) {
            *self = Self::Idle;
        }
    }

    pub(super) fn cancel(&self, manager: &mut MediaManager) {
        if let Some(id) = self.active_id() {
            manager.cancel(id);
        }
    }

    pub(super) fn poll(
        &mut self,
        manager: &MediaManager,
        snapshot: impl FnOnce(&Job) -> (Option<O>, P),
    ) {
        let Self::Active { id, selection } = *self else {
            return;
        };
        let Some(job) = manager.job(id) else {
            *self = Self::Idle;
            return;
        };
        if !job.status().active() {
            let (outcome, statuses) = snapshot(job);
            *self = Self::Finished(FinishedDownload {
                selection,
                outcome,
                statuses,
            });
        }
    }
}
