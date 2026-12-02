//! Captured exchanges for tests, built without running a proxy.
//!
//! Compiled only with the `test-support` feature, which release builds leave
//! off. The builder records each state through the same exchange, body, and
//! tunnel writers and the same header, target, and preview rules as the
//! capture path, so it cannot produce a record the proxy would never
//! produce: sensitive header values are redacted, long text is bounded, and
//! response bodies keep the same preview limits. Inputs that no proxy path
//! could have recorded, such as a failure stage another path reports or an
//! HTTP/2 on the plain HTTP route, are refused with a [`FixtureError`].

use std::time::Duration;

use http::{HeaderName, HeaderValue, Method, Version};

use crate::capture::{
    BODY_PREVIEW_BYTES, ERROR_BYTES, bounded_text, captured_response_head, response_body_preview,
};
use crate::exchange::{
    BodyLifecycle, BodyPreview, BodyPreviewWriter, CaptureSource, ConnectionId, Exchange,
    ExchangeWriter, FailureStage, Outcome, RecordId, SessionId, UpstreamConnection,
};

mod connect;
mod error;
mod head;
mod response;
mod route;

pub use connect::ConnectExchangeBuilder;
pub use error::FixtureError;
pub use response::ResponseFixture;

use head::{RequestHead, end_body};
use route::HttpRoute;

/// Records `bytes` and returns the read handle for a test fixture.
/// An absent preview limit simulates a busy preview that omits retained bytes.
#[must_use]
pub fn body_preview_fixture(bytes: &[u8], limit: Option<usize>, end: BodyLifecycle) -> BodyPreview {
    let writer = BodyPreviewWriter::new(limit.unwrap_or_default());
    let preview = writer.preview();
    match limit {
        Some(_) => writer.observe(bytes),
        None => preview.with_locked_prefix_for_test(|| writer.observe(bytes)),
    }
    end_body(&writer, end);
    preview
}

/// Builds an HTTP exchange, from a plain proxy request or one decrypted
/// inside an inspected `CONNECT` session, in any state the proxy records.
///
/// Use [`ExchangeBuilder::connect`] for a `CONNECT` request itself; the
/// HTTP constructors refuse that method, as the proxy always routes it to
/// its own path.
///
/// Each final method returns [`FixtureError`] for input that the chosen
/// path could not have recorded.
///
/// ```
/// use http_inspector_exchange::{
///     BodyLifecycle, ExchangeBuilder, FailureStage, FixtureError, ResponseFixture,
/// };
///
/// # fn main() -> Result<(), FixtureError> {
/// let exchange = ExchangeBuilder::http(http::Method::GET, "http://example.test/")?
///     .respond(ResponseFixture::new(http::StatusCode::OK).body("hello", BodyLifecycle::Complete))?;
/// assert!(!exchange.is_live());
/// assert!(ExchangeBuilder::http(http::Method::CONNECT, "example.test:443").is_err());
/// let tunnel_stage = ExchangeBuilder::http(http::Method::GET, "http://example.test/")?
///     .fail(FailureStage::Tunnel, "reset");
/// assert!(tunnel_stage.is_err());
/// # Ok(())
/// # }
/// ```
#[derive(Clone, Debug)]
#[must_use]
pub struct ExchangeBuilder {
    route: HttpRoute,
    head: RequestHead,
    replay_of: Option<RecordId>,
    request_body: Option<(Vec<u8>, BodyLifecycle)>,
}

impl ExchangeBuilder {
    /// Starts a plain request forwarded by the proxy. `target` is the
    /// request target the client sent; any target may arrive, but only an
    /// absolute `http://` URL gets past the `Request` stage.
    ///
    /// # Errors
    ///
    /// Returns [`FixtureError::ConnectMethod`] for `CONNECT`, which the proxy
    /// never forwards as a plain request; use [`ExchangeBuilder::connect`].
    pub fn http(method: Method, target: impl Into<String>) -> Result<Self, FixtureError> {
        Self::with_route(HttpRoute::Plain, method, target.into())
    }

    /// Starts a request decrypted inside an inspected `CONNECT` session.
    /// `target` is the absolute `https://` URL the proxy reconstructed.
    ///
    /// # Errors
    ///
    /// Returns [`FixtureError::ConnectMethod`] for `CONNECT`, which the proxy
    /// rejects inside an inspected session before capturing it, and
    /// [`FixtureError::Target`] for a target that is not an absolute
    /// `https://` URL, which the proxy never reconstructs.
    pub fn inspected_https(
        method: Method,
        target: impl Into<String>,
    ) -> Result<Self, FixtureError> {
        let target = target.into();
        HttpRoute::Inspected.check_target(&target)?;
        Self::with_route(HttpRoute::Inspected, method, target)
    }

    /// Starts a `CONNECT` request for `authority`, such as `example.test:443`.
    pub fn connect(authority: impl Into<String>) -> ConnectExchangeBuilder {
        ConnectExchangeBuilder {
            head: RequestHead::new(CaptureSource::Connect, Method::CONNECT, authority.into()),
        }
    }

    fn with_route(route: HttpRoute, method: Method, target: String) -> Result<Self, FixtureError> {
        if method == Method::CONNECT {
            return Err(FixtureError::ConnectMethod);
        }
        Ok(Self {
            route,
            head: RequestHead::new(route.source(), method, target),
            replay_of: None,
            request_body: None,
        })
    }

    /// Assigns the exchange to `session` instead of the shared fixture session.
    pub const fn session(mut self, session: SessionId) -> Self {
        self.head.session = Some(session);
        self
    }

    /// Appends one request header as the client sent it.
    pub fn header(mut self, name: HeaderName, value: HeaderValue) -> Self {
        self.head.headers.append(name, value);
        self
    }

    /// Sets the HTTP version sent by the client. HTTP/2 is valid only for
    /// inspected HTTPS; plain HTTP fixtures accept HTTP/1.x requests.
    pub const fn request_version(mut self, version: Version) -> Self {
        self.head.version = version;
        self
    }

    /// Sets how long connecting to the upstream server took. As in the
    /// proxy, it is recorded only once the request is forwarded over a fresh
    /// connection (a response, a `Response` or `ResponseTimeout` failure, or
    /// any state with a request body); forwarded fixtures without one record
    /// zero, and every other state, such as a `Connect` failure or a reused
    /// connection, has no connect time.
    pub const fn connect_time(mut self, duration: Duration) -> Self {
        self.head.connect = Some(duration);
        self
    }

    /// Marks the exchange as having reused an existing pooled upstream
    /// connection. Reused exchanges have no `connect` timing phase.
    pub const fn reused_connection(mut self, id: ConnectionId) -> Self {
        self.head.upstream_connection = Some(UpstreamConnection::reused(id));
        self
    }

    /// Sets the upstream connection metadata recorded once forwarding begins.
    pub const fn upstream_connection(mut self, connection: UpstreamConnection) -> Self {
        self.head.upstream_connection = Some(connection);
        self
    }

    /// Sends `body` as the request body, ending as `end`. Setting a body
    /// means the proxy began forwarding the request, so the body is attached
    /// for every state except failures before forwarding (`Request`,
    /// `Connect`, `ConnectTimeout`, and `UpstreamTls`), and the target must
    /// then be one the proxy forwards.
    pub fn request_body(mut self, body: impl Into<Vec<u8>>, end: BodyLifecycle) -> Self {
        self.request_body = Some((body.into(), end));
        self
    }

    /// Marks the exchange as a manual replay of `original`.
    pub const fn replay_of(mut self, original: RecordId) -> Self {
        self.replay_of = Some(original);
        self
    }

    /// Returns an exchange still waiting for response headers.
    ///
    /// # Errors
    ///
    /// Returns [`FixtureError::Target`] when a request body was set for a
    /// target the proxy does not forward.
    pub fn in_flight(self) -> Result<Exchange, FixtureError> {
        Ok(self.start()?.exchange().clone())
    }

    /// Returns an exchange whose response headers arrived, with the response
    /// body observed as `response` describes.
    ///
    /// # Errors
    ///
    /// Returns [`FixtureError`] for a target the proxy does not forward or a
    /// response it cannot receive (see [`ResponseFixture`]).
    pub fn respond(self, response: ResponseFixture) -> Result<Exchange, FixtureError> {
        response.check(self.route, &self.head.method)?;
        let ResponseFixture {
            status,
            version,
            reason,
            headers,
            body: body_bytes,
            end,
        } = response;
        let writer = self.forward()?;
        let body = response_body_preview(&headers);
        writer.settle(Outcome::Response(captured_response_head(
            status,
            version,
            reason.map(str::as_bytes),
            &headers,
            body.preview(),
        )));
        body.observe(&body_bytes);
        end_body(&body, end);
        Ok(writer.exchange().clone())
    }

    /// Returns an exchange that failed at `stage` before response headers
    /// arrived.
    ///
    /// # Errors
    ///
    /// Returns [`FixtureError::FailureStage`] for a stage this path never
    /// reports (`Upgrade`, `ClientTls`, `Tunnel`, and `UpstreamTls` on plain
    /// HTTP), and [`FixtureError::Target`] for a stage past `Request` with a
    /// target the proxy does not forward.
    pub fn fail(self, stage: FailureStage, message: &str) -> Result<Exchange, FixtureError> {
        self.check_request_version()?;
        if !self.route.reports(stage) {
            return Err(FixtureError::FailureStage {
                stage,
                route: self.route.name(),
            });
        }
        let writer = match stage {
            FailureStage::Response | FailureStage::ResponseTimeout => self.forward()?,
            FailureStage::Request => self.head.start(self.replay_of),
            _ => {
                self.route.check_target(&self.head.target)?;
                self.head.start(self.replay_of)
            }
        };
        writer.settle(Outcome::Failed {
            stage,
            message: bounded_text(message, ERROR_BYTES),
        });
        Ok(writer.exchange().clone())
    }

    /// Returns an exchange whose client went away before it settled.
    ///
    /// # Errors
    ///
    /// As [`ExchangeBuilder::in_flight`].
    pub fn cancel(self) -> Result<Exchange, FixtureError> {
        self.settle(Outcome::Cancelled)
    }

    /// Returns an exchange cut short because the proxy stopped.
    ///
    /// # Errors
    ///
    /// As [`ExchangeBuilder::in_flight`].
    pub fn stop(self) -> Result<Exchange, FixtureError> {
        self.settle(Outcome::Incomplete)
    }

    fn settle(self, outcome: Outcome) -> Result<Exchange, FixtureError> {
        let writer = self.start()?;
        writer.settle(outcome);
        Ok(writer.exchange().clone())
    }

    /// Publishes the exchange and, when a request body was set, forwards it.
    fn start(self) -> Result<ExchangeWriter, FixtureError> {
        self.check_request_version()?;
        if self.request_body.is_some() {
            self.forward()
        } else {
            Ok(self.head.start(self.replay_of))
        }
    }

    /// Publishes the exchange and forwards the request as the proxy does:
    /// connect, then attach the request body and stream it. A request with
    /// no body set is forwarded with an empty one.
    fn forward(self) -> Result<ExchangeWriter, FixtureError> {
        self.check_request_version()?;
        self.route.check_target(&self.head.target)?;
        let writer = self.head.start(self.replay_of);
        self.head.connected_http(&writer);
        let (bytes, end) = self
            .request_body
            .unwrap_or((Vec::new(), BodyLifecycle::Complete));
        let body = BodyPreviewWriter::new(BODY_PREVIEW_BYTES);
        writer.attach_request_body(body.preview());
        body.observe(&bytes);
        end_body(&body, end);
        Ok(writer)
    }

    const fn check_request_version(&self) -> Result<(), FixtureError> {
        if self.route.allows_version(self.head.version) {
            Ok(())
        } else {
            Err(FixtureError::RequestVersion(self.head.version))
        }
    }
}

#[cfg(test)]
mod tests;
