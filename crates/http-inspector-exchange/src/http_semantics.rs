//! HTTP field rules, request-target boundaries, and URL-encoded pair syntax.

mod hop_by_hop;
mod sensitive;
pub mod urlencoded;

pub use hop_by_hop::{
    captured_end_to_end_header_names, is_websocket_upgrade, remove_hop_by_hop_headers,
    remove_hop_by_hop_headers_keeping_websocket_upgrade,
};
pub use sensitive::{
    REDACTED_VALUE, is_sensitive_header, is_sensitive_request_header, redacted_value,
};
