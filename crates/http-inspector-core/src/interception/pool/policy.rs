//! Pure reuse policy: retry-body limit, idempotent-method check, keep-alive
//! eligibility of a response, and stale-connection error detection.

use std::error::Error as StdError;
use std::io;

use http::header::{CONNECTION, CONTENT_LENGTH, TRANSFER_ENCODING, UPGRADE};
use http::{HeaderMap, Method, StatusCode, Version};

/// Maximum request-body bytes buffered on the fly for retrying an idempotent
/// request when a reused idle connection was closed by the upstream server.
pub(in crate::interception) const MAX_RETRY_BODY_BYTES: usize = 64 * 1024;

/// Reports whether `method` is idempotent per RFC 9110 §9.2.2 and therefore
/// eligible for a single retry on a fresh connection when a reused idle
/// connection was closed by the upstream server.
pub(in crate::interception) const fn is_idempotent_method(method: &Method) -> bool {
    matches!(
        *method,
        Method::GET | Method::HEAD | Method::PUT | Method::DELETE | Method::OPTIONS | Method::TRACE
    )
}

/// Reports whether the upstream exchange permits keeping the HTTP/1 connection
/// persistent per RFC 9112 §6.3 and §9.3. Must be called before stripping
/// hop-by-hop headers from the response.
pub(in crate::interception) fn response_allows_keep_alive(
    request_method: &Method,
    request_version: Version,
    response_status: StatusCode,
    response_version: Version,
    response_headers: &HeaderMap,
) -> bool {
    // Requests are forwarded after stripping hop-by-hop headers, so HTTP/1.0
    // requests do not send `Connection: keep-alive` and cannot stay persistent.
    if request_version != Version::HTTP_11 {
        return false;
    }
    // Protocol upgrades leave HTTP/1.1 framing and must never return to the pool.
    if response_status == StatusCode::SWITCHING_PROTOCOLS || response_headers.contains_key(UPGRADE)
    {
        return false;
    }
    let mut saw_keep_alive = false;
    for value in response_headers.get_all(CONNECTION) {
        let Ok(text) = value.to_str() else {
            continue;
        };
        for token in text.split(',').map(str::trim) {
            if token.eq_ignore_ascii_case("close") || token.eq_ignore_ascii_case("upgrade") {
                return false;
            }
            if token.eq_ignore_ascii_case("keep-alive") {
                saw_keep_alive = true;
            }
        }
    }
    let version_ok = match response_version {
        Version::HTTP_11 => true,
        Version::HTTP_10 => saw_keep_alive,
        _ => false,
    };
    if !version_ok {
        return false;
    }
    // Responses that may carry a body require explicit framing (`Content-Length`
    // or `Transfer-Encoding`); otherwise EOF delimits the body.
    let bodiless = *request_method == Method::HEAD
        || response_status.is_informational()
        || matches!(
            response_status,
            StatusCode::NO_CONTENT | StatusCode::NOT_MODIFIED
        );
    bodiless
        || response_headers.contains_key(CONTENT_LENGTH)
        || response_headers.contains_key(TRANSFER_ENCODING)
}

/// Reports whether a `hyper::Error` on a reused pooled connection indicates
/// that the upstream server closed the idle connection before answering.
pub(in crate::interception) fn is_stale_connection_error(error: &hyper::Error) -> bool {
    if error.is_incomplete_message() || error.is_closed() || error.is_canceled() {
        return true;
    }
    let mut source = StdError::source(error);
    while let Some(err) = source {
        if let Some(io_err) = err.downcast_ref::<io::Error>() {
            return matches!(
                io_err.kind(),
                io::ErrorKind::ConnectionReset
                    | io::ErrorKind::ConnectionAborted
                    | io::ErrorKind::BrokenPipe
                    | io::ErrorKind::UnexpectedEof
                    | io::ErrorKind::NotConnected
            );
        }
        source = err.source();
    }
    false
}
