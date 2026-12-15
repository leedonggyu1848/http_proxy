//! Remux a validated TS into a seekable MP4 in the private job directory.

use std::io;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use tempfile::{NamedTempFile, TempDir};

use super::types::HlsDownloadError;

pub(super) fn convert(
    input: &NamedTempFile,
    directory: &TempDir,
    cancelled: &AtomicBool,
) -> Result<Option<(NamedTempFile, u64)>, HlsDownloadError> {
    let io_error = |error: io::Error| HlsDownloadError::Io(error.to_string());
    let output = NamedTempFile::new_in(directory.path()).map_err(io_error)?;
    let mut child = Command::new("ffmpeg")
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
        .arg(output.path().canonicalize().map_err(io_error)?)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| HlsDownloadError::Conversion(format!("ffmpeg: {error}")))?;

    loop {
        if cancelled.load(Ordering::Acquire) {
            let _ = child.kill();
            child.wait().map_err(io_error)?;
            return Ok(None);
        }
        match child.try_wait() {
            Ok(None) => std::thread::park_timeout(Duration::from_millis(50)),
            Ok(Some(status)) if status.success() => break,
            Ok(Some(status)) => return Err(HlsDownloadError::Conversion(status.to_string())),
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(HlsDownloadError::Conversion(error.to_string()));
            }
        }
    }
    output.as_file().sync_all().map_err(io_error)?;
    let size = output.as_file().metadata().map_err(io_error)?.len();
    if size == 0 {
        return Err(HlsDownloadError::Conversion("empty MP4".to_owned()));
    }
    Ok(Some((output, size)))
}
