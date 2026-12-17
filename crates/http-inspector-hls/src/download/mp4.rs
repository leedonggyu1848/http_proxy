//! Remux a validated TS into a seekable MP4 in the private job directory.

use std::io;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use thiserror::Error;

use tempfile::{NamedTempFile, TempDir};

use super::types::HlsDownloadError;

pub(super) fn convert(
    input: &NamedTempFile,
    directory: &TempDir,
    cancelled: &AtomicBool,
) -> Result<Option<(NamedTempFile, u64)>, HlsDownloadError> {
    let io_error = |error: io::Error| HlsDownloadError::Io(error.to_string());
    let output = NamedTempFile::new_in(directory.path()).map_err(io_error)?;
    let mut command = Command::new("ffmpeg");
    command
        .args([
            "-nostdin",
            "-v",
            "error",
            "-xerror",
            "-y",
            "-f",
            "mpegts",
            "-protocol_whitelist",
            "file",
            "-i",
        ])
        .arg(input.path().canonicalize().map_err(io_error)?)
        .args([
            "-map",
            "0:v?",
            "-map",
            "0:a?",
            "-c",
            "copy",
            "-abort_on",
            "empty_output",
            "-f",
            "mp4",
        ])
        .arg(output.path().canonicalize().map_err(io_error)?);
    match run_ffmpeg(command, cancelled) {
        Ok(true) => {}
        Ok(false) => return Ok(None),
        Err(FfmpegError::Io(error)) => return Err(io_error(error)),
        Err(error) => return Err(HlsDownloadError::Conversion(error.to_string())),
    }
    output.as_file().sync_all().map_err(io_error)?;
    let size = output.as_file().metadata().map_err(io_error)?.len();
    if size == 0 {
        return Err(HlsDownloadError::Conversion("empty MP4".to_owned()));
    }
    Ok(Some((output, size)))
}

/// Why an `ffmpeg` run failed. Messages never contain arguments or paths.
#[derive(Debug, Error)]
pub enum FfmpegError {
    #[error("ffmpeg could not start: {0}")]
    Spawn(io::Error),
    #[error("ffmpeg exited with {0}")]
    Exit(std::process::ExitStatus),
    #[error("ffmpeg wait failed: {0}")]
    Wait(io::Error),
    #[error("{0}")]
    Io(io::Error),
}

/// Runs a prepared `ffmpeg` `command` with null stdio, polling `cancelled`.
///
/// Returns `Ok(true)` on success and `Ok(false)` after cancellation, when the
/// child has been killed and reaped. The caller builds the arguments; stdio is
/// always replaced so `ffmpeg` cannot read input or emit diagnostics.
///
/// # Errors
///
/// Returns [`FfmpegError`] when `ffmpeg` cannot start, exits unsuccessfully, or
/// cannot be waited on.
pub fn run_ffmpeg(mut command: Command, cancelled: &AtomicBool) -> Result<bool, FfmpegError> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(FfmpegError::Spawn)?;
    loop {
        if cancelled.load(Ordering::Acquire) {
            let _ = child.kill();
            child.wait().map_err(FfmpegError::Io)?;
            return Ok(false);
        }
        match child.try_wait() {
            Ok(None) => std::thread::park_timeout(Duration::from_millis(50)),
            Ok(Some(status)) if status.success() => return Ok(true),
            Ok(Some(status)) => return Err(FfmpegError::Exit(status)),
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(FfmpegError::Wait(error));
            }
        }
    }
}
