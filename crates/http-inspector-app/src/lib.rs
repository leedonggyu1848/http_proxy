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
        ClientConnection, ConnectionId, ExactByteSize, Exchange, FailureStage, HeaderPreview,
        ImageFormat, MediaType, Outcome, PhaseSpan, ProcessAncestor, ProcessIdentity, ProcessInfo,
        ProcessLookupWriter, ProcessUnavailable, ReadBodyOutcome, RecordId, SendCompleteHandle,
        SessionId, Timing, TunnelPreview, TunnelSnapshot, TunnelState, UpstreamConnection,
        http_semantics,
    };
    #[cfg(feature = "test-support")]
    pub use http_inspector_exchange::{
        ConnectExchangeBuilder, ExchangeBuilder, FixtureError, MemoryBodySource, ResponseFixture,
        body_preview_fixture,
    };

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
pub mod fonts;
pub mod hls;
pub mod host;
pub mod replay;
pub mod search;
pub mod session;
pub mod settings;
pub mod storage;
pub mod task;
#[cfg(feature = "test-support")]
pub mod test_support;
pub mod trust;

/// Wakes the UI when background work has something to show.
pub type Wake = Arc<dyn Fn() + Send + Sync>;
