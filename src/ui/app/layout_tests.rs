//! Rendered-layout tests for the inspector app, grouped by screen area.
//! Child modules share fixtures through `support`.

// Test bodies refer to these as `super::...`; re-importing them here keeps
// those paths valid one module level down.
use super::{MapAction, MapSubView, RequestTable, capture, request_shortcuts_allowed};

mod detail;
mod filter;
mod graph_legend;
mod layout;
mod map;
mod perf;
mod shell;
mod shortcuts;
mod support;
