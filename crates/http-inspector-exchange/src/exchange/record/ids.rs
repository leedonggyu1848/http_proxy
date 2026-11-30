//! Identities of proxy sessions and upstream connections, and the capture
//! path that recorded an exchange.

use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_SESSION_ID: AtomicU64 = AtomicU64::new(1);
static NEXT_CONNECTION_ID: AtomicU64 = AtomicU64::new(1);

/// Identity of one upstream connection used to forward HTTP exchanges.
///
/// Exchanges that reuse the same pooled connection share one `ConnectionId`.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct ConnectionId(u64);

impl ConnectionId {
    /// Creates a connection identity with a specific numeric value for tests.
    #[cfg(any(test, feature = "test-support"))]
    #[must_use]
    pub const fn new(value: u64) -> Self {
        Self(value)
    }

    /// Allocates an identity no other upstream connection in this process has.
    #[must_use]
    pub fn next() -> Self {
        Self(NEXT_CONNECTION_ID.fetch_add(1, Ordering::Relaxed))
    }

    /// Returns the numeric connection identity used in logs and exports.
    #[must_use]
    pub const fn value(self) -> u64 {
        self.0
    }
}

/// Upstream connection metadata recorded for a forwarded exchange.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct UpstreamConnection {
    id: ConnectionId,
    reused: bool,
}

impl UpstreamConnection {
    /// Records a newly established upstream connection.
    #[must_use]
    pub const fn fresh(id: ConnectionId) -> Self {
        Self { id, reused: false }
    }

    /// Records an existing pooled upstream connection reused for this exchange.
    #[must_use]
    pub const fn reused(id: ConnectionId) -> Self {
        Self { id, reused: true }
    }

    /// Returns the identity of the upstream connection.
    #[must_use]
    pub const fn id(self) -> ConnectionId {
        self.id
    }

    /// Reports whether the exchange reused an existing pooled connection.
    #[must_use]
    pub const fn is_reused(self) -> bool {
        self.reused
    }
}

/// Identity of one proxy run. Records from different runs never share it.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct SessionId(u64);

impl SessionId {
    /// Allocates an identity no other proxy session in this process has.
    #[must_use]
    pub fn next() -> Self {
        Self(NEXT_SESSION_ID.fetch_add(1, Ordering::Relaxed))
    }

    /// Returns the numeric identity used in logs.
    #[must_use]
    pub const fn value(self) -> u64 {
        self.0
    }
}

/// Path through the proxy by which an exchange was captured.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CaptureSource {
    /// A plain `http://` request forwarded by the proxy.
    HttpProxy,
    /// A `CONNECT` request that the proxy relays or inspects.
    Connect,
    /// A request decrypted inside an inspected `CONNECT` session.
    InspectedHttps,
}
