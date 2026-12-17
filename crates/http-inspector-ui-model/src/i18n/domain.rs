//! UI-boundary localization for domain enums, errors, and notices from `crates/*`.
//!
//! Domain crates intentionally stay language-independent. Every domain type
//! displayed in the UI is translated exhaustively here so new enum variants
//! produce compiler errors until localized for every [`Language`](super::Language).

mod content;
mod dash;
mod diagnostics;
mod hls;
mod labels;
mod proxy;
mod replay;

pub use content::*;
pub use dash::*;
pub use diagnostics::*;
pub use hls::*;
pub use labels::*;
pub use proxy::*;
pub use replay::*;

#[cfg(test)]
mod tests;
