//! Muxes assembled local tracks into one MP4 with `ffmpeg`.
//!
//! Inputs are only the job's own files, named by this module, opened through
//! the `file` protocol with an explicit demuxer, so manifest-like or
//! redirecting bytes cannot make `ffmpeg` open URLs or other files. No URL,
//! header, or manifest-derived name is ever passed as an argument.

use std::ffi::OsString;
use std::io;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};

use http_inspector_hls::media::{FfmpegError, run_ffmpeg};
use tempfile::NamedTempFile;

use super::assemble::AssembledTrack;
use super::types::DashDownloadError;
use crate::mpd::{DashContainer, DashTrackKind};

/// Builds the argument list; split out so tests can check it without `ffmpeg`.
pub(super) fn arguments(
    primary: (&AssembledTrack, DashTrackKind),
    audio: Option<&AssembledTrack>,
    output: &Path,
) -> io::Result<Vec<OsString>> {
    let mut args: Vec<OsString> = ["-nostdin", "-hide_banner", "-v", "error", "-xerror", "-y"]
        .into_iter()
        .map(OsString::from)
        .collect();
    for input in std::iter::once(primary.0).chain(audio) {
        args.extend(input_arguments(input)?);
    }
    let (_, primary_kind) = primary;
    args.extend(["-map", "0:v:0"].map(OsString::from));
    match (primary_kind, audio) {
        (_, Some(_)) => args.extend(["-map", "1:a:0"].map(OsString::from)),
        // Muxed representations keep every audio stream they carry.
        (DashTrackKind::Muxed, None) => args.extend(["-map", "0:a?"].map(OsString::from)),
        (DashTrackKind::Video | DashTrackKind::Audio, None) => {}
    }
    args.extend(
        [
            "-dn",
            "-sn",
            "-c",
            "copy",
            "-movflags",
            "+faststart",
            "-abort_on",
            "empty_output",
            "-protocol_whitelist",
            "file",
            "-f",
            "mp4",
        ]
        .map(OsString::from),
    );
    args.push(file_url(output)?);
    Ok(args)
}

fn input_arguments(input: &AssembledTrack) -> io::Result<Vec<OsString>> {
    let demuxer: &[&str] = match input.container {
        // External data references would let the file name other files.
        DashContainer::Fmp4 => &["-f", "mov", "-enable_drefs", "0"],
        DashContainer::MpegTs => &["-f", "mpegts"],
    };
    let mut args: Vec<OsString> = ["-protocol_whitelist", "file"]
        .into_iter()
        .chain(demuxer.iter().copied())
        .map(OsString::from)
        .collect();
    args.push(OsString::from("-i"));
    args.push(file_url(&input.path)?);
    Ok(args)
}

/// `file:` plus the canonical path of a file this job created.
fn file_url(path: &Path) -> io::Result<OsString> {
    // If the output does not exist yet, canonicalize its directory.
    let canonical = if let Ok(path) = path.canonicalize() {
        path
    } else {
        let parent = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
        let name = path.file_name().ok_or(io::ErrorKind::InvalidInput)?;
        parent.canonicalize()?.join(name)
    };
    let mut url = OsString::from("file:");
    url.push(canonical);
    Ok(url)
}

/// Runs `ffmpeg`; `Ok(None)` after cancellation.
pub(super) fn mux(
    primary: (&AssembledTrack, DashTrackKind),
    audio: Option<&AssembledTrack>,
    work_dir: &Path,
    cancelled: &AtomicBool,
) -> Result<Option<(NamedTempFile, u64)>, DashDownloadError> {
    if cancelled.load(Ordering::Acquire) {
        return Ok(None);
    }
    let io_error = |error: io::Error| DashDownloadError::Io(error.to_string());
    let output = tempfile::Builder::new()
        .prefix("mux-")
        .suffix(".mp4")
        .tempfile_in(work_dir)
        .map_err(io_error)?;
    let mut command = Command::new("ffmpeg");
    command.args(arguments(primary, audio, output.path()).map_err(io_error)?);
    match run_ffmpeg(command, cancelled) {
        Ok(true) => {}
        Ok(false) => return Ok(None),
        Err(FfmpegError::Spawn(error)) if error.kind() == io::ErrorKind::NotFound => {
            return Err(DashDownloadError::FfmpegMissing);
        }
        Err(FfmpegError::Io(error)) => return Err(io_error(error)),
        Err(error) => return Err(DashDownloadError::Conversion(error.to_string())),
    }
    output.as_file().sync_all().map_err(io_error)?;
    let size = output.as_file().metadata().map_err(io_error)?.len();
    if size == 0 {
        return Err(DashDownloadError::Conversion("empty MP4".to_owned()));
    }
    Ok(Some((output, size)))
}
