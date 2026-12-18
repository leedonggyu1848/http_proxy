//! Body sources and helpers other modules reuse: safe file names, unique
//! persistence, `206` range lookup, and reading one complete captured body.

use std::io;
use std::path::{Path, PathBuf};

use http_inspector_exchange::{
    BodyLifecycle, BodySide, BodySnapshot, BodySource, Exchange, ReadBodyOutcome,
};

use super::export::{self, decode_bytes_for_view, decode_complete_bytes};
use super::file_name;
use super::{BodyStore, ContentRange, SaveBody, SaveFormat, ViewCoverage, ViewRead};

/// Reduces an untrusted file name candidate to one safe path component.
#[must_use]
pub fn sanitize_file_name(name: &str) -> Option<String> {
    file_name::sanitize(name)
}

/// Persists `file` into `directory` under `name`, or a numbered variant when
/// `name` already exists, without overwriting existing files.
pub fn persist_unique_file(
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

impl PreviewBodies {
    /// Streams a complete preview through the same encoding stack as disk exports.
    /// Discard the output on error, including when the decoded limit is exceeded.
    pub fn copy_complete_decoded_to(
        snapshot: &BodySnapshot,
        encodings: &[String],
        limit: u64,
        output: &mut impl io::Write,
    ) -> io::Result<u64> {
        if !snapshot.is_complete() {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        let decode = export::storage_encodings(encodings)?;
        let mut reader = decode.probe_reader(snapshot.bytes(), limit)?;
        let written = io::copy(&mut reader, output)?;
        if written > limit {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(written)
    }

    /// Reads one body for display from the in-memory preview only.
    #[must_use]
    pub fn read_for_view(
        &self,
        record: &Exchange,
        side: BodySide,
        format: SaveFormat,
        max_bytes: usize,
    ) -> ViewRead {
        read_captured_for_view(record, side, None, format, max_bytes)
    }
}

impl BodySource for PreviewBodies {
    fn read(&self, record: &Exchange, side: BodySide, max_decoded_bytes: usize) -> ReadBodyOutcome {
        read_captured_body(record, side, None, max_decoded_bytes)
    }
}

impl BodyStore {
    /// Reads one body of an exchange for display, using the in-memory preview
    /// when it already holds the complete body and falling back to the stored
    /// file otherwise.
    ///
    /// Call only from a background thread: falling back to the store waits for
    /// the writer barrier and reads from disk.
    #[must_use]
    pub fn read_exchange_for_view(
        &self,
        record: &Exchange,
        side: BodySide,
        format: SaveFormat,
        max_bytes: usize,
    ) -> ViewRead {
        read_captured_for_view(record, side, Some(self), format, max_bytes)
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
#[must_use]
pub fn read_captured_body(
    exchange: &Exchange,
    side: BodySide,
    store: Option<&BodyStore>,
    max_decoded_bytes: usize,
) -> ReadBodyOutcome {
    let Some(message) = exchange.message(side) else {
        return ReadBodyOutcome::NotFound;
    };
    let Some(preview) = message.body() else {
        return ReadBodyOutcome::Complete(Vec::new());
    };
    if preview.lifecycle() != BodyLifecycle::Complete {
        return ReadBodyOutcome::Incomplete;
    }
    let encodings: Vec<String> = message
        .headers()
        .content_encoding_values()
        .map(str::to_owned)
        .collect();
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

/// Returns a bounded prefix with its coverage, even for incomplete bodies.
/// A disk fallback can block on the writer and must run off the UI thread.
#[must_use]
pub fn read_captured_for_view(
    exchange: &Exchange,
    side: BodySide,
    store: Option<&BodyStore>,
    format: SaveFormat,
    max_bytes: usize,
) -> ViewRead {
    let Some(message) = exchange.message(side) else {
        return ViewRead::NotFound;
    };
    let Some(preview) = message.body() else {
        return ViewRead::Bytes {
            bytes: Vec::new(),
            coverage: ViewCoverage::Whole,
        };
    };
    let encodings: Vec<String> = match format {
        SaveFormat::Decoded => message
            .headers()
            .content_encoding_values()
            .map(str::to_owned)
            .collect(),
        SaveFormat::AsReceived => Vec::new(),
    };
    if preview.lifecycle() == BodyLifecycle::Complete
        && let Some(snapshot) = preview.snapshot()
        && snapshot.is_complete()
    {
        if snapshot.bytes().is_empty() {
            return ViewRead::Bytes {
                bytes: Vec::new(),
                coverage: ViewCoverage::Whole,
            };
        }
        return decode_bytes_for_view(snapshot.bytes(), &encodings, ViewCoverage::Whole, max_bytes);
    }
    if let Some(store) = store {
        return match format {
            SaveFormat::Decoded => store.read_for_view(exchange.id(), side, &encodings, max_bytes),
            SaveFormat::AsReceived => {
                store.read_for_view_as_received(exchange.id(), side, max_bytes)
            }
        };
    }
    let Some(snapshot) = preview.snapshot() else {
        return ViewRead::NotFound;
    };
    let coverage = match preview.lifecycle() {
        BodyLifecycle::Complete => ViewCoverage::PreviewOnly,
        BodyLifecycle::Streaming => ViewCoverage::Receiving,
        BodyLifecycle::Interrupted | BodyLifecycle::Cancelled => ViewCoverage::Ended,
    };
    if snapshot.bytes().is_empty() {
        return ViewRead::Bytes {
            bytes: Vec::new(),
            coverage,
        };
    }
    decode_bytes_for_view(snapshot.bytes(), &encodings, coverage, max_bytes)
}
