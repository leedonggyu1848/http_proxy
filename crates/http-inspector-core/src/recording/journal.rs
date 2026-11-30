use std::fs::File;
use std::io::{self, BufWriter, Read, Write};
use std::os::unix::fs::FileExt as _;
use std::path::{Path, PathBuf};
use std::slice::Chunks;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Mutex, TryLockError};
use std::thread;
use std::time::Duration;

use http::{HeaderMap, Method};

use super::lock_recovering;
use http_inspector_exchange::http_semantics::redacted_value;
use http_inspector_exchange::{
    BodyLifecycle, BodySide, ByteSize, FailureStage, Outcome, ProcessInfo, RecordId, TunnelSnapshot,
};
use http_inspector_file::{ExistingFile, publish};

fn full_headers(headers: &HeaderMap) -> String {
    headers
        .iter()
        .fold(String::new(), |mut text, (name, value)| {
            let value = redacted_value(name, value).escape_ascii().to_string();
            text.push_str(name.as_str());
            text.push_str(": ");
            text.push_str(&value);
            text.push('\n');
            text
        })
}

const QUEUE_CAPACITY: usize = 1_024;
const EVENT_BYTES: usize = 8 * 1_024;
const BODY_CHUNK_BYTES: usize = 8 * 1_024;

/// Body bytes one app session may write to its journal.
///
/// The journal lives in the temporary directory, which is often a RAM-backed
/// tmpfs, so an unbounded download must not exhaust memory or disk. Headers,
/// results and failures are still written after the limit is reached.
pub const SESSION_BODY_LIMIT_BYTES: u64 = 512 * 1_024 * 1_024;

type ExportResult = io::Result<PathBuf>;
type Failure = Arc<Mutex<Option<String>>>;

const DISCONNECTED: &str =
    "Session logging stopped because its writer disconnected; the log is incomplete";
const QUEUE_UNAVAILABLE: &str = "The session journal queue is unavailable; the log is incomplete";

#[derive(Debug)]
enum Event {
    Append(Vec<u8>),
    Export(PathBuf, mpsc::Sender<ExportResult>),
}

/// A disk-backed session journal whose size is independent of UI retention.
///
/// The journal never drops an event to keep up with traffic. When its
/// bounded queue is full, recording waits for the writer thread, which
/// slows forwarding during a burst instead of losing log records.
#[derive(Clone, Debug)]
pub struct FullLog {
    /// Serialises submissions so the chunks of one entry stay contiguous and
    /// an export sees every entry accepted before it.
    sender: Arc<Mutex<SyncSender<Event>>>,
    failure: Failure,
    body_budget: Arc<AtomicU64>,
    body_limit: u64,
}

impl FullLog {
    /// Creates a private temporary journal and starts its writer.
    ///
    /// The journal file is unlinked as soon as it is created, so it never
    /// outlives the process, even when the process is killed.
    pub fn new() -> io::Result<Self> {
        Self::with_body_limit(SESSION_BODY_LIMIT_BYTES)
    }

    pub(crate) fn with_body_limit(body_limit: u64) -> io::Result<Self> {
        let journal = tempfile::tempfile()?;
        let writer = BufWriter::new(journal.try_clone()?);
        let (sender, receiver) = mpsc::sync_channel(QUEUE_CAPACITY);
        let failure = Arc::new(Mutex::new(None));
        let worker_failure = Arc::clone(&failure);
        thread::Builder::new()
            .name("session-journal".to_owned())
            .spawn(move || run(&journal, writer, &receiver, &worker_failure))?;
        Ok(Self::from_parts(sender, failure, body_limit))
    }

    fn from_parts(sender: SyncSender<Event>, failure: Failure, body_limit: u64) -> Self {
        Self {
            sender: Arc::new(Mutex::new(sender)),
            failure,
            body_budget: Arc::new(AtomicU64::new(body_limit)),
            body_limit,
        }
    }

    /// Returns the configured session body limit in bytes.
    #[must_use]
    pub const fn body_limit(&self) -> u64 {
        self.body_limit
    }

    /// Returns whether the session body limit stopped body bytes from being
    /// written to the journal.
    #[must_use]
    pub fn body_limit_reached(&self) -> bool {
        self.body_budget.load(Ordering::Relaxed) == 0
    }

    /// Returns the first error that made this journal incomplete.
    #[must_use]
    pub fn error(&self) -> Option<String> {
        lock_recovering(&self.failure).clone()
    }

    fn text(&self, mut text: String) {
        if !text.ends_with('\n') {
            text.push('\n');
        }
        if self.error().is_some() {
            return;
        }
        let mut chunks = text.as_bytes().chunks(EVENT_BYTES);
        // Fast path: an uncontended lock and free queue space never wait.
        // Every wait, for the lock or for queue space, goes through
        // `while_waiting` so a full queue cannot pin a runtime worker.
        let result = match self.sender.try_lock() {
            Ok(sender) => match send_without_waiting(&sender, &mut chunks) {
                Ok(()) => Ok(()),
                Err(TrySendError::Full(event)) => {
                    while_waiting(|| send_waiting(&sender, Some(event), chunks))
                }
                Err(TrySendError::Disconnected(_)) => Err(DISCONNECTED),
            },
            Err(TryLockError::WouldBlock) => while_waiting(|| {
                let sender = self.sender.lock().map_err(|_| QUEUE_UNAVAILABLE)?;
                send_waiting(&sender, None, chunks)
            }),
            Err(TryLockError::Poisoned(_)) => Err(QUEUE_UNAVAILABLE),
        };
        if let Err(message) = result {
            self.record_failure(message);
        }
    }

    fn record_failure(&self, message: &str) {
        lock_recovering(&self.failure).get_or_insert_with(|| message.to_owned());
    }

    pub(crate) fn request_head(
        &self,
        id: u64,
        method: &Method,
        target: &str,
        headers: &HeaderMap,
        connection: Option<u64>,
    ) {
        let mut text = format!(
            "[{id}] Request {method} {target}\n{}",
            full_headers(headers)
        );
        if let Some(connection) = connection {
            use std::fmt::Write as _;
            let _written = writeln!(text, "[{id}] Connection #{connection}");
        }
        self.text(text);
    }

    pub(crate) fn connection_process(&self, connection: u64, info: &ProcessInfo) {
        let mut line = format!(
            "[Connection #{connection}] Process {} · PID {}",
            info.name.escape_debug(),
            info.identity.pid,
        );
        if let Some(path) = info.executable.as_ref() {
            use std::fmt::Write as _;
            let _written = write!(line, " · {}", path.to_string_lossy().escape_debug());
        }
        self.text(line);
    }

    pub(crate) fn replay_of(&self, id: u64, original: RecordId) {
        self.text(format!("[{id}] Replay of #{}\n", original.value()));
    }

    pub(crate) fn response_head(&self, id: u64, headers: &HeaderMap) {
        self.text(format!(
            "[{id}] Response headers\n{}",
            full_headers(headers)
        ));
    }

    pub(crate) fn failure(&self, id: u64, stage: FailureStage, message: &str) {
        self.text(format!(
            "[{id}] Failure {stage}: {}\n",
            message.escape_debug()
        ));
    }

    pub(crate) fn settled(&self, id: u64, outcome: &Outcome, elapsed: Duration) {
        let timing_label = if matches!(outcome, Outcome::Response(_)) {
            "Response headers in"
        } else {
            "Settled after"
        };
        self.text(format!(
            "[{id}] {outcome} · {timing_label} {:.1} ms\n",
            elapsed.as_secs_f64() * 1000.0
        ));
    }

    pub(crate) fn tunnel_ended(&self, id: u64, tunnel: &TunnelSnapshot) {
        self.text(format!("[{id}] Tunnel ended {:?} · {} bytes client→upstream · {} bytes upstream→client · {:.1} ms\n", tunnel.state(), tunnel.client_to_upstream(), tunnel.upstream_to_client(), tunnel.duration().as_secs_f64() * 1000.0));
    }

    pub(crate) fn trailers(&self, id: u64, side: BodySide, headers: &HeaderMap) {
        self.text(format!("[{id}] {side} trailers\n{}", full_headers(headers)));
    }

    /// Writes body bytes while the session body budget lasts.
    ///
    /// Returns `false` when some of `bytes` were not written.
    pub(crate) fn body(&self, id: u64, side: BodySide, bytes: &[u8]) -> bool {
        let allowed = self.reserve_body(bytes.len());
        let written = bytes.get(..allowed).unwrap_or_default();
        for chunk in written.chunks(BODY_CHUNK_BYTES) {
            self.text(format!(
                "[{id}] {side} body bytes: {}",
                chunk.escape_ascii()
            ));
        }
        allowed == bytes.len()
    }

    pub(crate) fn body_omitted(&self, id: u64, side: BodySide) {
        self.text(format!(
            "[{id}] {side} body: later bytes omitted because the session body limit of {} was reached",
            ByteSize::new(self.body_limit()).exact()
        ));
    }

    /// Takes up to `length` bytes from the session budget and returns how
    /// many may be written.
    fn reserve_body(&self, length: usize) -> usize {
        let wanted = u64::try_from(length).unwrap_or(u64::MAX);
        let remaining =
            self.body_budget
                .update(Ordering::Relaxed, Ordering::Relaxed, |remaining| {
                    remaining.saturating_sub(wanted)
                });
        usize::try_from(remaining.min(wanted)).unwrap_or(length)
    }

    pub(crate) fn body_end(&self, id: u64, side: BodySide, state: BodyLifecycle) {
        let state = match state {
            BodyLifecycle::Streaming => "streaming",
            BodyLifecycle::Complete => "complete",
            BodyLifecycle::Interrupted => "interrupted",
            BodyLifecycle::Cancelled => "cancelled",
        };
        self.text(format!("[{id}] {side} body: {state}"));
    }

    /// Saves all journal events accepted before this call to a new file.
    ///
    /// Existing files are never overwritten. The returned receiver reports
    /// completion without blocking the caller on disk I/O.
    pub fn export(&self, path: PathBuf) -> io::Result<Receiver<ExportResult>> {
        let (sender, receiver) = mpsc::channel();
        self.submit(Event::Export(path, sender))?;
        Ok(receiver)
    }

    fn submit(&self, event: Event) -> io::Result<()> {
        let busy = || {
            io::Error::new(
                io::ErrorKind::WouldBlock,
                "Session logging is busy; retry saving the log shortly",
            )
        };
        let sender = match self.sender.try_lock() {
            Ok(sender) => sender,
            Err(TryLockError::WouldBlock) => return Err(busy()),
            Err(TryLockError::Poisoned(_)) => {
                self.record_failure(QUEUE_UNAVAILABLE);
                return Err(io::Error::other(QUEUE_UNAVAILABLE));
            }
        };
        if let Some(message) = self.error() {
            return Err(io::Error::other(message));
        }
        match sender.try_send(event) {
            Ok(()) => Ok(()),
            Err(TrySendError::Full(_)) => Err(busy()),
            Err(TrySendError::Disconnected(_)) => {
                self.record_failure(DISCONNECTED);
                Err(io::Error::other(DISCONNECTED))
            }
        }
    }
}

/// Sends chunks while the queue has space and returns the first one that
/// did not fit.
fn send_without_waiting(
    sender: &SyncSender<Event>,
    chunks: &mut Chunks<'_, u8>,
) -> Result<(), TrySendError<Event>> {
    chunks.try_for_each(|chunk| sender.try_send(Event::Append(chunk.to_vec())))
}

/// Sends `first` and the remaining chunks, waiting for queue space instead
/// of dropping any of them.
fn send_waiting(
    sender: &SyncSender<Event>,
    first: Option<Event>,
    chunks: Chunks<'_, u8>,
) -> Result<(), &'static str> {
    first
        .into_iter()
        .chain(chunks.map(|chunk| Event::Append(chunk.to_vec())))
        .try_for_each(|event| sender.send(event))
        .map_err(|_| DISCONNECTED)
}

/// Runs a wait for the journal without pinning a Tokio worker.
///
/// On a multi-threaded runtime the wait goes through `block_in_place`, which
/// hands the worker's queued tasks, timers and I/O to another thread, so other
/// connections keep running while this one waits for the disk.
fn while_waiting<R>(wait: impl FnOnce() -> R) -> R {
    use tokio::runtime::{Handle, RuntimeFlavor};

    let on_multi_thread_runtime = Handle::try_current()
        .is_ok_and(|handle| handle.runtime_flavor() == RuntimeFlavor::MultiThread);
    if on_multi_thread_runtime {
        tokio::task::block_in_place(wait)
    } else {
        wait()
    }
}

fn run(journal: &File, mut writer: BufWriter<File>, receiver: &Receiver<Event>, failure: &Failure) {
    let mut write_failure = None;
    for event in receiver {
        match event {
            Event::Append(bytes) => {
                if write_failure.is_none()
                    && let Err(error) = writer.write_all(&bytes)
                {
                    record_write_failure(failure, &mut write_failure, &error);
                }
            }
            Event::Export(path, result) => {
                if let Some(message) = write_failure.as_ref() {
                    let _receiver_closed = result.send(Err(io::Error::other(message.clone())));
                    continue;
                }
                if let Err(error) = writer.flush() {
                    record_write_failure(failure, &mut write_failure, &error);
                    let _receiver_closed = result.send(Err(error));
                    continue;
                }
                // The writer shares this file's offset, so the snapshot
                // reads at explicit positions instead of moving it.
                let snapshot = journal.try_clone().and_then(|file| {
                    let length = file.metadata()?.len();
                    Ok((Snapshot { file, position: 0 }, length))
                });
                match snapshot {
                    Ok((reader, length)) => {
                        let spawn_failure = result.clone();
                        if let Err(error) = thread::Builder::new()
                            .name("session-export".to_owned())
                            .spawn(move || {
                                let _receiver_closed =
                                    result.send(copy_snapshot(reader, length, &path));
                            })
                        {
                            let _receiver_closed = spawn_failure.send(Err(error));
                        }
                    }
                    Err(error) => {
                        record_write_failure(failure, &mut write_failure, &error);
                        let _receiver_closed = result.send(Err(error));
                    }
                }
            }
        }
    }
}

fn record_write_failure(failure: &Failure, local: &mut Option<String>, error: &io::Error) {
    let message = format!("Session logging failed; the log is incomplete: {error}");
    *local = Some(message.clone());
    lock_recovering(failure).get_or_insert(message);
}

/// Reads a journal from the start without moving the shared file offset.
struct Snapshot {
    file: File,
    position: u64,
}

impl Read for Snapshot {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let read = self.file.read_at(buffer, self.position)?;
        self.position += u64::try_from(read).unwrap_or(u64::MAX);
        Ok(read)
    }
}

fn copy_snapshot(reader: Snapshot, length: u64, path: &Path) -> ExportResult {
    publish(path, ExistingFile::Preserve, |destination| {
        let copied = io::copy(&mut reader.take(length), destination)?;
        if copied != length {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "The session journal snapshot ended early",
            ));
        }
        destination.sync_all()
    })?;
    Ok(path.to_path_buf())
}

#[cfg(test)]
mod tests;
