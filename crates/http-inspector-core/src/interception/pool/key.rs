//! Pool partition key: normalized upstream `(host, port)` plus the upstream TLS
//! verification fingerprint for inspected HTTPS.

use http::uri::Authority;

use http_inspector_trust::{Destination, UpstreamTlsKey};

/// Cache key partitioning pooled upstream HTTP/1 and HTTP/2 connections.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(in crate::interception) enum PoolKey {
    /// Plain HTTP upstream connection keyed by normalized `(host, port)`.
    Plain { host: String, port: u16 },
    /// Inspected HTTPS upstream connection keyed by normalized `(host, port)`
    /// and the upstream TLS verification fingerprint.
    Https {
        host: String,
        port: u16,
        tls: UpstreamTlsKey,
    },
}

impl PoolKey {
    pub(in crate::interception) fn plain(authority: &Authority, default_port: u16) -> Self {
        Self::Plain {
            host: normalize_host(authority.host()),
            port: authority.port_u16().unwrap_or(default_port),
        }
    }

    pub(in crate::interception) fn https(destination: &Destination, tls: UpstreamTlsKey) -> Self {
        Self::Https {
            host: normalize_host(destination.host()),
            port: destination.port(),
            tls,
        }
    }
}

fn normalize_host(host: &str) -> String {
    host.trim_start_matches('[')
        .trim_end_matches(']')
        .to_ascii_lowercase()
}
