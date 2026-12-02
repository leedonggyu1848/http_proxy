//! Request head and connection timing shared by every kind of fixture.

use std::sync::OnceLock;
use std::time::Duration;

use http::{HeaderMap, Method, Version};

use crate::capture::captured_request;
use crate::exchange::{
    BodyLifecycle, BodyPreviewWriter, CaptureSource, ConnectionId, ExchangeWriter, RecordId,
    SessionId, UpstreamConnection,
};

/// Request head and connection timing shared by every kind of fixture.
#[derive(Clone, Debug)]
pub(super) struct RequestHead {
    source: CaptureSource,
    pub(super) method: Method,
    pub(super) version: Version,
    pub(super) target: String,
    pub(super) headers: HeaderMap,
    pub(super) session: Option<SessionId>,
    pub(super) connect: Option<Duration>,
    pub(super) upstream_connection: Option<UpstreamConnection>,
}

impl RequestHead {
    pub(super) fn new(source: CaptureSource, method: Method, target: String) -> Self {
        Self {
            source,
            method,
            version: Version::HTTP_11,
            target,
            headers: HeaderMap::new(),
            session: None,
            connect: None,
            upstream_connection: None,
        }
    }

    /// Publishes the exchange as the proxy does when the request arrives.
    pub(super) fn start(&self, replay_of: Option<RecordId>) -> ExchangeWriter {
        let writer = ExchangeWriter::start(
            RecordId::next(),
            self.session.unwrap_or_else(fixture_session),
            self.source,
            captured_request(&self.method, &self.target, &self.headers).with_version(self.version),
        );
        if let Some(original) = replay_of {
            writer.set_replay_of(original);
        }
        writer
    }

    /// Records the upstream connection for a forwarded HTTP/HTTPS exchange.
    /// Reused connections omit the `connect` timing phase.
    pub(super) fn connected_http(&self, writer: &ExchangeWriter) {
        let connection = self
            .upstream_connection
            .unwrap_or_else(|| UpstreamConnection::fresh(ConnectionId::next()));
        writer.record_upstream_connection(connection);
        if !connection.is_reused() {
            writer.record_connect(self.connect.unwrap_or_default());
        }
    }

    /// Records the upstream connection time for an opaque `CONNECT` tunnel.
    pub(super) fn connected_tunnel(&self, writer: &ExchangeWriter) {
        writer.record_connect(self.connect.unwrap_or_default());
    }
}

/// Session shared by fixtures that do not choose one, as if one proxy run
/// captured them all.
fn fixture_session() -> SessionId {
    static SESSION: OnceLock<SessionId> = OnceLock::new();
    *SESSION.get_or_init(SessionId::next)
}

/// Ends a body preview the way the forwarded stream ended.
pub(super) fn end_body(body: &BodyPreviewWriter, end: BodyLifecycle) {
    match end {
        BodyLifecycle::Streaming => {}
        BodyLifecycle::Complete => body.complete(),
        BodyLifecycle::Interrupted => body.interrupt(),
        BodyLifecycle::Cancelled => body.cancel(),
    }
}
