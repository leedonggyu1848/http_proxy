//! Helpers shared by the core integration tests in `crates/http-inspector-core/tests/`.
//!
//! Each integration test is its own crate and declares this module as
//! `pub mod common;`. Because the module and its items are `pub`, a helper
//! that one test crate does not call is not reported as dead code there, and
//! no lint has to be silenced.

#[path = "../../../../tests/common/proxy.rs"]
mod proxy;

pub use proxy::{
    HEADER_LIMIT, TEST_TIMEOUT, TestError, TestResult, exchange_through, next_record, read_headers,
    read_headers_within, settled, settled_within, wait_for_body_end,
};
