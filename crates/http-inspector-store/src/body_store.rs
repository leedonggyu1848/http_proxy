//! A disk-backed store of the raw bytes of every captured body.
//!
//! The forwarding path only copies chunks into a bounded queue and never
//! waits for the disk. A writer thread appends them to one append-only data
//! file and records `(record, side) → [(offset, length)]` in an in-memory
//! index, so a single body can later be saved without scanning the session.
//! When the queue is full or a limit is reached, the body is marked
//! incomplete and forwarding continues.

mod bulk;
mod export;
mod file_name;
mod index;
mod location;
mod ranges;
mod recorder;
mod save_body;
mod source;
mod view;
mod writer;

use std::fmt;
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use self::export::{CopyPlan, read_decoded_segments, storage_encodings};
use self::file_name::NameSource;
use self::index::{BodyKey, Index, Segment};
use self::location::SessionDirectory;
use self::writer::Command;
use super::lock_recovering;
use http_inspector_encoding::{EmptyTokens, Encodings, tokens};
use http_inspector_exchange::{BodySide, MediaType, ReadBodyOutcome, RecordId};

pub use bulk::{BodyLayout, BulkProgress, BulkSave, BulkSummary};
pub use export::SaveFormat;
pub use file_name::{preferred_extension, suggested_file_name};
pub use index::{StoreGap, StoredBody};
pub use ranges::{ContentRange, RangePlan};
pub use recorder::BodyRecorder;
pub use source::{PreviewBodies, read_captured_body, read_captured_for_view, response_range};
pub use source::{persist_unique_file, sanitize_file_name};
pub use view::{ViewCoverage, ViewRead};

/// Default limit on body bytes one session stores.
pub const BODY_STORE_LIMIT_BYTES: u64 = 2 * 1024 * 1024 * 1024;
/// Default free disk space below which no further bytes are stored.
pub const BODY_STORE_MIN_FREE_BYTES: u64 = 1024 * 1024 * 1024;
/// Queued commands the writer may fall behind by.
const QUEUE_COMMANDS: usize = 4_096;
/// Queued body bytes the writer may fall behind by.
const QUEUE_BYTES: u64 = 64 * 1024 * 1024;
/// Longest wait for the writer before a save reads the index.
const BARRIER_TIMEOUT: Duration = Duration::from_secs(60);

/// State shared by store handles and the writer thread.
#[derive(Debug)]
struct Shared {
    index: Mutex<Index>,
    /// Body bytes accepted into the queue so far in this session.
    used_bytes: AtomicU64,
    limit_bytes: AtomicU64,
    limit_reached: AtomicBool,
    min_free_bytes: u64,
    queued_bytes: AtomicU64,
    disk_low: AtomicBool,
    failed: AtomicBool,
    error: Mutex<Option<String>>,
    closing: AtomicBool,
    data_path: PathBuf,
}

impl Shared {
    fn mark_gap(&self, key: BodyKey, gap: StoreGap) {
        lock_recovering(&self.index).mark_gap(key, gap);
    }

    fn record_write_error(&self, error: &io::Error) {
        self.failed.store(true, Ordering::Release);
        lock_recovering(&self.error)
            .get_or_insert_with(|| format!("Body store writing failed: {error}"));
    }

    /// Reserves `length` bytes of the session limit.
    fn reserve(&self, length: u64) -> bool {
        let limit = self.limit_bytes.load(Ordering::Acquire);
        let reserved = self
            .used_bytes
            .try_update(Ordering::AcqRel, Ordering::Acquire, |used| {
                used.checked_add(length).filter(|&total| total <= limit)
            })
            .is_ok();
        if !reserved {
            self.limit_reached.store(true, Ordering::Release);
        }
        reserved
    }
}

/// Stops the writer and removes the session directory once the last
/// [`BodyStore`] handle is dropped.
#[derive(Debug)]
struct Owner {
    shared: Arc<Shared>,
    writer: Mutex<Option<JoinHandle<()>>>,
    directory: SessionDirectory,
}

impl Drop for Owner {
    fn drop(&mut self) {
        // Every sender is gone by now, so the writer drains what is queued
        // without writing it and exits.
        self.shared.closing.store(true, Ordering::Release);
        let writer = lock_recovering(&self.writer).take();
        if let Some(writer) = writer
            && writer.join().is_err()
        {
            tracing::error!("body store writer panicked");
        }
    }
}

/// A private, session-scoped store of captured body bytes.
///
/// Files live in a new `0700` directory inside the root passed to
/// [`BodyStore::open`]; the data file is `0600`. The directory is removed
/// when the last handle is dropped, and sessions left by a crashed run are
/// removed the next time a store opens in the same root. Stored bodies stay
/// available for the whole session, even after the UI stops showing their
/// records, because the session limit already bounds the disk use.
#[derive(Clone)]
pub struct BodyStore {
    // Declared before `owner` so the senders are dropped before the owner
    // joins the writer.
    sender: SyncSender<Command>,
    shared: Arc<Shared>,
    owner: Arc<Owner>,
}

impl fmt::Debug for BodyStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BodyStore")
            .field("data_path", &self.shared.data_path)
            .finish_non_exhaustive()
    }
}

impl PartialEq for BodyStore {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.shared, &other.shared)
    }
}

impl Eq for BodyStore {}

impl BodyStore {
    /// Opens a new session store in `root` with the default limits.
    pub fn open(root: &Path) -> io::Result<Self> {
        Self::with_limits(root, BODY_STORE_LIMIT_BYTES, BODY_STORE_MIN_FREE_BYTES)
    }

    /// Opens a new session store that keeps at most `limit_bytes` of bodies
    /// and stops storing when free disk space falls below `min_free_bytes`.
    pub fn with_limits(root: &Path, limit_bytes: u64, min_free_bytes: u64) -> io::Result<Self> {
        let directory = SessionDirectory::create(root)?;
        let file = directory.create_data_file()?;
        let shared = Arc::new(Shared {
            index: Mutex::new(Index::default()),
            used_bytes: AtomicU64::new(0),
            limit_bytes: AtomicU64::new(limit_bytes),
            limit_reached: AtomicBool::new(false),
            min_free_bytes,
            queued_bytes: AtomicU64::new(0),
            disk_low: AtomicBool::new(false),
            failed: AtomicBool::new(false),
            error: Mutex::new(None),
            closing: AtomicBool::new(false),
            data_path: directory.data_path(),
        });
        let (sender, receiver) = mpsc::sync_channel(QUEUE_COMMANDS);
        let worker_shared = Arc::clone(&shared);
        let worker_directory = directory.path().to_path_buf();
        let writer = thread::Builder::new()
            .name("body-store".to_owned())
            .spawn(move || writer::run(&receiver, file, &worker_shared, &worker_directory))?;
        let owner = Arc::new(Owner {
            shared: Arc::clone(&shared),
            writer: Mutex::new(Some(writer)),
            directory,
        });
        Ok(Self {
            sender,
            shared,
            owner,
        })
    }

    /// Returns the private directory of this session.
    #[must_use]
    pub fn directory(&self) -> &Path {
        self.owner.directory.path()
    }

    #[must_use]
    pub fn limit_bytes(&self) -> u64 {
        self.shared.limit_bytes.load(Ordering::Acquire)
    }

    /// Changes the session limit. Bodies that start or continue after the
    /// change use the new limit.
    pub fn set_limit_bytes(&self, limit_bytes: u64) {
        self.shared
            .limit_bytes
            .store(limit_bytes, Ordering::Release);
        if self.shared.used_bytes.load(Ordering::Acquire) < limit_bytes {
            self.shared.limit_reached.store(false, Ordering::Release);
        }
    }

    /// Returns the body bytes accepted for storage in this session.
    #[must_use]
    pub fn used_bytes(&self) -> u64 {
        self.shared.used_bytes.load(Ordering::Acquire)
    }

    /// Reports whether the session limit stopped some body bytes from being stored.
    #[must_use]
    pub fn limit_reached(&self) -> bool {
        self.shared.limit_reached.load(Ordering::Acquire)
    }

    /// Reports whether low free disk space currently stops storing.
    #[must_use]
    pub fn low_disk_space(&self) -> bool {
        self.shared.disk_low.load(Ordering::Acquire)
    }

    #[must_use]
    pub fn min_free_bytes(&self) -> u64 {
        self.shared.min_free_bytes
    }

    /// Returns the write error that stopped the store, if any.
    #[must_use]
    pub fn error(&self) -> Option<String> {
        lock_recovering(&self.shared.error).clone()
    }

    /// Returns what the store holds for one body, or `None` when it never saw it.
    #[must_use]
    pub fn body(&self, record: RecordId, side: BodySide) -> Option<StoredBody> {
        let key = BodyKey {
            record: record.value(),
            side,
        };
        lock_recovering(&self.shared.index).info(key)
    }

    /// Take offsets and coverage from one index snapshot after pending writes.
    /// A missing entry is distinct from a writer that failed to catch up.
    fn written_segments(
        &self,
        record: RecordId,
        side: BodySide,
    ) -> io::Result<Option<(Vec<Segment>, StoredBody)>> {
        self.wait_for_writer()?;
        let key = BodyKey {
            record: record.value(),
            side,
        };
        Ok(lock_recovering(&self.shared.index).segments(key))
    }

    /// Reads and decompresses a complete stored body into memory, bounded by
    /// `max_decoded_bytes`.
    ///
    /// Intended for background analysis threads (never call on the UI or
    /// forwarding path, as this waits for the store writer barrier and reads
    /// from the session file).
    #[must_use]
    pub fn read_complete_decoded(
        &self,
        record: RecordId,
        side: BodySide,
        encodings: &[String],
        max_decoded_bytes: usize,
    ) -> ReadBodyOutcome {
        let (segments, body) = match self.written_segments(record, side) {
            Ok(Some(entry)) => entry,
            Ok(None) => return ReadBodyOutcome::NotFound,
            Err(_) => return ReadBodyOutcome::Unavailable,
        };
        if !body.is_complete() {
            return ReadBodyOutcome::Incomplete;
        }
        if body.stored_bytes() == 0 {
            return ReadBodyOutcome::Complete(Vec::new());
        }
        let Ok(decode) = storage_encodings(encodings) else {
            return ReadBodyOutcome::DecodeFailed;
        };
        let limit_u64 = u64::try_from(max_decoded_bytes).unwrap_or(u64::MAX);
        if decode.is_empty() && body.stored_bytes() > limit_u64 {
            return ReadBodyOutcome::TooLarge;
        }
        let Ok(file) = File::open(&self.shared.data_path) else {
            return ReadBodyOutcome::Unavailable;
        };
        read_decoded_segments(file, segments, &decode, max_decoded_bytes)
    }

    /// Streams a complete stored body into `output`, removing any `Content-Encoding`
    /// layers. Call only from a background worker because this waits on the store
    /// writer barrier and reads from disk.
    pub fn copy_complete_decoded_to(
        &self,
        record: RecordId,
        side: BodySide,
        encodings: &[String],
        output: &mut impl io::Write,
    ) -> io::Result<u64> {
        let (segments, body) = self.written_segments(record, side)?.ok_or_else(|| {
            io::Error::new(io::ErrorKind::NotFound, "Stored segment body not found")
        })?;
        if !body.is_complete() {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                body.incomplete_reason()
                    .unwrap_or_else(|| "Stored segment body is incomplete".to_owned()),
            ));
        }
        if body.stored_bytes() == 0 {
            return Ok(0);
        }
        let decode = storage_encodings(encodings)?;
        let plan = CopyPlan {
            data: File::open(&self.shared.data_path)?,
            segments,
            stored_bytes: body.stored_bytes(),
            decode,
            incomplete: false,
        };
        export::write_body(plan, output)
    }

    /// Saves one stored body to a new file in the background.
    ///
    /// The returned receiver reports the saved file once every chunk
    /// accepted before this call is written. Existing files are never
    /// replaced; a numbered name is chosen instead.
    pub fn save(&self, request: SaveBody) -> io::Result<Receiver<io::Result<SavedBody>>> {
        let (sender, receiver) = mpsc::channel();
        let store = self.clone();
        thread::Builder::new()
            .name("body-save".to_owned())
            .spawn(move || {
                let _requester_gone = sender.send(store.save_now(&request));
            })?;
        Ok(receiver)
    }

    fn save_now(&self, request: &SaveBody) -> io::Result<SavedBody> {
        self.wait_for_writer()?;
        self.write_body(request, &request.directory, None)
    }

    /// Writes one stored body into `directory`; the writer must have caught up.
    ///
    /// `numbers` remembers the next free number for each name, so saving
    /// many bodies with one name does not retry every taken number.
    fn write_body(
        &self,
        request: &SaveBody,
        directory: &Path,
        numbers: Option<&mut NameNumbers>,
    ) -> io::Result<SavedBody> {
        let key = BodyKey {
            record: request.record.value(),
            side: request.side,
        };
        let (segments, body) = lock_recovering(&self.shared.index)
            .segments(key)
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::NotFound,
                    "This body was not stored; it was captured before the body store opened or was never forwarded",
                )
            })?;
        let (decode, kept) = match request.format {
            SaveFormat::Decoded => (storage_encodings(&request.encodings)?, Vec::new()),
            SaveFormat::AsReceived => (Encodings::default(), encoding_layers(&request.encodings)),
        };
        // A 206 body shorter or longer than its Content-Range is not the
        // range its name promises.
        let range_mismatch = request
            .content_range
            .filter(|range| body.is_complete() && range.byte_len() != body.stored_bytes())
            .map(|range| {
                format!(
                    "The body has {} bytes but Content-Range promises {}.",
                    body.stored_bytes(),
                    range.byte_len()
                )
            });
        let complete = body.is_complete() && range_mismatch.is_none();
        let name = file_name::file_name(&NameSource {
            record: request.record.value(),
            side: request.side,
            target: &request.target,
            disposition: request.disposition.as_deref(),
            media_type: request.media_type.as_ref(),
            kept_encodings: &kept,
            range: request
                .content_range
                .map(|range| (range.start(), range.end())),
            partial: !complete,
        });
        let plan = CopyPlan {
            data: File::open(&self.shared.data_path)?,
            segments,
            stored_bytes: body.stored_bytes(),
            decode,
            incomplete: !complete,
        };
        let key = directory.join(&name);
        let first = numbers
            .as_ref()
            .and_then(|numbers| numbers.get(&key).copied())
            .unwrap_or(0);
        let (path, bytes, sha256, attempt) = export::save(plan, directory, &name, first)?;
        if let Some(numbers) = numbers {
            numbers.insert(key, attempt.saturating_add(1));
        }
        Ok(SavedBody {
            path,
            bytes,
            sha256,
            complete,
            incomplete_reason: body.incomplete_reason().or(range_mismatch),
        })
    }

    /// Waits until the writer has written and indexed every earlier chunk.
    fn wait_for_writer(&self) -> io::Result<()> {
        let (reply, done) = mpsc::sync_channel(1);
        self.sender
            .send(Command::Barrier(reply))
            .map_err(|_| io::Error::other("The body store writer stopped"))?;
        done.recv_timeout(BARRIER_TIMEOUT).map_err(|_| {
            io::Error::new(
                io::ErrorKind::TimedOut,
                "The body store writer did not catch up; try saving again",
            )
        })
    }
}

/// The next numbering attempt for each intended file path.
type NameNumbers = std::collections::HashMap<PathBuf, u32>;

/// Names retained in raw filenames and compared when grouping byte ranges.
fn encoding_layers(values: &[String]) -> Vec<String> {
    tokens(values.iter().map(String::as_str), EmptyTokens::Skip)
        .map(str::to_ascii_lowercase)
        .collect()
}

/// One body to save, with the captured headers its file name comes from.
#[derive(Clone, Debug)]
pub struct SaveBody {
    record: RecordId,
    side: BodySide,
    format: SaveFormat,
    directory: PathBuf,
    target: String,
    method: String,
    status: Option<u16>,
    disposition: Option<String>,
    media_type: Option<MediaType>,
    encodings: Vec<String>,
    /// The single byte range of a `206 Partial Content` response body.
    content_range: Option<ContentRange>,
    /// `ETag`, or else `Last-Modified`, of the response.
    validator: Option<String>,
}

/// A body file written by [`BodyStore::save`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SavedBody {
    path: PathBuf,
    bytes: u64,
    sha256: String,
    complete: bool,
    incomplete_reason: Option<String>,
}

#[cfg(test)]
mod tests;
