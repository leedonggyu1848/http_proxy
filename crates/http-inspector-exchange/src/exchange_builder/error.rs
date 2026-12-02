//! Errors for fixture input that no proxy path could have recorded.

use http::{Method, StatusCode, Version};

#[cfg(doc)]
use super::ExchangeBuilder;
use crate::exchange::FailureStage;

/// Fixture input that no proxy path could have recorded.
#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub enum FixtureError {
    /// `CONNECT` given to an HTTP constructor. The proxy routes `CONNECT` to
    /// the tunnel path and rejects one inside an inspected session; build it
    /// with [`ExchangeBuilder::connect`].
    #[error("CONNECT requests are built with ExchangeBuilder::connect")]
    ConnectMethod,
    /// A failure stage that the proxy reports only on another path.
    #[error("the proxy never records a {stage} failure for {route}")]
    FailureStage {
        /// The refused stage.
        stage: FailureStage,
        /// The kind of record it was given for.
        route: &'static str,
    },
    /// A target the proxy could not have forwarded, or reconstructed.
    #[error("{route} need {expected}, not {target:?}")]
    Target {
        /// The kind of record.
        route: &'static str,
        /// What a forwarded target looks like on that path.
        expected: &'static str,
        /// The refused target.
        target: String,
    },
    /// Byte counts on a tunnel whose client upgrade failed; the relay starts
    /// counting only after the upgrade.
    #[error("a tunnel whose upgrade failed relayed no bytes")]
    BytesBeforeUpgrade,
    /// A client request version unsupported on the selected route.
    #[error("the proxy cannot capture a {0:?} request on this route")]
    RequestVersion(Version),
    /// An upstream response version unsupported on the selected route.
    #[error("the proxy cannot capture a {0:?} response on this route")]
    Version(Version),
    /// A 1xx status other than `101`, which the HTTP client consumes before
    /// the final response.
    #[error("{0} is never a final response")]
    InformationalStatus(StatusCode),
    /// A body on a response that cannot have one: to `HEAD`, or with status
    /// `101`, `204`, or `304`.
    #[error("a {status} response to {method} has no body")]
    UnexpectedBody {
        /// The request method.
        method: Method,
        /// The response status.
        status: StatusCode,
    },
}
