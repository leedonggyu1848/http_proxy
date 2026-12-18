//! OS host integration for browser, inspection shell, and terminal sessions.

#![forbid(unsafe_code)]

pub mod launcher;
pub mod shell;
pub mod terminal;

/// Only a bound local listener can be handed to an inspected process.
const fn is_local_proxy(proxy: std::net::SocketAddr) -> bool {
    proxy.ip().is_loopback() && proxy.port() != 0
}
