//! Response head and body that an upstream server sends to a fixture.

use http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, Version};

#[cfg(doc)]
use super::ExchangeBuilder;
use super::{FixtureError, route::HttpRoute};
use crate::exchange::BodyLifecycle;

/// Response head and body that an upstream server sends to a fixture.
///
/// [`ExchangeBuilder::respond`] refuses a response the proxy cannot receive:
/// a version other than HTTP/1.x for plain HTTP or HTTP/1.x and HTTP/2 for
/// inspected HTTPS, a 1xx status other than `101`,
/// or a body on a response to `HEAD` or with status `101`, `204`, or `304`.
#[derive(Clone, Debug)]
#[must_use]
pub struct ResponseFixture {
    pub(super) status: StatusCode,
    pub(super) version: Version,
    pub(super) reason: Option<&'static str>,
    pub(super) headers: HeaderMap,
    pub(super) body: Vec<u8>,
    pub(super) end: BodyLifecycle,
}

impl ResponseFixture {
    /// Starts an HTTP/1.1 response with the canonical reason phrase, no
    /// headers, and an empty body that already ended.
    pub fn new(status: StatusCode) -> Self {
        Self {
            status,
            version: Version::HTTP_11,
            reason: None,
            headers: HeaderMap::new(),
            body: Vec::new(),
            end: BodyLifecycle::Complete,
        }
    }

    /// Sets the HTTP version the server answered with.
    pub const fn version(mut self, version: Version) -> Self {
        self.version = version;
        self
    }

    /// Sets a reason phrase other than the canonical one.
    pub const fn reason(mut self, reason: &'static str) -> Self {
        self.reason = Some(reason);
        self
    }

    /// Appends one response header as the server sent it.
    pub fn header(mut self, name: HeaderName, value: HeaderValue) -> Self {
        self.headers.append(name, value);
        self
    }

    /// Sends `body` as the response body, ending as `end`;
    /// [`BodyLifecycle::Streaming`] leaves it in progress.
    pub fn body(mut self, body: impl Into<Vec<u8>>, end: BodyLifecycle) -> Self {
        self.body = body.into();
        self.end = end;
        self
    }

    /// Checks that the proxy can receive this response to `method`.
    pub(super) fn check(&self, route: HttpRoute, method: &Method) -> Result<(), FixtureError> {
        if !route.allows_version(self.version) {
            return Err(FixtureError::Version(self.version));
        }
        if self.status.is_informational() && self.status != StatusCode::SWITCHING_PROTOCOLS {
            return Err(FixtureError::InformationalStatus(self.status));
        }
        let bodiless = *method == Method::HEAD
            || matches!(
                self.status,
                StatusCode::SWITCHING_PROTOCOLS | StatusCode::NO_CONTENT | StatusCode::NOT_MODIFIED
            );
        if bodiless && !self.body.is_empty() {
            return Err(FixtureError::UnexpectedBody {
                method: method.clone(),
                status: self.status,
            });
        }
        Ok(())
    }
}
