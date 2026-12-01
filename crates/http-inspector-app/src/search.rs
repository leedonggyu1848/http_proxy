//! Starts the request-search worker thread on behalf of the UI.

use std::io;

use crate::Wake;

pub use http_inspector_analysis::search::SearchWorker;

/// Starts the search thread; `wake` asks the UI to read new results.
///
/// # Errors
///
/// Returns the error from creating the thread.
pub fn spawn_worker(wake: Wake) -> io::Result<SearchWorker> {
    SearchWorker::spawn(move || wake())
}
