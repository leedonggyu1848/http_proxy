//! Display-oriented reads of stored bodies, including partial prefixes.

use std::fs::File;

use http_inspector_exchange::{BodyLifecycle, BodySide, RecordId};

use super::export::{read_segments_for_view, storage_encodings};
use super::index::BodyKey;
use super::{BodyStore, StoreGap, StoredBody};
use crate::lock_recovering;

/// Result of reading a body for display.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ViewRead {
    /// Available bytes and how much of the original body they cover.
    Bytes {
        /// Stored (and optionally decoded) bytes up to the caller's limit.
        bytes: Vec<u8>,
        /// Whether `bytes` represent the whole body or why they are partial.
        coverage: ViewCoverage,
    },
    /// A complete body failed to decode or had unsupported/too many encodings.
    DecodeFailed,
    /// The store writer or data file could not be read.
    Unavailable,
    /// No body was found for the requested record and side.
    NotFound,
}

/// How much of the original body is covered by [`ViewRead::Bytes`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ViewCoverage {
    /// Every byte of a body that finished normally.
    Whole,
    /// The body is still being received; bytes are what arrived so far.
    Receiving,
    /// The transfer stopped early (`Interrupted` or `Cancelled`).
    Ended,
    /// Later bytes were not stored because of a store gap.
    Gap(StoreGap),
    /// Output was cut at the caller's byte limit.
    TooLarge,
    /// Only the in-memory preview prefix was available (no body store).
    PreviewOnly,
}

impl BodyStore {
    /// Reads and decompresses a stored body for display, bounded by
    /// `max_decoded_bytes`.
    ///
    /// Unlike [`Self::read_complete_decoded`], incomplete bodies (still
    /// streaming, ended early, or missing trailing bytes due to a store gap)
    /// still return whatever prefix was stored, along with [`ViewCoverage`]
    /// describing why the bytes are partial. Output exceeding
    /// `max_decoded_bytes` is truncated to that limit and reported as
    /// [`ViewCoverage::TooLarge`].
    ///
    /// Call only from a background thread: this waits for the store writer
    /// barrier and reads from the session data file.
    #[must_use]
    pub fn read_for_view(
        &self,
        record: RecordId,
        side: BodySide,
        encodings: &[String],
        max_decoded_bytes: usize,
    ) -> ViewRead {
        if self.wait_for_writer().is_err() {
            return ViewRead::Unavailable;
        }
        let key = BodyKey {
            record: record.value(),
            side,
        };
        let Some((segments, body)) = lock_recovering(&self.shared.index).segments(key) else {
            return ViewRead::NotFound;
        };
        let coverage = stored_coverage(body);
        if body.stored_bytes() == 0 {
            return ViewRead::Bytes {
                bytes: Vec::new(),
                coverage,
            };
        }
        let Ok(decode) = storage_encodings(encodings) else {
            return ViewRead::DecodeFailed;
        };
        let Ok(file) = File::open(&self.shared.data_path) else {
            return ViewRead::Unavailable;
        };
        read_segments_for_view(file, segments, &decode, coverage, max_decoded_bytes)
    }

    /// Reads stored body bytes for display exactly as received (without
    /// removing `Content-Encoding` layers), bounded by `max_bytes`.
    ///
    /// Call only from a background thread: this waits for the store writer
    /// barrier and reads from the session data file.
    #[must_use]
    pub fn read_for_view_as_received(
        &self,
        record: RecordId,
        side: BodySide,
        max_bytes: usize,
    ) -> ViewRead {
        self.read_for_view(record, side, &[], max_bytes)
    }
}

const fn stored_coverage(body: StoredBody) -> ViewCoverage {
    if let Some(gap) = body.gap() {
        return ViewCoverage::Gap(gap);
    }
    match body.lifecycle() {
        BodyLifecycle::Complete => ViewCoverage::Whole,
        BodyLifecycle::Streaming => ViewCoverage::Receiving,
        BodyLifecycle::Interrupted | BodyLifecycle::Cancelled => ViewCoverage::Ended,
    }
}
