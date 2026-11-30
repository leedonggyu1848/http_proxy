//! Request-body replay for a single retry: the first-attempt body remembers up to
//! a limit of streamed bytes so a stale reused connection can be retried fresh.

use std::collections::VecDeque;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};

use bytes::Bytes;
use http_body::{Body, Frame, SizeHint};
use http_inspector_exchange::SendCompleteHandle;

use super::store::lock_recovering;

struct ReplayState<B> {
    inner: Option<B>,
    chunks: VecDeque<Bytes>,
    buffered_bytes: usize,
    limit: usize,
    overflowed: bool,
}

/// Streaming request body wrapper for the first attempt on a reused connection.
///
/// Frames are forwarded immediately without pre-buffering while up to `limit`
/// bytes are remembered so an idempotent request can be replayed cleanly on a
/// fresh connection if the reused idle socket was closed.
pub(in crate::interception) struct AttemptBody<B> {
    state: Arc<Mutex<ReplayState<B>>>,
    size_hint: SizeHint,
}

/// Handle kept by the forwarding path to reclaim buffered frames and any unread
/// remainder if the first attempt on a reused connection fails cleanly.
pub(in crate::interception) struct RetryBodyHandle<B> {
    state: Arc<Mutex<ReplayState<B>>>,
}

/// Request body replayed on a fresh connection after a stale pooled connection
/// failed. Emits remembered chunks first, then continues streaming unread
/// frames from the original body so observers only see each byte once.
pub(in crate::interception) struct ReplayedBody<B> {
    chunks: VecDeque<Bytes>,
    remaining: Option<B>,
    on_end: Option<SendCompleteHandle>,
}

impl<B> ReplayedBody<B> {
    /// Attaches a completion marker that fires as soon as the retried request
    /// body finishes streaming on the fresh connection.
    pub(in crate::interception) fn with_on_end(mut self, handle: SendCompleteHandle) -> Self {
        if self.chunks.is_empty() && self.remaining.is_none() {
            handle.finish();
        } else {
            self.on_end = Some(handle);
        }
        self
    }
}

/// Splits `body` into a streaming first-attempt body and a retry handle.
pub(in crate::interception) fn replayable_body<B>(
    body: B,
    limit: usize,
) -> (AttemptBody<B>, RetryBodyHandle<B>)
where
    B: Body,
{
    let size_hint = body.size_hint();
    let inner = (!body.is_end_stream()).then_some(body);
    let state = Arc::new(Mutex::new(ReplayState {
        inner,
        chunks: VecDeque::new(),
        buffered_bytes: 0,
        limit,
        overflowed: false,
    }));
    (
        AttemptBody {
            state: Arc::clone(&state),
            size_hint,
        },
        RetryBodyHandle { state },
    )
}

impl<B> RetryBodyHandle<B> {
    /// Extracts a replayable body for a single retry, or returns `None` when
    /// more than `limit` bytes or trailers were already sent on the dead socket.
    pub(in crate::interception) fn take_retry_body(self) -> Option<ReplayedBody<B>> {
        let mut state = lock_recovering(&self.state);
        if state.overflowed {
            return None;
        }
        let chunks = std::mem::take(&mut state.chunks);
        let remaining = state.inner.take();
        drop(state);
        Some(ReplayedBody {
            chunks,
            remaining,
            on_end: None,
        })
    }
}

impl<B> Body for AttemptBody<B>
where
    B: Body<Data = Bytes> + Unpin,
{
    type Data = Bytes;
    type Error = B::Error;

    fn poll_frame(
        self: Pin<&mut Self>,
        context: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
        let mut state = lock_recovering(&self.state);
        let Some(inner) = state.inner.as_mut() else {
            return Poll::Ready(None);
        };
        let polled = Pin::new(&mut *inner).poll_frame(context);
        let end_stream = inner.is_end_stream();
        match &polled {
            Poll::Ready(Some(Ok(frame))) => {
                if let Some(data) = frame.data_ref() {
                    if !state.overflowed {
                        if state.buffered_bytes.saturating_add(data.len()) <= state.limit {
                            state.buffered_bytes += data.len();
                            state.chunks.push_back(data.clone());
                        } else {
                            state.overflowed = true;
                            state.chunks.clear();
                        }
                    }
                } else {
                    // Trailers are not buffered for replay.
                    state.overflowed = true;
                    state.chunks.clear();
                }
                if end_stream {
                    state.inner = None;
                }
            }
            Poll::Ready(None) => {
                state.inner = None;
            }
            Poll::Ready(Some(Err(_))) => {
                state.overflowed = true;
                state.chunks.clear();
                state.inner = None;
            }
            Poll::Pending => {}
        }
        polled
    }

    fn is_end_stream(&self) -> bool {
        lock_recovering(&self.state).inner.is_none()
    }

    fn size_hint(&self) -> SizeHint {
        self.size_hint
    }
}

impl<B> Body for ReplayedBody<B>
where
    B: Body<Data = Bytes> + Unpin,
{
    type Data = Bytes;
    type Error = B::Error;

    fn poll_frame(
        self: Pin<&mut Self>,
        context: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
        let this = self.get_mut();
        if let Some(chunk) = this.chunks.pop_front() {
            if this.chunks.is_empty()
                && this.remaining.is_none()
                && let Some(on_end) = this.on_end.take()
            {
                on_end.finish();
            }
            return Poll::Ready(Some(Ok(Frame::data(chunk))));
        }
        let Some(remaining) = this.remaining.as_mut() else {
            if let Some(on_end) = this.on_end.take() {
                on_end.finish();
            }
            return Poll::Ready(None);
        };
        let polled = Pin::new(&mut *remaining).poll_frame(context);
        let done = matches!(polled, Poll::Ready(None | Some(Err(_)))) || remaining.is_end_stream();
        if done {
            this.remaining = None;
            if let Some(on_end) = this.on_end.take() {
                on_end.finish();
            }
        }
        polled
    }

    fn is_end_stream(&self) -> bool {
        self.chunks.is_empty() && self.remaining.is_none()
    }

    fn size_hint(&self) -> SizeHint {
        let buffered = self.chunks.iter().fold(0_u64, |total, chunk| {
            total.saturating_add(u64::try_from(chunk.len()).unwrap_or(u64::MAX))
        });
        let mut hint = SizeHint::new();
        match &self.remaining {
            Some(remaining) => {
                let inner = remaining.size_hint();
                hint.set_lower(buffered.saturating_add(inner.lower()));
                if let Some(upper) = inner.upper() {
                    hint.set_upper(buffered.saturating_add(upper));
                }
            }
            None => hint.set_exact(buffered),
        }
        hint
    }
}
