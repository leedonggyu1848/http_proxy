//! Observed phase spans and durations of an exchange.

use std::time::Duration;

#[cfg(doc)]
use crate::exchange::Outcome;

/// Observed start offset and duration of one phase relative to request start.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhaseSpan {
    start: Duration,
    duration: Duration,
}

impl PhaseSpan {
    /// Creates an observed phase span starting at `start` after request arrival.
    #[must_use]
    pub const fn new(start: Duration, duration: Duration) -> Self {
        Self { start, duration }
    }

    /// Returns when this phase started relative to request start.
    #[must_use]
    pub const fn start(&self) -> Duration {
        self.start
    }

    /// Returns how long this phase lasted.
    #[must_use]
    pub const fn duration(&self) -> Duration {
        self.duration
    }

    /// Returns when this phase ended relative to request start.
    #[must_use]
    pub const fn end(&self) -> Duration {
        self.start.saturating_add(self.duration)
    }
}

/// Observed durations and phase spans of an exchange. A phase the proxy did
/// not observe, or that has not finished yet, is `None`, never zero.
///
/// For a response the phases follow each other: `connect`, then `send`
/// until the client's request body was fully forwarded, then `wait` until
/// response headers arrived, then `receive` until the response body ended.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Timing {
    pub(super) connect: Option<PhaseSpan>,
    pub(super) send: Option<PhaseSpan>,
    pub(super) wait: Option<PhaseSpan>,
    pub(super) receive: Option<PhaseSpan>,
    pub(super) settled: Option<Duration>,
    pub(super) complete: Option<Duration>,
}

impl Timing {
    /// Returns the time spent resolving and connecting to the upstream
    /// server, including the TLS handshake for inspected HTTPS.
    #[must_use]
    pub const fn connect(&self) -> Option<Duration> {
        match self.connect {
            Some(span) => Some(span.duration),
            None => None,
        }
    }

    /// Returns the observed start offset and duration of the `connect` phase.
    #[must_use]
    pub const fn connect_span(&self) -> Option<PhaseSpan> {
        self.connect
    }

    /// Returns the time from handing the request to the upstream connection
    /// until the request body ended.
    #[must_use]
    pub const fn send(&self) -> Option<Duration> {
        match self.send {
            Some(span) => Some(span.duration),
            None => None,
        }
    }

    /// Returns the observed start offset and duration of the `send` phase.
    #[must_use]
    pub const fn send_span(&self) -> Option<PhaseSpan> {
        self.send
    }

    /// Returns the time from the end of the request body until response
    /// headers arrived (time to first byte). `None` when the server answered
    /// before the request body ended.
    #[must_use]
    pub const fn wait(&self) -> Option<Duration> {
        match self.wait {
            Some(span) => Some(span.duration),
            None => None,
        }
    }

    /// Returns the observed start offset and duration of the `wait` phase.
    #[must_use]
    pub const fn wait_span(&self) -> Option<PhaseSpan> {
        self.wait
    }

    /// Returns the time from response headers until the response body ended,
    /// whether it completed, was interrupted, or was cancelled.
    #[must_use]
    pub const fn receive(&self) -> Option<Duration> {
        match self.receive {
            Some(span) => Some(span.duration),
            None => None,
        }
    }

    /// Returns the observed start offset and duration of the `receive` phase.
    #[must_use]
    pub const fn receive_span(&self) -> Option<PhaseSpan> {
        self.receive
    }

    /// Returns the time from the request start until nothing more will be
    /// observed: the end of the response body for a response, or the
    /// settlement for every other outcome. `None` while a response body or
    /// the request is still in progress.
    #[must_use]
    pub const fn complete(&self) -> Option<Duration> {
        self.complete
    }

    /// Returns the time from the request start until the exchange left
    /// [`Outcome::InFlight`]; for a response, this is when its headers arrived.
    #[must_use]
    pub const fn settled(&self) -> Option<Duration> {
        self.settled
    }
}
