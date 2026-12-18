//! Run missing segments with bounded concurrency and keep the first failure.

use std::io;
use std::sync::Arc;

use tokio::runtime::Builder;
use tokio::sync::{Semaphore, watch};
use tokio::task::{JoinError, JoinSet};

use super::DownloadControl;

const MAX_CONCURRENCY: usize = 8;

/// A fetch failure stops the other tasks without marking the entire job as
/// cancelled by the user. The protocol chooses how much error detail to show.
#[derive(Debug)]
pub enum FetchFailure<E> {
    Cancelled,
    Failed(E),
    Panicked(JoinError),
    Runtime(io::Error),
}

impl DownloadControl {
    /// Runs on the download thread. Each task starts after obtaining a permit
    /// and waiting out a pause. Check the aggregate budget on every success.
    pub fn fetch_all<J, E, F>(
        self: &Arc<Self>,
        jobs: Vec<J>,
        concurrency: usize,
        fetch: impl Fn(J, watch::Receiver<bool>) -> F,
        check_budget: impl Fn() -> Result<(), E>,
    ) -> Result<(), FetchFailure<E>>
    where
        E: Send + 'static,
        F: Future<Output = Result<(), FetchFailure<E>>> + Send + 'static,
    {
        if jobs.is_empty() {
            return Ok(());
        }
        let runtime = Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .map_err(FetchFailure::Runtime)?;
        runtime.block_on(async {
            let permits = Arc::new(Semaphore::new(concurrency.clamp(1, MAX_CONCURRENCY)));
            let mut tasks = JoinSet::new();
            for job in jobs {
                let permits = Arc::clone(&permits);
                let control = Arc::clone(self);
                let cancel = self.stop_fetches.subscribe();
                let task = fetch(job, cancel.clone());
                tasks.spawn(async move {
                    let _permit = permits
                        .acquire_owned()
                        .await
                        .map_err(|_| FetchFailure::Cancelled)?;
                    if !control.pause.before_fetch(&control.cancelled).await || *cancel.borrow() {
                        return Err(FetchFailure::Cancelled);
                    }
                    drop(cancel);
                    task.await
                });
            }
            self.drain(tasks, check_budget).await
        })
    }

    async fn drain<E: 'static>(
        &self,
        mut tasks: JoinSet<Result<(), FetchFailure<E>>>,
        check_budget: impl Fn() -> Result<(), E>,
    ) -> Result<(), FetchFailure<E>> {
        let mut cancelled = false;
        let mut failure = None;
        while let Some(joined) = tasks.join_next().await {
            let error = match joined {
                Ok(Ok(())) => match check_budget() {
                    Ok(()) => continue,
                    Err(error) => FetchFailure::Failed(error),
                },
                Err(error) if error.is_panic() => FetchFailure::Panicked(error),
                Ok(Err(FetchFailure::Cancelled)) | Err(_) => {
                    cancelled = true;
                    continue;
                }
                Ok(Err(error)) => error,
            };
            if failure.is_none() {
                failure = Some(error);
                self.stop_fetches.send_replace(true);
                tasks.abort_all();
            }
        }
        match failure {
            Some(error) => Err(error),
            None if cancelled || self.is_cancelled() => Err(FetchFailure::Cancelled),
            None => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    use tokio::sync::Notify;

    use super::{DownloadControl, FetchFailure};

    #[test]
    fn budget_failure_stops_other_fetches_without_reporting_user_cancellation() {
        let control = Arc::new(DownloadControl::default());
        let started = Arc::new(Notify::new());
        let timed_out = Arc::new(AtomicBool::new(false));
        let result = control.fetch_all(
            vec![true, false],
            2,
            |slow, mut stop| {
                let started = Arc::clone(&started);
                let timed_out = Arc::clone(&timed_out);
                async move {
                    if slow {
                        started.notify_one();
                        if tokio::time::timeout(Duration::from_secs(5), stop.changed())
                            .await
                            .is_err()
                        {
                            timed_out.store(true, Ordering::Release);
                        }
                        return Err(FetchFailure::Cancelled);
                    }
                    tokio::time::timeout(Duration::from_secs(5), started.notified())
                        .await
                        .map_err(|_| FetchFailure::Failed("second fetch did not start"))?;
                    Ok(())
                }
            },
            || Err("too large"),
        );
        assert!(matches!(result, Err(FetchFailure::Failed("too large"))));
        assert!(!timed_out.load(Ordering::Acquire));
        assert!(!control.is_cancelled());
    }
}
