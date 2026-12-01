//! UI-boundary localization for domain enums, errors, and notices from `crates/*`.
//!
//! Domain crates intentionally stay language-independent. Every domain type
//! displayed in the UI is translated exhaustively here so new enum variants
//! produce compiler errors until localized for every [`Language`](super::Language).

mod content;
mod diagnostics;
mod hls;
mod labels;
mod proxy;
mod replay;

pub(crate) use content::*;
pub(crate) use diagnostics::*;
pub(crate) use hls::*;
pub(crate) use labels::*;
pub(crate) use proxy::*;
pub(crate) use replay::*;

#[cfg(test)]
mod tests;
