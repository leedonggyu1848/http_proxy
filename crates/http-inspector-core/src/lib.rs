//! Runtime proxy core for HTTP Inspector: local HTTP/HTTPS interception,
//! request replay, and process attribution.
//!
//! This crate owns async networking (`tokio`, `hyper`, `rustls`) while
//! remaining free of any UI (`eframe`/`egui`) dependency.

#![forbid(unsafe_code)]

pub mod interception;
pub mod process;
pub mod replay;

/// Default loopback proxy listener port.
pub const DEFAULT_PORT: u16 = http_inspector_settings::port::DEFAULT_PORT.value();
