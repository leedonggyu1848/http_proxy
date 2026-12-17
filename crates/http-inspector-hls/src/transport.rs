//! Narrow media-resource transport shared with other streaming formats.
//!
//! This exposes the HLS segment fetcher without captured request headers: each
//! request carries only `Host` and, while the redirect chain stays on the
//! approved HTTPS origin, the manual [`ManualCredentials`]. Redirect limits,
//! cross-origin credential removal, TLS verification, proxy self-connection
//! checks, and the decoded size bound are the same as for HLS segments.
//! Errors never contain the requested URL.

use std::fmt;
use std::io;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use tokio::sync::watch;

use super::fetch::{FetchError, FetchRequest, SegmentFetcher, fetch_segment_to_file};
use super::headers::SafeRequestHeaders;
use super::manual::ManualCredentials;
use super::url::HlsUrl;

pub use super::policy::DownloadPolicy;

/// Shared connection settings for fetching media resources. Cloning shares one
/// lazily built TLS connector.
#[derive(Clone)]
pub struct MediaFetcher {
    inner: SegmentFetcher,
}

impl fmt::Debug for MediaFetcher {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MediaFetcher").finish_non_exhaustive()
    }
}

impl MediaFetcher {
    /// Applies the job policy to the initial request and every redirect.
    #[must_use]
    pub fn with_policy(mut self, policy: DownloadPolicy) -> Self {
        self.inner.policy = policy;
        self
    }

    /// `additional_root` is an extra trusted upstream root certificate file;
    /// `proxy_addr` is the local proxy address that requests must not target.
    #[must_use]
    pub fn new(additional_root: Option<PathBuf>, proxy_addr: Option<SocketAddr>) -> Self {
        Self {
            inner: SegmentFetcher::new(additional_root, proxy_addr),
        }
    }
}

/// Why one media resource could not be fetched. Messages never contain URLs.
#[derive(Debug)]
pub enum TransportError {
    Cancelled,
    HttpStatus { status: u16 },
    TooManyRedirects,
    InvalidRedirect,
    Network(String),
    Decode(String),
    TlsSetup(String),
    Io(io::Error),
}

impl fmt::Display for TransportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cancelled => f.write_str("cancelled"),
            Self::HttpStatus { status } => write!(f, "HTTP {status}"),
            Self::TooManyRedirects => f.write_str("too many redirects"),
            Self::InvalidRedirect => f.write_str("invalid redirect"),
            Self::Network(detail) => write!(f, "network error: {detail}"),
            Self::Decode(detail) => write!(f, "decoding failed: {detail}"),
            Self::TlsSetup(detail) => write!(f, "TLS setup failed: {detail}"),
            Self::Io(error) => write!(f, "file write failed: {error}"),
        }
    }
}

impl std::error::Error for TransportError {}

impl From<FetchError> for TransportError {
    fn from(error: FetchError) -> Self {
        match error {
            FetchError::Cancelled => Self::Cancelled,
            FetchError::HttpStatus { status, .. } => Self::HttpStatus { status },
            FetchError::TooManyRedirects => Self::TooManyRedirects,
            // The detail may echo the rejected Location value.
            FetchError::InvalidRedirect(_) => Self::InvalidRedirect,
            FetchError::Network(detail) => Self::Network(detail),
            FetchError::Decode(detail) => Self::Decode(detail),
            FetchError::TlsSetup(detail) => Self::TlsSetup(detail),
            FetchError::Io(error) => Self::Io(error),
        }
    }
}

/// Fetches `url` with `GET` into `destination`, decoding `Content-Encoding`.
///
/// Only a `200` response is written. Returns the decoded byte count.
///
/// # Errors
///
/// Returns [`TransportError`] on cancellation, a non-`200` status, redirect
/// problems, network or TLS failure, decoding failure, or a file error.
pub async fn fetch_to_file(
    fetcher: &MediaFetcher,
    url: &HlsUrl,
    manual: Option<&ManualCredentials>,
    destination: &Path,
    cancel: &mut watch::Receiver<bool>,
    on_bytes: impl Fn(u64) + Send + Sync,
) -> Result<u64, TransportError> {
    let headers = SafeRequestHeaders::default();
    fetch_segment_to_file(
        &fetcher.inner,
        FetchRequest {
            url,
            headers: &headers,
            manual,
        },
        destination,
        cancel,
        on_bytes,
    )
    .await
    .map_err(TransportError::from)
}
