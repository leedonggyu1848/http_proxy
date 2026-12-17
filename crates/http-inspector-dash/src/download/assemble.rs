//! Joins each track's initialization and media segments into one local file
//! and checks every resource against the declared container.

use std::fs::{File, OpenOptions};
use std::io::{self, BufWriter, Read as _, Seek as _, SeekFrom, Write as _};
use std::path::{Path, PathBuf};

use http_inspector_hls::media::{TsSyncWriter, copy_cached_segment, valid_fmp4};
use http_inspector_store::BodyStore;

use super::progress::SharedProgress;
use super::segments::fetched_path;
use super::types::{DashDownloadError, DashResource};
use crate::mpd::DashContainer;
use crate::plan::{DashSegmentRole, DashSegmentSource, DashTrackPlan};

/// Combined size limit of all assembled tracks (8 GiB).
pub(super) const MAX_TOTAL_BYTES: u64 = 8 * 1024 * 1024 * 1024;

/// One assembled elementary track ready for muxing.
pub(super) struct AssembledTrack {
    pub(super) path: PathBuf,
    pub(super) container: DashContainer,
}

/// Rejects tracks that cannot form a playable stream before anything is fetched.
pub(super) fn check_track(track: &DashTrackPlan) -> Result<(), DashDownloadError> {
    if track
        .segments
        .iter()
        .any(|seg| seg.role == DashSegmentRole::Whole)
    {
        if track.segments.len() != 1 {
            return Err(DashDownloadError::EmptyTrack(track.kind));
        }
        return Ok(());
    }
    if !track
        .segments
        .iter()
        .any(|seg| matches!(seg.role, DashSegmentRole::Media(_)))
    {
        return Err(DashDownloadError::EmptyTrack(track.kind));
    }
    let has_init = track
        .segments
        .first()
        .is_some_and(|seg| seg.role == DashSegmentRole::Init);
    if track.container == DashContainer::Fmp4 && !has_init {
        return Err(DashDownloadError::MissingInit(track.kind));
    }
    Ok(())
}

/// Writes track `track_index` to `<work_dir>/track<N>.<ext>`.
///
/// Returns `Ok(None)` when cancelled between segments.
pub(super) fn assemble_track(
    track_index: usize,
    track: &DashTrackPlan,
    work_dir: &Path,
    body_store: Option<&BodyStore>,
    shared: &SharedProgress,
    total: &mut u64,
) -> Result<Option<AssembledTrack>, DashDownloadError> {
    let io_error = |error: io::Error| DashDownloadError::Io(error.to_string());
    let extension = match track.container {
        DashContainer::Fmp4 => "mp4",
        DashContainer::MpegTs => "ts",
    };
    let path = work_dir.join(format!("track{track_index}.{extension}"));
    let mut file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(true)
        .open(&path)
        .map_err(io_error)?;
    let mut position = 0_u64;
    for (index, seg) in track.segments.iter().enumerate() {
        if shared.is_cancelled() {
            return Ok(None);
        }
        let resource = DashResource {
            track: track.kind,
            role: seg.role,
        };
        let mut writer = BufWriter::new(&mut file);
        let written = match track.container {
            DashContainer::Fmp4 => {
                let written = copy_resource(
                    seg_source(track_index, index, seg, work_dir),
                    body_store,
                    &mut writer,
                )
                .map_err(|error| read_error(resource, &seg.source, &error))?;
                writer.flush().map_err(io_error)?;
                drop(writer);
                let end = position
                    .checked_add(written)
                    .ok_or(DashDownloadError::TooLarge)?;
                let valid = match seg.role {
                    DashSegmentRole::Init => valid_fmp4(&mut file, position, end, true),
                    DashSegmentRole::Media(_) => valid_fmp4(&mut file, position, end, false),
                    DashSegmentRole::Whole => valid_whole_fmp4(&mut file, position, end),
                }
                .map_err(io_error)?;
                if !valid {
                    return Err(DashDownloadError::InvalidMedia { resource });
                }
                written
            }
            DashContainer::MpegTs => {
                let mut ts = TsSyncWriter::new(&mut writer);
                let copied = copy_resource(
                    seg_source(track_index, index, seg, work_dir),
                    body_store,
                    &mut ts,
                )
                .and_then(|_| ts.finish());
                if ts.is_rejected() {
                    return Err(DashDownloadError::InvalidMedia { resource });
                }
                let written = copied.map_err(|error| read_error(resource, &seg.source, &error))?;
                writer.flush().map_err(io_error)?;
                written
            }
        };
        if written == 0 {
            return Err(DashDownloadError::InvalidMedia { resource });
        }
        position += written;
        *total = total.saturating_add(written);
        if *total > MAX_TOTAL_BYTES {
            return Err(DashDownloadError::TooLarge);
        }
    }
    file.sync_all().map_err(io_error)?;
    Ok(Some(AssembledTrack {
        path,
        container: track.container,
    }))
}

/// Checks top-level ISO BMFF boxes for one self-contained MP4 file (`Whole`).
///
/// Accepts both fragmented (`ftyp`, `moov`, then `moof`+`mdat` pairs) and
/// progressive (`ftyp`, `moov` and `mdat` in either order) single-file
/// representations, rejecting truncated boxes, open-ended boxes, init-only
/// files, and fragment-only files. Leaves the cursor at `end`.
pub(super) fn valid_whole_fmp4(file: &mut File, start: u64, end: u64) -> io::Result<bool> {
    let mut pos = start;
    let mut saw_ftyp = false;
    let mut saw_moov = false;
    let mut saw_mdat = false;
    let mut fragmented = false;
    let mut open_fragment = false;
    while pos < end {
        if end - pos < 8 {
            return Ok(false);
        }
        file.seek(SeekFrom::Start(pos))?;
        let mut size = [0; 4];
        let mut kind = [0; 4];
        file.read_exact(&mut size)?;
        file.read_exact(&mut kind)?;
        let (length, minimum) = match u32::from_be_bytes(size) {
            1 if end - pos >= 16 => {
                let mut extended = [0; 8];
                file.read_exact(&mut extended)?;
                (u64::from_be_bytes(extended), 16)
            }
            0 | 1 => return Ok(false),
            n => (u64::from(n), 8),
        };
        if length < minimum || length > end - pos {
            return Ok(false);
        }
        match &kind {
            b"ftyp" if !saw_ftyp && !saw_moov && !saw_mdat && !fragmented => saw_ftyp = true,
            b"moov" if saw_ftyp && !saw_moov && !fragmented => saw_moov = true,
            b"moof" if saw_ftyp && saw_moov && !open_fragment => {
                fragmented = true;
                open_fragment = true;
            }
            b"mdat" if saw_ftyp => {
                if open_fragment {
                    open_fragment = false;
                } else if fragmented {
                    return Ok(false);
                }
                saw_mdat = true;
            }
            b"ftyp" | b"moov" | b"moof" | b"mdat" => return Ok(false),
            _ => {}
        }
        pos += length;
    }
    file.seek(SeekFrom::Start(end))?;
    Ok(saw_ftyp && saw_moov && saw_mdat && !open_fragment)
}

enum Source<'a> {
    Cached(&'a http_inspector_hls::CachedSegment),
    Fetched(PathBuf),
}

fn seg_source<'a>(
    track_index: usize,
    index: usize,
    seg: &'a crate::plan::DashSegmentPlan,
    work_dir: &Path,
) -> Source<'a> {
    match &seg.source {
        DashSegmentSource::Cached(cached) => Source::Cached(cached),
        DashSegmentSource::Fetch => Source::Fetched(fetched_path(work_dir, track_index, index)),
    }
}

fn copy_resource(
    source: Source<'_>,
    body_store: Option<&BodyStore>,
    output: &mut impl io::Write,
) -> io::Result<u64> {
    match source {
        Source::Cached(cached) => copy_cached_segment(cached, body_store, output),
        Source::Fetched(path) => io::copy(&mut io::BufReader::new(File::open(path)?), output),
    }
}

fn read_error(
    resource: DashResource,
    source: &DashSegmentSource,
    error: &io::Error,
) -> DashDownloadError {
    match source {
        DashSegmentSource::Cached(_) => DashDownloadError::CacheRead {
            resource,
            detail: error.to_string(),
        },
        DashSegmentSource::Fetch => {
            DashDownloadError::Io(format!("missing downloaded {resource}: {error}"))
        }
    }
}
