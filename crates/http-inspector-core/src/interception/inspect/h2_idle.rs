//! Idle timeout for inspected HTTP/2 client connections.
//!
//! The HTTP/1 server closes a connection that sends no request headers within
//! `HEADER_READ_TIMEOUT`, including while it idles between requests. Hyper's
//! HTTP/2 server has no equivalent, so a connection with no open stream is
//! closed after the same period.

use super::ProxyBody;
use http::Response;
use http_body_util::BodyExt;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::watch;
use tokio::time::timeout;

/// Counts the streams that are currently open on one HTTP/2 connection.
#[derive(Clone)]
pub(super) struct StreamTracker(Arc<watch::Sender<usize>>);

/// Keeps one stream counted until its response body is dropped.
pub(super) struct StreamGuard(Arc<watch::Sender<usize>>);

impl StreamTracker {
    pub(super) fn new() -> Self {
        Self(Arc::new(watch::channel(0).0))
    }

    pub(super) fn enter(&self) -> StreamGuard {
        self.0.send_modify(|open| *open += 1);
        StreamGuard(Arc::clone(&self.0))
    }

    /// Resolves once no stream has been open for `idle`.
    pub(super) async fn idle_for(&self, idle: Duration) {
        let mut open = self.0.subscribe();
        loop {
            let none_open = *open.borrow_and_update() == 0;
            if none_open {
                match timeout(idle, open.changed()).await {
                    Err(_) | Ok(Err(_)) => return,
                    Ok(Ok(())) => {}
                }
            } else if open.changed().await.is_err() {
                return;
            }
        }
    }
}

impl Drop for StreamGuard {
    fn drop(&mut self) {
        self.0.send_modify(|open| *open = open.saturating_sub(1));
    }
}

impl StreamGuard {
    /// Counts the stream until the response body, including its streaming
    /// phase, is dropped.
    pub(super) fn hold_until_body_ends(self, response: Response<ProxyBody>) -> Response<ProxyBody> {
        response.map(|body| {
            body.map_frame(move |frame| {
                let _open = &self;
                frame
            })
            .boxed()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::time::{Instant, sleep};

    const IDLE: Duration = Duration::from_millis(60);

    #[tokio::test]
    async fn connection_without_streams_goes_idle() {
        let tracker = StreamTracker::new();
        let started = Instant::now();
        tracker.idle_for(IDLE).await;
        assert!(started.elapsed() >= IDLE);
    }

    #[tokio::test]
    async fn open_stream_postpones_idle_until_it_ends() {
        let tracker = StreamTracker::new();
        let guard = tracker.enter();
        let waiting = tokio::spawn({
            let tracker = tracker.clone();
            async move { tracker.idle_for(IDLE).await }
        });
        sleep(IDLE * 3).await;
        assert!(!waiting.is_finished());
        let released = Instant::now();
        drop(guard);
        assert!(waiting.await.is_ok());
        assert!(released.elapsed() >= IDLE);
    }

    #[tokio::test]
    async fn streaming_body_counts_as_open() {
        let tracker = StreamTracker::new();
        let response = tracker.enter().hold_until_body_ends(Response::new(
            http_body_util::Empty::new()
                .map_err(|never| match never {})
                .boxed(),
        ));
        let waiting = tokio::spawn({
            let tracker = tracker.clone();
            async move { tracker.idle_for(IDLE).await }
        });
        sleep(IDLE * 3).await;
        assert!(!waiting.is_finished());
        drop(response);
        assert!(waiting.await.is_ok());
    }
}
