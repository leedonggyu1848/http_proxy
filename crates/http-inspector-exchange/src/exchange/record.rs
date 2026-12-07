//! One HTTP exchange, published when the request starts and settled once.

use std::future::poll_fn;
use std::sync::{Arc, Mutex, OnceLock};
use std::task::Poll;
use std::time::{Duration, Instant, SystemTime};

use super::lock_recovering;
use super::wakers::WakerSet;
use super::{
    BodyLifecycle, BodyPreview, BodySide, ClientConnection, HeaderPreview, MediaType, RecordId,
    TunnelState,
};

mod ids;
mod outcome;
mod request;
mod timing;
mod writer;

pub use ids::{CaptureSource, ConnectionId, SessionId, UpstreamConnection};
pub use outcome::Outcome;
pub use request::{CapturedRequest, CapturedResponse};
pub use timing::{PhaseSpan, Timing};

static IN_FLIGHT: Outcome = Outcome::InFlight;

#[derive(Debug)]
struct Settlement {
    outcome: Outcome,
    after: Duration,
}

#[derive(Clone, Copy, Debug, Default)]
struct SendTiming {
    started: Option<Instant>,
    ended_override: Option<Instant>,
    awaiting_retry_end: bool,
}

/// Handle returned by [`ExchangeWriter::restart_send`] to mark when a retried
/// request body finishes transmitting on the replacement connection.
#[derive(Debug)]
pub struct SendCompleteHandle {
    send_timing: Arc<Mutex<SendTiming>>,
    finished: bool,
}

impl SendCompleteHandle {
    /// Marks the retried request body transmission as ended now.
    pub fn finish(mut self) {
        self.mark_finished();
    }

    fn mark_finished(&mut self) {
        if self.finished {
            return;
        }
        self.finished = true;
        let mut timing = lock_recovering(&self.send_timing);
        if timing.awaiting_retry_end && timing.ended_override.is_none() {
            timing.ended_override = Some(Instant::now());
        }
    }
}

impl Drop for SendCompleteHandle {
    fn drop(&mut self) {
        self.mark_finished();
    }
}

#[derive(Debug)]
struct ExchangeInner {
    id: RecordId,
    session: SessionId,
    source: CaptureSource,
    replay_of: OnceLock<RecordId>,
    connection: OnceLock<ClientConnection>,
    started_at: SystemTime,
    started: Instant,
    request: CapturedRequest,
    connect: OnceLock<PhaseSpan>,
    upstream_connection: Mutex<Option<UpstreamConnection>>,
    send_timing: Arc<Mutex<SendTiming>>,
    settlement: OnceLock<Settlement>,
    settled_wakers: WakerSet,
}

/// One HTTP exchange observed by the proxy.
///
/// The engine publishes it when the request arrives and fills in the rest as
/// forwarding progresses, so a clone always shows the current state.
///
/// This is a read handle. Only the capture path that started the exchange
/// owns its writer, and a read handle cannot be turned into one, so code
/// that receives an `Exchange` can observe it but never change it:
///
/// ```
/// fn has_settled(exchange: &http_inspector_exchange::Exchange) -> bool {
///     !exchange.outcome().is_in_flight()
/// }
/// ```
///
/// ```compile_fail,E0599
/// fn cancel(exchange: &http_inspector_exchange::Exchange) {
///     exchange.settle(http_inspector_exchange::Outcome::Cancelled);
/// }
/// ```
#[derive(Clone, Debug)]
pub struct Exchange {
    inner: Arc<ExchangeInner>,
}

/// Borrowed body metadata for one HTTP message in an exchange.
///
/// A request always has a message, but its body preview can be absent when
/// forwarding never began. A response message exists only after response
/// headers arrive. The view does not snapshot body bytes.
#[derive(Clone, Copy, Debug)]
pub struct MessageView<'a> {
    body: Option<&'a BodyPreview>,
    headers: &'a HeaderPreview,
    media_type: Option<&'a MediaType>,
}

impl<'a> MessageView<'a> {
    /// Returns the body preview, if one was captured for this message.
    #[must_use]
    pub const fn body(&self) -> Option<&'a BodyPreview> {
        self.body
    }

    /// Returns the captured headers without copying them.
    #[must_use]
    pub const fn headers(&self) -> &'a HeaderPreview {
        self.headers
    }

    /// Returns the media type parsed from the first retained `Content-Type`.
    #[must_use]
    pub const fn media_type(&self) -> Option<&'a MediaType> {
        self.media_type
    }
}

/// Write side of one [`Exchange`], owned by the capture path that started it.
///
/// It is the only way to record progress on an exchange. It is neither
/// `Clone` nor obtainable from an [`Exchange`], so whoever starts a capture
/// decides who may change it.
#[derive(Debug)]
pub struct ExchangeWriter {
    exchange: Exchange,
}

impl Exchange {
    /// Returns the incoming client connection, when captured from a socket.
    #[must_use]
    pub fn connection(&self) -> Option<&ClientConnection> {
        self.inner.connection.get()
    }

    /// Returns the original record when this exchange was manually replayed.
    #[must_use]
    pub fn replay_of(&self) -> Option<RecordId> {
        self.inner.replay_of.get().copied()
    }

    /// Returns the stable exchange identity.
    #[must_use]
    pub fn id(&self) -> RecordId {
        self.inner.id
    }

    /// Returns the proxy run that captured this exchange.
    #[must_use]
    pub fn session(&self) -> SessionId {
        self.inner.session
    }

    /// Returns the path through the proxy that captured this exchange.
    #[must_use]
    pub fn source(&self) -> CaptureSource {
        self.inner.source
    }

    /// Returns the wall-clock time at which the request arrived.
    #[must_use]
    pub fn started_at(&self) -> SystemTime {
        self.inner.started_at
    }

    /// Returns the monotonic timestamp at which the request arrived.
    #[must_use]
    pub fn started(&self) -> Instant {
        self.inner.started
    }

    #[must_use]
    pub fn request(&self) -> &CapturedRequest {
        &self.inner.request
    }

    #[must_use]
    pub fn outcome(&self) -> &Outcome {
        self.inner
            .settlement
            .get()
            .map_or(&IN_FLIGHT, |settlement| &settlement.outcome)
    }

    /// Returns borrowed body metadata for the selected HTTP message.
    ///
    /// The request message is always present, even when its body preview is
    /// absent. The response message is absent until response headers arrive
    /// and for exchanges settled without an HTTP response.
    #[must_use]
    pub fn message(&self, side: BodySide) -> Option<MessageView<'_>> {
        match side {
            BodySide::Request => {
                let request = self.request();
                Some(MessageView {
                    body: request.body(),
                    headers: request.headers(),
                    media_type: request.media_type(),
                })
            }
            BodySide::Response => match self.outcome() {
                Outcome::Response(response) => Some(MessageView {
                    body: Some(response.body()),
                    headers: response.headers(),
                    media_type: response.media_type(),
                }),
                _ => None,
            },
        }
    }

    /// Reports whether the request, response body, or tunnel can still progress.
    #[must_use]
    pub fn is_live(&self) -> bool {
        match self.outcome() {
            Outcome::InFlight => true,
            Outcome::Response(response) => {
                response.body().lifecycle() == BodyLifecycle::Streaming
                    || response
                        .upgrade()
                        .is_some_and(|upgrade| upgrade.snapshot().state() == &TunnelState::Open)
            }
            Outcome::Tunnel(tunnel) => tunnel.snapshot().state() == &TunnelState::Open,
            Outcome::InspectionEstablished
            | Outcome::Failed { .. }
            | Outcome::Cancelled
            | Outcome::Incomplete => false,
        }
    }

    /// Returns response-body bytes or tunnel download bytes observed so far.
    #[must_use]
    pub fn received_bytes(&self) -> Option<u64> {
        match self.outcome() {
            Outcome::Response(response) => Some(response.upgrade().map_or_else(
                || response.body().observed_bytes(),
                |upgrade| upgrade.snapshot().upstream_to_client(),
            )),
            Outcome::Tunnel(tunnel) => Some(tunnel.snapshot().upstream_to_client()),
            Outcome::InFlight
            | Outcome::InspectionEstablished
            | Outcome::Failed { .. }
            | Outcome::Cancelled
            | Outcome::Incomplete => None,
        }
    }

    /// Returns the upstream connection used to forward this exchange, or
    /// `None` when forwarding never reached an upstream connection.
    #[must_use]
    pub fn upstream_connection(&self) -> Option<UpstreamConnection> {
        *lock_recovering(&self.inner.upstream_connection)
    }

    /// Returns the observed durations and phase spans so far.
    #[must_use]
    pub fn timing(&self) -> Timing {
        let since_start = |instant: Instant| instant.saturating_duration_since(self.inner.started);
        let settlement = self.inner.settlement.get();
        let settled = settlement.map(|settlement| settlement.after);
        let send_timing = *lock_recovering(&self.inner.send_timing);
        let send_started = send_timing.started.map(since_start);
        let request_ended = if send_timing.awaiting_retry_end {
            send_timing.ended_override.map(since_start)
        } else {
            self.request()
                .body()
                .and_then(BodyPreview::ended_at)
                .map(since_start)
        };
        let response = settlement.and_then(|settlement| match &settlement.outcome {
            Outcome::Response(response) => Some(response),
            _ => None,
        });
        let headers = response.and(settled);
        let response_ended = response
            .and_then(|response| response.body().ended_at())
            .map(since_start);
        let reused = self
            .upstream_connection()
            .is_some_and(UpstreamConnection::is_reused);
        Timing {
            connect: if reused {
                None
            } else {
                self.inner.connect.get().copied()
            },
            send: span_between(send_started, request_ended),
            wait: span_between(request_ended, headers),
            receive: span_between(headers, response_ended),
            settled,
            complete: if response.is_some() {
                response_ended
            } else {
                settled
            },
        }
    }

    /// Returns the time until the exchange settled, or the time since it
    /// started while it is in flight.
    #[must_use]
    pub fn elapsed(&self) -> Duration {
        self.timing()
            .settled()
            .unwrap_or_else(|| self.inner.started.elapsed())
    }

    /// Waits until the exchange leaves [`Outcome::InFlight`] and returns the result.
    pub async fn settled(&self) -> &Outcome {
        poll_fn(|cx| {
            let outcome = || {
                self.inner
                    .settlement
                    .get()
                    .map(|settlement| &settlement.outcome)
            };
            if let Some(outcome) = outcome() {
                return Poll::Ready(outcome);
            }
            self.inner.settled_wakers.register(cx.waker());
            // Checked again so a settlement between the check and the
            // registration still completes this wait.
            outcome().map_or(Poll::Pending, Poll::Ready)
        })
        .await
    }
}

/// Returns the observed span `[start, end]` when both were observed and `end`
/// is not earlier than `start`.
fn span_between(start: Option<Duration>, end: Option<Duration>) -> Option<PhaseSpan> {
    let start = start?;
    let duration = end?.checked_sub(start)?;
    Some(PhaseSpan::new(start, duration))
}

#[cfg(test)]
mod tests;
