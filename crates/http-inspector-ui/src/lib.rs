#[expect(
    clippy::redundant_pub_crate,
    reason = "cross-screen items in a private module; `pub` triggers `unreachable_pub`"
)]
mod app;
#[expect(
    clippy::redundant_pub_crate,
    reason = "cross-screen items in a private module; `pub` triggers `unreachable_pub`"
)]
mod detail;
#[expect(
    clippy::redundant_pub_crate,
    reason = "cross-screen items in a private module; `pub` triggers `unreachable_pub`"
)]
mod dialogs;
#[expect(
    clippy::redundant_pub_crate,
    reason = "cross-screen items in a private module; `pub` triggers `unreachable_pub`"
)]
mod i18n;
#[expect(
    clippy::redundant_pub_crate,
    reason = "cross-screen items in a private module; `pub` triggers `unreachable_pub`"
)]
mod map;
#[expect(
    clippy::redundant_pub_crate,
    reason = "cross-screen items in a private module; `pub` triggers `unreachable_pub`"
)]
mod requests;
#[expect(
    clippy::redundant_pub_crate,
    reason = "cross-screen items in a private module; `pub` triggers `unreachable_pub`"
)]
mod style;
#[expect(
    clippy::redundant_pub_crate,
    reason = "cross-screen items in a private module; `pub` triggers `unreachable_pub`"
)]
mod terminal;
#[expect(
    clippy::redundant_pub_crate,
    reason = "cross-screen items in a private module; `pub` triggers `unreachable_pub`"
)]
mod timing;
#[expect(
    clippy::redundant_pub_crate,
    reason = "cross-screen items in a private module; `pub` triggers `unreachable_pub`"
)]
mod workbench;

use std::fmt;

/// Failure to start or run the desktop window.
///
/// Wraps the windowing library's error so callers do not depend on it.
pub struct Error(eframe::Error);

impl fmt::Debug for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self.0, f)
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0, f)
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.0)
    }
}

/// Opens the desktop app and returns when its window closes.
pub fn run() -> Result<(), Error> {
    app::main().map_err(Error)
}
#[cfg(test)]
use app::request_shortcuts_allowed;
use app::{AppAction, InspectorApp};
