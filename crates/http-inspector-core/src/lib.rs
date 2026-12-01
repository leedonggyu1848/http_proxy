//! Runtime proxy core for HTTP Inspector: local HTTP/HTTPS interception,
//! request replay, browser launching, inspection shell environments and
//! terminal sessions.
//!
//! This crate owns async networking (`tokio`, `hyper`, `rustls`) and OS
//! integration while remaining free of any UI (`eframe`/`egui`) dependency.

#![forbid(unsafe_code)]

pub mod hls;
pub mod interception;
pub mod launcher;
pub mod process;
pub mod replay;
pub mod shell;
pub mod terminal;

/// Default loopback proxy listener port.
pub const DEFAULT_PORT: u16 = http_inspector_settings::port::DEFAULT_PORT.value();
