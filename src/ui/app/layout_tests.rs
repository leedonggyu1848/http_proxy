//! Rendered-layout tests for the inspector app, grouped by screen area.
//! Child modules share fixtures through `support`.

// Test bodies refer to these as `super::...`; re-importing them here keeps
// those paths valid one module level down.
use super::{MapAction, MapSubView, RequestTable, capture, request_shortcuts_allowed};

// `#[cfg(test)]` is redundant here but lets `scripts/check-boundaries.py`,
// which only follows `#[cfg(test)] mod` declarations, see test code.
#[cfg(test)]
mod detail;
#[cfg(test)]
mod filter;
#[cfg(test)]
mod graph_legend;
#[cfg(test)]
mod layout;
#[cfg(test)]
mod map;
#[cfg(test)]
mod perf;
#[cfg(test)]
mod shell;
#[cfg(test)]
mod shortcuts;
#[cfg(test)]
mod support;
