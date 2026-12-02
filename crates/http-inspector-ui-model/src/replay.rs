//! UI-framework-agnostic view models for the replay panel.

/// Maximum request body size (in bytes) decoded as editable UTF-8 text.
pub const EDITABLE_BODY_BYTES: usize = 256 * 1024;

pub mod body_view;
pub mod summary;
