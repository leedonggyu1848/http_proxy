//! One pause state for both asynchronous fetches and synchronous assembly.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};

use tokio::sync::Notify;

/// Stops scheduling new segments while leaving in-flight work intact.
#[derive(Default)]
pub struct PauseGate {
    paused: Mutex<bool>,
    fetches: Notify,
    assembly: Condvar,
}

impl PauseGate {
    fn state(&self) -> MutexGuard<'_, bool> {
        self.paused.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Also call with `false` after setting the cancellation flag so that both
    /// kinds of worker wake up, even when no more segments will complete.
    pub fn set_paused(&self, paused: bool) {
        *self.state() = paused;
        if !paused {
            self.fetches.notify_waiters();
            self.assembly.notify_all();
        }
    }

    /// Waits after acquiring a fetch permit. Returns false on cancellation.
    pub async fn before_fetch(&self, cancelled: &AtomicBool) -> bool {
        loop {
            // Register before testing the predicate to avoid losing a resume.
            let resumed = self.fetches.notified();
            if !*self.state() || cancelled.load(Ordering::Acquire) {
                return !cancelled.load(Ordering::Acquire);
            }
            resumed.await;
        }
    }

    /// Waits between assembly steps. Returns false on cancellation.
    #[must_use]
    pub fn before_assembly(&self, cancelled: &AtomicBool) -> bool {
        let _guard = self
            .assembly
            .wait_while(self.state(), |paused| {
                *paused && !cancelled.load(Ordering::Acquire)
            })
            .unwrap_or_else(PoisonError::into_inner);
        !cancelled.load(Ordering::Acquire)
    }
}
