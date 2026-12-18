//! Automatic saves use only completed captures. Keep the body handle without
//! holding the request, its credentials or the rest of the response headers.

mod classify;
mod history;

pub(super) use history::{FileHistory, Resource};

use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};

use http::{Method, StatusCode};
use http_inspector_exchange::{
    BodyLifecycle, BodyPreview, BodySide, BodySnapshot, Exchange, Outcome, RecordId,
};
use http_inspector_hls::{HlsUrl, media::PauseGate, transport::DownloadPolicy};
use http_inspector_store::PreviewBodies;
use sha2::{Digest, Sha256};

use super::FileError;
use crate::{Wake, settings::MediaSettings, storage::Storage};

#[derive(Clone)]
pub(super) struct FilePlan {
    pub(super) name: String,
    pub(super) format: String,
    pub(super) id: RecordId,
    pub(super) resource: Option<Resource>,
    history: FileHistory,
    body: BodyPreview,
    encodings: Vec<String>,
}

impl FileHistory {
    pub(super) fn plan(
        &self,
        record: &Exchange,
        url: &HlsUrl,
        settings: &MediaSettings,
    ) -> Option<FilePlan> {
        let Outcome::Response(response) = record.outcome() else {
            return None;
        };
        let request = record.request();
        if !settings.enabled()
            || !settings.has_files()
            || record.replay_of().is_some()
            || matches!(*request.method(), Method::HEAD | Method::CONNECT)
            || request.target_truncated()
            || !response.status().is_success()
            || response.status() == StatusCode::PARTIAL_CONTENT
            || response.body().lifecycle() != BodyLifecycle::Complete
            || response.body().observed_bytes() == 0
            || response.headers().omitted()
        {
            return None;
        }
        if !settings.allows_host(url.host()) {
            return None;
        }
        let (name, format) = classify::file(url, response, settings)?;
        Some(FilePlan {
            resource: (request.method() == Method::GET && response.status() == StatusCode::OK)
                .then(|| Resource::new(record.session(), url)),
            history: self.clone(),
            name,
            format,
            id: record.id(),
            body: response.body().clone(),
            encodings: response
                .headers()
                .content_encoding_values()
                .map(str::to_owned)
                .collect(),
        })
    }
}

impl FilePlan {
    fn copy(&self, storage: &Storage, writer: &mut impl Write) -> Result<u64, FileError> {
        if let Some(snapshot) = self.body.snapshot().filter(BodySnapshot::is_complete) {
            return PreviewBodies::copy_complete_decoded_to(
                &snapshot,
                &self.encodings,
                512 * 1024 * 1024,
                writer,
            )
            .map_err(|err| copy_error(&err));
        }
        let store = storage.store().ok_or(FileError::Missing)?;
        store
            .copy_complete_decoded_to(self.id, BodySide::Response, &self.encodings, writer)
            .map_err(|err| {
                if store
                    .body(self.id, BodySide::Response)
                    .is_none_or(|body| !body.is_complete())
                {
                    FileError::Missing
                } else {
                    copy_error(&err)
                }
            })
    }

    fn save(
        &self,
        directory: &Path,
        storage: &Storage,
        state: &State,
    ) -> Result<Option<PathBuf>, FileError> {
        state.checkpoint().map_err(|err| write_error(&err))?;
        if self.history.repeated_preview(self, directory) {
            return Ok(None);
        }
        std::fs::create_dir_all(directory).map_err(|err| write_error(&err))?;
        let policy = DownloadPolicy::automatic(vec![]);
        policy
            .check_space(directory, 1)
            .map_err(|err| write_error(&err))?;
        let mut file =
            tempfile::NamedTempFile::new_in(directory).map_err(|err| write_error(&err))?;
        let mut digest = Sha256::new();
        {
            let mut writer = ProgressWriter {
                digest: &mut digest,
                inner: policy.writer(directory, file.as_file_mut()),
                state,
                failure: None,
            };
            let result = self.copy(storage, &mut writer);
            if let Some(error) = writer.failure {
                return Err(error);
            }
            if result? == 0 {
                return Err(FileError::Missing);
            }
            writer.flush().map_err(|err| write_error(&err))?;
        }
        file.as_file().sync_all().map_err(|err| write_error(&err))?;
        state.checkpoint().map_err(|err| write_error(&err))?;
        self.history
            .publish(self, file, directory, digest.finalize().into(), state)
            .map_err(|err| write_error(&err))
    }
}

fn copy_error(error: &io::Error) -> FileError {
    if error.kind() == io::ErrorKind::NotFound {
        FileError::Missing
    } else {
        FileError::Decode
    }
}

fn write_error(error: &io::Error) -> FileError {
    if error.kind() == io::ErrorKind::StorageFull {
        FileError::Space
    } else {
        FileError::Write
    }
}

#[derive(Default)]
struct State {
    gate: PauseGate,
    cancelled: AtomicBool,
    bytes: AtomicU64,
}

impl State {
    fn checkpoint(&self) -> io::Result<()> {
        if self.gate.before_assembly(&self.cancelled) {
            Ok(())
        } else {
            // io::copy and write_all retry Interrupted.
            Err(io::Error::other("cancelled"))
        }
    }
}

struct ProgressWriter<'a, W> {
    inner: W,
    digest: &'a mut Sha256,
    state: &'a State,
    failure: Option<FileError>,
}

impl<W: Write> Write for ProgressWriter<'_, W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.state.checkpoint()?;
        let written = self.inner.write(buf).inspect_err(|err| {
            if err.kind() != io::ErrorKind::Interrupted {
                self.failure = Some(write_error(err));
            }
        })?;
        if let Some(bytes) = buf.get(..written) {
            self.digest.update(bytes);
        }
        self.state
            .bytes
            .fetch_add(written as u64, Ordering::Relaxed);
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

pub(super) enum FileOutcome {
    Completed(PathBuf, u64),
    Duplicate,
    Failed(FileError),
    Cancelled,
}

pub(super) struct FileHandle {
    state: Arc<State>,
    result: Receiver<FileOutcome>,
}

impl FileHandle {
    pub(super) fn start(
        plan: FilePlan,
        directory: PathBuf,
        storage: Storage,
        wake: Wake,
    ) -> Result<Self, FileError> {
        let (sender, result) = mpsc::channel();
        let state = Arc::new(State::default());
        let worker = state.clone();
        std::thread::Builder::new()
            .name("save-response".into())
            .spawn(move || {
                let outcome = match plan.save(&directory, &storage, &worker) {
                    Ok(Some(path)) => {
                        FileOutcome::Completed(path, worker.bytes.load(Ordering::Relaxed))
                    }
                    Ok(None) => FileOutcome::Duplicate,
                    Err(_) if worker.cancelled.load(Ordering::Acquire) => FileOutcome::Cancelled,
                    Err(error) => FileOutcome::Failed(error),
                };
                let _ = sender.send(outcome);
                wake();
            })
            .map_err(|err| write_error(&err))?;
        Ok(Self { state, result })
    }

    pub(super) fn cancel(&self) {
        self.state.cancelled.store(true, Ordering::Release);
        self.set_paused(false);
    }

    pub(super) fn set_paused(&self, paused: bool) {
        self.state.gate.set_paused(paused);
    }

    pub(super) fn bytes(&self) -> u64 {
        self.state.bytes.load(Ordering::Relaxed)
    }

    pub(super) fn try_finish(&self) -> Option<FileOutcome> {
        match self.result.try_recv() {
            Ok(outcome) => Some(outcome),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(FileOutcome::Failed(FileError::Write)),
        }
    }

    pub(super) fn wait(self) -> FileOutcome {
        self.result
            .recv()
            .unwrap_or(FileOutcome::Failed(FileError::Write))
    }
}

impl Drop for FileHandle {
    fn drop(&mut self) {
        self.cancel();
    }
}

#[cfg(test)]
mod tests;
