//! Rendered-layout tests for the inspector app, grouped by screen area.
//! Child modules share fixtures through `support`.

// Test bodies refer to these as `super::...`; re-importing them here keeps
// those paths valid one module level down.
use super::{MapAction, MapSubView, RequestTable, request_shortcuts_allowed};

#[expect(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "render tests serve requests from a loopback HTTP fixture"
)]
mod detail;
mod detail_header;
mod empty_state;
mod filter;
mod graph_legend;
mod graph_show_in_tree;
#[expect(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "render and performance tests use loopback HTTP and read process memory usage"
)]
mod hex;
mod layout;
#[expect(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "the test uses a Tokio runtime to wait for the analysis pipeline with a timeout"
)]
mod map;
mod map_detail_summary;
#[expect(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "render tests wait on the async endpoint analysis pipeline with a timeout"
)]
mod map_endpoint_doc;
#[expect(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "render tests wait on the async endpoint analysis pipeline with a timeout"
)]
mod map_endpoints;
mod map_host_filter;
mod map_multi_detail;
mod menu_stays_open;
mod perf;
mod shell;
mod shortcuts;
mod stacked_requests;
mod support;
mod timeline;
