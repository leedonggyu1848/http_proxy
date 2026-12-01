//! Session services that sit between the HTTP Inspector UI and the backend crates.
//!
//! The UI owns the services as plain values and polls them once per frame:
//! commands are `&mut self` methods, results are returned or read through
//! borrowing accessors, and nothing here is `async` or knows about a display.
//! Handles that start threads, sockets, or files stay private to this crate,
//! while the pure crates are re-exported whole so the UI has one entry point.

use std::sync::Arc;

pub use http_inspector_analysis as analysis;
pub use http_inspector_content as content;
pub use http_inspector_exchange as exchange;
pub use http_inspector_interop as interop;

pub mod capture;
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
