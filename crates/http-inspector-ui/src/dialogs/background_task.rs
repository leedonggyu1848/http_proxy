//! Frame-polled background tasks that wake egui for a repaint when finished.

use std::io;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, SendError, Sender, TryRecvError};
use std::thread;

use eframe::egui;
use http_inspector_app::Wake;

/// What a poll of a [`BackgroundTask`] found.
pub(crate) enum TaskPoll<T> {
    Pending,
    Ready(io::Result<T>),
    Disconnected,
}

/// Wake callback that asks egui to repaint.
pub(crate) fn wake(context: &egui::Context) -> Wake {
    let context = context.clone();
    Arc::new(move || context.request_repaint())
}

/// Result of a unit of work running on its own thread, polled once per frame.
pub(crate) struct BackgroundTask<T>(Receiver<io::Result<T>>);

impl<T> BackgroundTask<T> {
    pub(super) const fn track(receiver: Receiver<io::Result<T>>) -> Self {
        Self(receiver)
    }

    pub(crate) fn poll(&self) -> TaskPoll<T> {
        match self.0.try_recv() {
            Ok(result) => TaskPoll::Ready(result),
            Err(TryRecvError::Empty) => TaskPoll::Pending,
            Err(TryRecvError::Disconnected) => TaskPoll::Disconnected,
        }
    }
}

impl<T: Send + 'static> BackgroundTask<T> {
    pub(crate) fn start(
        name: &str,
        context: &egui::Context,
        work: impl FnOnce() -> io::Result<T> + Send + 'static,
    ) -> Self {
        Self::start_with_wake(name, &wake(context), work)
    }

    fn start_with_wake(
        name: &str,
        wake: &Wake,
        work: impl FnOnce() -> io::Result<T> + Send + 'static,
    ) -> Self {
        let (task, starter) = Self::deferred();
        starter.start_with_wake(name, wake, work);
        task
    }

    /// Lets egui mark the task pending before its screenshot callback can run.
    pub(super) fn deferred() -> (Self, TaskStarter<T>) {
        let (sender, receiver) = mpsc::channel();
        (Self::track(receiver), TaskStarter(sender))
    }
}

/// Sender half that starts the work of a task made by [`BackgroundTask::deferred`].
pub(super) struct TaskStarter<T>(Sender<io::Result<T>>);

impl<T: Send + 'static> TaskStarter<T> {
    pub(super) fn start(
        self,
        name: &str,
        context: &egui::Context,
        work: impl FnOnce() -> io::Result<T> + Send + 'static,
    ) {
        self.start_with_wake(name, &wake(context), work);
    }

    fn start_with_wake(
        self,
        name: &str,
        wake: &Wake,
        work: impl FnOnce() -> io::Result<T> + Send + 'static,
    ) {
        self.start_reporting_with_wake(name, wake, |_| work());
    }

    /// Allows the worker to report an intermediate value before its final result.
    pub(super) fn start_reporting(
        self,
        name: &str,
        context: &egui::Context,
        work: impl FnOnce(&dyn Fn(T) -> Result<(), SendError<()>>) -> io::Result<T> + Send + 'static,
    ) {
        self.start_reporting_with_wake(name, &wake(context), work);
    }

    #[expect(
        clippy::disallowed_types,
        reason = "GUI frame-polled background task adapter owns its worker thread"
    )]
    fn start_reporting_with_wake(
        self,
        name: &str,
        wake: &Wake,
        work: impl FnOnce(&dyn Fn(T) -> Result<(), SendError<()>>) -> io::Result<T> + Send + 'static,
    ) {
        self.start_with(wake, work, |worker| {
            thread::Builder::new().name(name.to_owned()).spawn(worker)?;
            Ok(())
        });
    }

    fn start_with(
        self,
        wake: &Wake,
        work: impl FnOnce(&dyn Fn(T) -> Result<(), SendError<()>>) -> io::Result<T> + Send + 'static,
        spawn: impl FnOnce(Box<dyn FnOnce() + Send>) -> io::Result<()>,
    ) {
        let sender = self.0.clone();
        let worker_wake = Arc::clone(wake);
        if let Err(error) = spawn(Box::new(move || {
            let result = work(&|value| sender.send(Ok(value)).map_err(|_| SendError(())));
            let _receiver_closed = sender.send(result);
            worker_wake();
        })) {
            let _receiver_closed = self.0.send(Err(error));
            wake();
        }
    }
}

#[cfg(test)]
mod tests;
