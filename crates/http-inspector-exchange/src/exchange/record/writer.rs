//! Write side of an exchange: the only way capture records progress.

use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime};

use super::{Exchange, ExchangeInner, ExchangeWriter, SendCompleteHandle, SendTiming, Settlement};
use crate::exchange::lock_recovering;
use crate::exchange::wakers::WakerSet;
use crate::exchange::{
    BodyPreview, CaptureSource, CapturedRequest, ClientConnection, Outcome, PhaseSpan, RecordId,
    SessionId, UpstreamConnection,
};

impl ExchangeWriter {
    /// Starts an in-flight exchange for a request that just arrived.
    #[must_use]
    pub fn start(
        id: RecordId,
        session: SessionId,
        source: CaptureSource,
        request: CapturedRequest,
    ) -> Self {
        Self {
            exchange: Exchange {
                inner: Arc::new(ExchangeInner {
                    id,
                    session,
                    source,
                    replay_of: OnceLock::new(),
                    connection: OnceLock::new(),
                    started_at: SystemTime::now(),
                    started: Instant::now(),
                    request,
                    connect: OnceLock::new(),
                    upstream_connection: Mutex::new(None),
                    send_timing: Arc::new(Mutex::new(SendTiming::default())),
                    settlement: OnceLock::new(),
                    settled_wakers: WakerSet::default(),
                }),
            },
        }
    }

    /// Returns the read handle that this writer updates.
    #[must_use]
    pub const fn exchange(&self) -> &Exchange {
        &self.exchange
    }

    /// Attaches the TCP connection and counts this exchange once.
    pub fn attach_connection(&self, connection: ClientConnection) {
        self.exchange.inner.connection.get_or_init(|| {
            connection.record_request();
            connection
        });
    }

    /// Links this exchange to the original record it replayed.
    pub fn set_replay_of(&self, original: RecordId) {
        let _already_set = self.exchange.inner.replay_of.set(original).is_err();
    }

    /// Attaches the request-body preview as the request is handed to the
    /// upstream connection, which starts the `send` phase.
    pub fn attach_request_body(&self, body: BodyPreview) {
        let inner = &self.exchange.inner;
        let mut timing = lock_recovering(&inner.send_timing);
        if timing.started.is_none() {
            timing.started = Some(Instant::now());
        }
        drop(timing);
        let _already_attached = inner.request.body.set(body).is_err();
    }

    /// Restarts the `send` phase when an idempotent request retries on a fresh
    /// connection after a stale pooled connection closed.
    ///
    /// Returns a [`SendCompleteHandle`] that marks when the retried request
    /// body finishes sending so `connect`, `send`, and `wait` remain sequential
    /// and never overlap.
    #[must_use]
    pub fn restart_send(&self) -> SendCompleteHandle {
        let inner = &self.exchange.inner;
        let mut timing = lock_recovering(&inner.send_timing);
        timing.started = Some(Instant::now());
        timing.ended_override = None;
        timing.awaiting_retry_end = true;
        drop(timing);
        SendCompleteHandle {
            send_timing: Arc::clone(&inner.send_timing),
            finished: false,
        }
    }

    /// Records how long the upstream connection took to establish from request
    /// arrival.
    pub fn record_connect(&self, duration: Duration) {
        let _already_recorded = self
            .exchange
            .inner
            .connect
            .set(PhaseSpan::new(Duration::ZERO, duration))
            .is_err();
    }

    /// Records an upstream connection phase that began at `connect_started`
    /// and lasted `duration`, such as a fresh dial triggered after a stale
    /// pooled connection failed.
    pub fn record_connect_at(&self, connect_started: Instant, duration: Duration) {
        let start = connect_started.saturating_duration_since(self.exchange.inner.started);
        let _already_recorded = self
            .exchange
            .inner
            .connect
            .set(PhaseSpan::new(start, duration))
            .is_err();
    }

    /// Records which upstream connection forwarded this exchange and whether
    /// it was reused from the connection pool.
    ///
    /// Calling this again before settlement updates the recorded connection,
    /// for example when an idempotent request retries on a fresh connection
    /// after a stale pooled connection closed.
    pub fn record_upstream_connection(&self, connection: UpstreamConnection) {
        *lock_recovering(&self.exchange.inner.upstream_connection) = Some(connection);
    }

    /// Moves the exchange out of [`Outcome::InFlight`]. Returns `false` and
    /// keeps the first outcome when the exchange had already settled.
    #[expect(
        clippy::must_use_candidate,
        reason = "most callers settle once and do not branch on whether an earlier outcome won"
    )]
    pub fn settle(&self, outcome: Outcome) -> bool {
        let inner = &self.exchange.inner;
        let settlement = Settlement {
            outcome,
            after: inner.started.elapsed(),
        };
        let settled = inner.settlement.set(settlement).is_ok();
        if settled {
            inner.settled_wakers.wake_all();
        }
        settled
    }
}
