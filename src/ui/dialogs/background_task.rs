//! Adapts the app crate's task runner to egui: the UI hands over a context,
//! the runner gets a wake callback that requests a repaint.

use std::io;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, SendError};

use eframe::egui;
use http_inspector_app::Wake;
use http_inspector_app::task as app;

pub(crate) use app::TaskPoll;

/// Wake callback that asks egui to repaint.
pub(crate) fn wake(context: &egui::Context) -> Wake {
    let context = context.clone();
    Arc::new(move || context.request_repaint())
}

pub(crate) struct BackgroundTask<T>(app::BackgroundTask<T>);

impl<T> BackgroundTask<T> {
    pub(super) const fn track(receiver: Receiver<io::Result<T>>) -> Self {
        Self(app::BackgroundTask::track(receiver))
    }

    pub(crate) fn poll(&self) -> TaskPoll<T> {
        self.0.poll()
    }
}

impl<T: Send + 'static> BackgroundTask<T> {
    pub(crate) fn start(
        name: &str,
        context: &egui::Context,
        work: impl FnOnce() -> io::Result<T> + Send + 'static,
    ) -> Self {
        Self(app::BackgroundTask::start(name, &wake(context), work))
    }

    /// Lets egui mark the task pending before its screenshot callback can run.
    pub(super) fn deferred() -> (Self, TaskStarter<T>) {
        let (task, starter) = app::BackgroundTask::deferred();
        (Self(task), TaskStarter(starter))
    }
}

pub(super) struct TaskStarter<T>(app::TaskStarter<T>);

impl<T: Send + 'static> TaskStarter<T> {
    pub(super) fn start(
        self,
        name: &str,
        context: &egui::Context,
        work: impl FnOnce() -> io::Result<T> + Send + 'static,
    ) {
        self.0.start(name, &wake(context), work);
    }

    /// Allows the worker to report an intermediate value before its final result.
    pub(super) fn start_reporting(
        self,
        name: &str,
        context: &egui::Context,
        work: impl FnOnce(&dyn Fn(T) -> Result<(), SendError<()>>) -> io::Result<T> + Send + 'static,
    ) {
        self.0.start_reporting(name, &wake(context), work);
    }
}
