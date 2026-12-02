//! Upstream HTTP/1.1 and HTTP/2 connection pool shared by plain HTTP and inspected HTTPS
//! forwarding paths.
//!
//! Connections are partitioned by [`PoolKey`]: normalized `(host, port)` for
//! plain HTTP, and `(host, port, UpstreamTlsKey)` for inspected HTTPS so
//! distinct `CONNECT` destinations and TLS trust configurations never share
//! sockets. Idle HTTP/1 connections are bounded per key; HTTP/2 streams share
//! one connection per key. Idle connections are evicted lazily on access and
//! proactively by a background reaper, and closed deterministically on proxy
//! shutdown.

mod connection;
mod key;
mod policy;
mod replay;
mod store;

pub(super) use connection::{PoolReturnBody, PooledConnection};
pub(super) use key::PoolKey;
pub(super) use policy::{
    MAX_RETRY_BODY_BYTES, is_idempotent_method, is_stale_connection_error,
    response_allows_keep_alive,
};
pub(super) use replay::{RetryBodyHandle, replayable_body};
pub(super) use store::UpstreamPool;

#[cfg(test)]
mod tests;
