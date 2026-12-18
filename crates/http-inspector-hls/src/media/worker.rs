//! Cancellation and result delivery for a streaming download.

use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;

use tokio::sync::watch;

use super::PauseGate;

mod fetch;
pub use fetch::FetchFailure;

/// A cancellation wakes both paused assembly and in-flight fetches.
pub struct DownloadControl {
    pause: PauseGate,
    cancelled: AtomicBool,
    stop_fetches: watch::Sender<bool>,
}

impl Default for DownloadControl {
    fn default() -> Self {
        Self {
            pause: PauseGate::default(),
            cancelled: AtomicBool::new(false),
            stop_fetches: watch::Sender::new(false),
        }
    }
}

impl DownloadControl {
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
        self.pause.set_paused(false);
        self.stop_fetches.send_replace(true);
    }

    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    /// For synchronous copy and ffmpeg loops that poll for cancellation.
    #[must_use]
    pub const fn cancellation_flag(&self) -> &AtomicBool {
        &self.cancelled
    }

    /// Waits for a resume or cancellation. Returns false on cancellation.
    #[must_use]
    pub fn before_assembly(&self) -> bool {
        self.pause.before_assembly(&self.cancelled)
    }
}

/// Wake the observer after making progress or the final result available.
pub type DownloadNotify = Arc<dyn Fn() + Send + Sync>;

/// Dropping the last observer cancels the download without blocking the UI.
pub struct DownloadWorker<T> {
    control: Arc<DownloadControl>,
    done: Receiver<T>,
    stopped: fn() -> T,
}

impl<T: Send + 'static> DownloadWorker<T> {
    /// The worker publishes the result before the final wakeup. A blocking
    /// caller also waits for that callback to return.
    pub fn spawn(
        name: &str,
        control: &Arc<DownloadControl>,
        notify: impl Fn() + Send + Sync + 'static,
        stopped: fn() -> T,
        run: impl FnOnce(&DownloadNotify) -> T + Send + 'static,
    ) -> io::Result<Self> {
        let notify: DownloadNotify = Arc::new(notify);
        let (sender, done) = mpsc::channel();
        thread::Builder::new()
            .name(name.to_owned())
            .spawn(move || {
                let result = run(&notify);
                let _ = sender.send(result);
                notify();
                drop(sender);
            })?;
        Ok(Self {
            control: Arc::clone(control),
            done,
            stopped,
        })
    }

    pub fn set_paused(&self, paused: bool) {
        self.control.pause.set_paused(paused);
    }

    pub fn cancel(&self) {
        self.control.cancel();
    }

    /// Takes the outcome without waiting for the final notification.
    #[must_use]
    pub fn try_finish(&self) -> Option<T> {
        match self.done.try_recv() {
            Ok(outcome) => Some(outcome),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some((self.stopped)()),
        }
    }

    /// Waits for the sender to disconnect after its final notification.
    #[must_use]
    pub fn wait(self) -> T {
        self.done.iter().last().unwrap_or_else(self.stopped)
    }
}

impl<T> Drop for DownloadWorker<T> {
    fn drop(&mut self) {
        self.control.cancel();
    }
}
