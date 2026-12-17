//! Session services that sit between the HTTP Inspector UI and the backend crates.
//!
//! The UI owns the services as plain values and polls them once per frame:
//! commands are `&mut self` methods, results are returned or read through
//! borrowing accessors, and nothing here is `async` or knows about a display.
//! Handles that start threads, sockets, or files stay private to this crate.
//! The UI reads captured exchanges through the [`exchange`] module.

use std::sync::Arc;

pub use http_inspector_analysis as analysis;
pub use http_inspector_content as content;
pub use http_inspector_interop as interop;

pub mod capture;
pub mod dash;
/// Captured exchange types and helpers used by app consumers.
///
/// The proxy owns the writers for exchanges, body previews, and tunnels.
///
/// ```compile_fail,E0432
/// use http_inspector_app::exchange::ExchangeWriter;
/// ```
///
/// ```compile_fail,E0432
/// use http_inspector_app::exchange::TunnelWriter;
/// ```
///
/// ```compile_fail,E0432
/// use http_inspector_app::exchange::BodyPreviewWriter;
/// ```
pub mod exchange {
    pub use http_inspector_exchange::{
        APP_NAME, AuthScheme, BodyLifecycle, BodyPreview, BodyRetention, BodySide, BodySnapshot,
        BodySource, ByteSize, CaptureSource, CapturedHeader, CapturedRequest, CapturedResponse,
        ClientConnection, ConnectionId, ExactByteSize, Exchange, FailureStage, FrameDirection,
        FrameKind, FrameSnapshot, HeaderPreview, ImageFormat, MediaType, MessageView, Outcome,
        PhaseSpan, ProcessAncestor, ProcessIdentity, ProcessInfo, ProcessLookupWriter,
        ProcessUnavailable, ReadBodyOutcome, RecordId, SendCompleteHandle, SessionId, Timing,
        TunnelPreview, TunnelSnapshot, TunnelState, UpstreamConnection, WebSocketFrame,
        credentials, http_semantics,
    };
    #[cfg(feature = "test-support")]
    pub use http_inspector_exchange::{
        ConnectExchangeBuilder, ExchangeBuilder, FixtureError, MAX_FRAMES, MemoryBodySource,
        ResponseFixture, body_preview_fixture,
    };

    /// Builds an upgraded `101 Switching Protocols` exchange with recorded
    /// WebSocket frames for view-model and UI tests.
    #[cfg(feature = "test-support")]
    #[must_use]
    pub fn websocket_exchange_fixture(
        target: &str,
        frames: impl IntoIterator<Item = WebSocketFrame>,
        parse_error: Option<&str>,
        closed: bool,
    ) -> Exchange {
        let tunnel = http_inspector_exchange::TunnelWriter::new();
        for frame in frames {
            tunnel.record_frame(frame);
        }
        if let Some(message) = parse_error {
            tunnel.record_frame_parse_error(message.to_owned());
        }
        if closed {
            tunnel.close();
        }
        let response_body = http_inspector_exchange::BodyPreviewWriter::new(0);
        let request = CapturedRequest::new(
            http::Method::GET,
            target.to_owned(),
            HeaderPreview::default(),
            Vec::new(),
        );
        let writer = http_inspector_exchange::ExchangeWriter::start(
            RecordId::next(),
            SessionId::next(),
            CaptureSource::HttpProxy,
            request,
        );
        let record = writer.exchange().clone();
        writer.settle(Outcome::Response(
            CapturedResponse::new(
                http::StatusCode::SWITCHING_PROTOCOLS,
                http::Version::HTTP_11,
                "Switching Protocols".to_owned(),
                HeaderPreview::default(),
                response_body.preview(),
            )
            .with_upgrade(tunnel.preview()),
        ));
        response_body.complete();
        record
    }

    /// Helpers for captured metadata and preview limits.
    ///
    /// ```compile_fail,E0432
    /// use http_inspector_app::exchange::capture::response_body_preview;
    /// ```
    pub mod capture {
        pub use http_inspector_exchange::capture::{
            BODY_PREVIEW_BYTES, ERROR_BYTES, IMAGE_PREVIEW_BUDGET_BYTES, IMAGE_PREVIEW_BYTES,
            bounded_text, capture_headers, captured_request, captured_response_head,
            is_previewable_image_media_type,
        };
    }
}
pub mod hls;
pub mod host;
pub mod media;
pub mod replay;
pub mod search;
pub mod session;
pub mod settings;
pub mod storage;
#[cfg(feature = "test-support")]
pub mod test_support;
pub mod trust;

/// Wakes the UI when background work has something to show.
pub type Wake = Arc<dyn Fn() + Send + Sync>;
