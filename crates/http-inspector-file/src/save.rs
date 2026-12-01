//! Save destinations and file writes shared by the UI and other front ends.

use std::fmt;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::{ExistingFile, publish};

static NEXT_FILE: AtomicU64 = AtomicU64::new(0);

/// Folder name prefix for one bulk body save.
pub const BODIES_FOLDER_PREFIX: &str = "http-inspector-bodies";

/// Cause of the error returned when the chosen save directory does not exist.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MissingSaveDirectory;

impl fmt::Display for MissingSaveDirectory {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("Choose an existing save directory in the Save menu")
    }
}

impl std::error::Error for MissingSaveDirectory {}

/// Reports whether `error` came from a missing save directory.
#[must_use]
pub fn is_missing_directory(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::NotADirectory
        && error
            .get_ref()
            .is_some_and(<dyn std::error::Error + Send + Sync>::is::<MissingSaveDirectory>)
}

/// Returns `directory` when it exists and is a directory.
///
/// # Errors
///
/// Returns an error for which [`is_missing_directory`] is true otherwise.
pub fn existing_directory(directory: &Path) -> io::Result<PathBuf> {
    if directory.is_dir() {
        Ok(directory.to_path_buf())
    } else {
        Err(io::Error::new(
            io::ErrorKind::NotADirectory,
            MissingSaveDirectory,
        ))
    }
}

/// Returns a new file path inside the existing `directory`.
///
/// The name is `{prefix}-{seconds}-{nanoseconds}-{pid}-{sequence}.{extension}`,
/// so calls in one process never repeat a name.
///
/// # Errors
///
/// Returns an error if `directory` is missing or the clock is before the Unix epoch.
pub fn unique_file_path(directory: &Path, prefix: &str, extension: &str) -> io::Result<PathBuf> {
    let directory = existing_directory(directory)?;
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(io::Error::other)?;
    let sequence = NEXT_FILE.fetch_add(1, Ordering::Relaxed);
    Ok(directory.join(format!(
        "{prefix}-{}-{:09}-{}-{sequence}.{extension}",
        timestamp.as_secs(),
        timestamp.subsec_nanos(),
        std::process::id(),
    )))
}

/// Returns an unused folder path inside `directory` for one bulk save.
///
/// The folder is not created.
#[must_use]
pub fn new_folder_path(directory: &Path, prefix: &str) -> PathBuf {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs());
    let base = format!("{prefix}-{seconds}");
    (0..10_000)
        .map(|attempt| {
            if attempt == 0 {
                directory.join(&base)
            } else {
                directory.join(format!("{base}-{attempt}"))
            }
        })
        .find(|path| !path.exists())
        .unwrap_or_else(|| directory.join(base))
}

/// Writes `bytes` to a new file at `path`, keeping any existing file.
///
/// # Errors
///
/// Returns an error if the file exists or cannot be written.
pub fn save_bytes_new(path: &Path, bytes: &[u8]) -> io::Result<()> {
    publish(path, ExistingFile::Preserve, |file| {
        file.write_all(bytes)?;
        file.flush()
    })
}

/// Encodes 8-bit RGBA pixels as a PNG at `path`, keeping any existing file.
///
/// # Errors
///
/// Returns an error if the file exists, the pixel data does not match the
/// size, or the file cannot be written.
pub fn save_rgba_png(path: &Path, width: u32, height: u32, rgba: &[u8]) -> io::Result<()> {
    publish(path, ExistingFile::Preserve, |file| {
        let mut encoder = png::Encoder::new(&mut *file, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().map_err(io::Error::other)?;
        writer.write_image_data(rgba).map_err(io::Error::other)?;
        writer.finish().map_err(io::Error::other)?;
        file.flush()
    })
}

#[cfg(test)]
mod tests;
