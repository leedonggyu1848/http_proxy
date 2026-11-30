//! Body sources and helpers other modules reuse: safe file names, unique
//! persistence, `206` range lookup, and reading one complete captured body.

use std::io;
use std::path::{Path, PathBuf};

use http_inspector_exchange::{
    BodyLifecycle, BodySide, BodySource, Exchange, Outcome, ReadBodyOutcome,
};

use super::export::{self, decode_complete_bytes};
use super::file_name;
use super::{BodyStore, ContentRange, SaveBody, SaveFormat};

/// Reduces an untrusted file name candidate to one safe path component.
pub(crate) fn sanitize_file_name(name: &str) -> Option<String> {
    file_name::sanitize(name)
}

/// Persists `file` into `directory` under `name`, or a numbered variant when
/// `name` already exists, without overwriting existing files.
pub(crate) fn persist_unique_file(
    file: tempfile::NamedTempFile,
    directory: &Path,
    name: &str,
) -> io::Result<PathBuf> {
    export::persist_unique(file, directory, name, 0).map(|(path, _)| path)
}

/// Returns the byte range of a captured `206` response, if one is present.
#[must_use]
pub fn response_range(record: &Exchange) -> Option<ContentRange> {
    SaveBody::new(
        record,
        BodySide::Response,
        SaveFormat::AsReceived,
        PathBuf::new(),
    )?
    .content_range()
}

/// Reads complete bodies from the in-memory preview only, for sessions
/// without a body store.
///
/// A body whose preview kept only a prefix is reported as
/// [`ReadBodyOutcome::Incomplete`].
#[derive(Clone, Copy, Debug, Default)]
pub struct PreviewBodies;

impl BodySource for PreviewBodies {
    fn read(&self, record: &Exchange, side: BodySide, max_decoded_bytes: usize) -> ReadBodyOutcome {
        read_captured_body(record, side, None, max_decoded_bytes)
    }
}

/// Reads from the in-memory preview when it kept every byte, and otherwise
/// from the stored file.
impl BodySource for BodyStore {
    fn read(&self, record: &Exchange, side: BodySide, max_decoded_bytes: usize) -> ReadBodyOutcome {
        read_captured_body(record, side, Some(self), max_decoded_bytes)
    }
}

/// Reads one complete body of a finished exchange, decoded and bounded by
/// `max_decoded_bytes`.
///
/// The in-memory preview is used when it kept every byte; otherwise the
/// body is read from `store`. Reading from the store waits for its writer
/// and reads a file, so call this only from a background thread.
fn read_captured_body(
    exchange: &Exchange,
    side: BodySide,
    store: Option<&BodyStore>,
    max_decoded_bytes: usize,
) -> ReadBodyOutcome {
    let (preview, headers) = match (side, exchange.outcome()) {
        (BodySide::Request, _) => (exchange.request().body(), exchange.request().headers()),
        (BodySide::Response, Outcome::Response(response)) => {
            (Some(response.body()), response.headers())
        }
        (BodySide::Response, _) => return ReadBodyOutcome::NotFound,
    };
    let Some(preview) = preview else {
        return ReadBodyOutcome::Complete(Vec::new());
    };
    if preview.lifecycle() != BodyLifecycle::Complete {
        return ReadBodyOutcome::Incomplete;
    }
    let encodings: Vec<String> = headers.get("content-encoding").map(str::to_owned).collect();
    if let Some(snapshot) = preview.snapshot()
        && snapshot.is_complete()
    {
        if snapshot.bytes().is_empty() {
            return ReadBodyOutcome::Complete(Vec::new());
        }
        return decode_complete_bytes(snapshot.bytes(), &encodings, max_decoded_bytes);
    }
    store.map_or(ReadBodyOutcome::Incomplete, |store| {
        store.read_complete_decoded(exchange.id(), side, &encodings, max_decoded_bytes)
    })
}
