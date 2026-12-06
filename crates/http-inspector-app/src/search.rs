//! Starts the request-search worker thread on behalf of the UI.

use std::io;

use crate::Wake;

pub use http_inspector_analysis::search::SearchWorker;
pub use http_inspector_analysis::search::deep::{
    DeepChecked, DeepOutcome, DeepReport, DeepSearchWorker,
};

/// Starts the search thread; `wake` asks the UI to read new results.
///
/// # Errors
///
/// Returns the error from creating the thread.
pub fn spawn_worker(wake: Wake) -> io::Result<SearchWorker> {
    SearchWorker::spawn(move || wake())
}

/// Starts the separate full-body search thread; failure leaves deep search
/// unavailable. The caller must not fall back to reading bodies on the UI thread.
///
/// # Errors
///
/// Returns the error from creating the thread.
pub fn spawn_deep_worker(wake: Wake) -> io::Result<DeepSearchWorker> {
    DeepSearchWorker::spawn(move || wake())
}
