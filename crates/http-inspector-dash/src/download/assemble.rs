//! Joins each track's initialization and media segments into one local file
//! and checks every resource against the declared container.

use std::fs::{File, OpenOptions};
use std::io::{self, BufWriter, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use http_inspector_hls::media::{TsSyncWriter, copy_cached_segment, valid_fmp4, valid_whole_fmp4};
use http_inspector_store::BodyStore;

use super::progress::SharedProgress;
use super::segments::fetched_path;
use super::types::{DashDownloadConfig, DashDownloadError, DashResource};
use crate::mpd::DashContainer;
use crate::plan::{DashSegmentRole, DashSegmentSource, DashTrackPlan};

/// Combined size limit of all assembled tracks (8 GiB).
pub(super) const MAX_TOTAL_BYTES: u64 = 8 * 1024 * 1024 * 1024;
/// Maximum bytes written before re-checking the cancellation flag.
pub(super) const CANCEL_CHUNK_BYTES: usize = 64 * 1024;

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
/// Returns `Ok(None)` when cancelled before, during, or after copying any
/// resource.
pub(super) fn assemble_track(
    track_index: usize,
    track: &DashTrackPlan,
    work_dir: &Path,
    config: &DashDownloadConfig,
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
    let assembler = TrackAssembler {
        track_index,
        track,
        work_dir,
        config,
        cancelled: shared.control.cancellation_flag(),
    };
    let mut position = 0_u64;
    for (index, seg) in track.segments.iter().enumerate() {
        if !shared.control.before_assembly() {
            return Ok(None);
        }
        let Some(written) = assembler.append_segment(&mut file, position, index, seg)? else {
            return Ok(None);
        };
        if written == 0 {
            return Err(DashDownloadError::InvalidMedia {
                resource: DashResource {
                    track: track.kind,
                    role: seg.role,
                },
            });
        }
        position += written;
        *total = total.saturating_add(written);
        if *total > MAX_TOTAL_BYTES {
            return Err(DashDownloadError::TooLarge);
        }
    }
    if shared.control.is_cancelled() {
        return Ok(None);
    }
    file.sync_all().map_err(io_error)?;
    Ok(Some(AssembledTrack {
        path,
        container: track.container,
    }))
}

struct TrackAssembler<'a> {
    track_index: usize,
    track: &'a DashTrackPlan,
    work_dir: &'a Path,
    config: &'a DashDownloadConfig,
    cancelled: &'a AtomicBool,
}

impl TrackAssembler<'_> {
    fn append_segment(
        &self,
        file: &mut File,
        position: u64,
        index: usize,
        seg: &crate::plan::DashSegmentPlan,
    ) -> Result<Option<u64>, DashDownloadError> {
        if self.cancelled.load(Ordering::Acquire) {
            return Ok(None);
        }
        let io_error = |error: io::Error| DashDownloadError::Io(error.to_string());
        let resource = DashResource {
            track: self.track.kind,
            role: seg.role,
        };
        let source = seg_source(self.track_index, index, seg, self.work_dir);
        let mut writer = self
            .config
            .policy()
            .writer(self.work_dir, BufWriter::new(&mut *file));
        let body_store = self.config.body_store.as_ref();
        match self.track.container {
            DashContainer::Fmp4 => {
                let Some(written) =
                    copy_resource_cancellable(source, body_store, &mut writer, self.cancelled)
                        .map_err(|error| read_error(resource, &seg.source, &error))?
                else {
                    return Ok(None);
                };
                writer.flush().map_err(io_error)?;
                drop(writer);
                if self.cancelled.load(Ordering::Acquire) {
                    return Ok(None);
                }
                let end = position
                    .checked_add(written)
                    .ok_or(DashDownloadError::TooLarge)?;
                let valid = match seg.role {
                    DashSegmentRole::Init => valid_fmp4(file, position, end, true),
                    DashSegmentRole::Media(_) => valid_fmp4(file, position, end, false),
                    DashSegmentRole::Whole => valid_whole_fmp4(file, position, end),
                }
                .map_err(io_error)?;
                if !valid {
                    return Err(DashDownloadError::InvalidMedia { resource });
                }
                Ok(Some(written))
            }
            DashContainer::MpegTs => {
                let mut ts = TsSyncWriter::new(&mut writer);
                let copied = copy_resource_cancellable(source, body_store, &mut ts, self.cancelled);
                if self.cancelled.load(Ordering::Acquire) {
                    return Ok(None);
                }
                let copied = match copied {
                    Ok(Some(_)) => ts.finish(),
                    Ok(None) => return Ok(None),
                    Err(error) => Err(error),
                };
                if ts.is_rejected() {
                    return Err(DashDownloadError::InvalidMedia { resource });
                }
                let written = copied.map_err(|error| read_error(resource, &seg.source, &error))?;
                writer.flush().map_err(io_error)?;
                Ok(Some(written))
            }
        }
    }
}

pub(super) enum Source<'a> {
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

/// Limits each underlying `write` to [`CANCEL_CHUNK_BYTES`] and stops with a
/// non-`Interrupted` error once `cancelled` is set so `write_all` and
/// `io::copy` exit promptly instead of retrying.
pub(super) struct CancellableWriter<'a, W> {
    inner: &'a mut W,
    cancelled: &'a AtomicBool,
    aborted: bool,
}

impl<'a, W> CancellableWriter<'a, W> {
    pub(super) const fn new(inner: &'a mut W, cancelled: &'a AtomicBool) -> Self {
        Self {
            inner,
            cancelled,
            aborted: false,
        }
    }

    pub(super) const fn is_aborted(&self) -> bool {
        self.aborted
    }
}

impl<W: io::Write> io::Write for CancellableWriter<'_, W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.cancelled.load(Ordering::Acquire) {
            self.aborted = true;
            return Err(io::Error::other("cancelled"));
        }
        let chunk = buf.get(..buf.len().min(CANCEL_CHUNK_BYTES)).unwrap_or(buf);
        self.inner.write(chunk)
    }

    fn flush(&mut self) -> io::Result<()> {
        if self.cancelled.load(Ordering::Acquire) {
            self.aborted = true;
            return Err(io::Error::other("cancelled"));
        }
        self.inner.flush()
    }
}

/// Copies `source` into `output`, checking `cancelled` every chunk.
///
/// Returns `Ok(None)` when cancelled mid-copy.
pub(super) fn copy_resource_cancellable(
    source: Source<'_>,
    body_store: Option<&BodyStore>,
    output: &mut impl io::Write,
    cancelled: &AtomicBool,
) -> io::Result<Option<u64>> {
    let mut writer = CancellableWriter::new(output, cancelled);
    let result = match source {
        Source::Cached(cached) => copy_cached_segment(cached, body_store, &mut writer),
        Source::Fetched(path) => io::copy(&mut io::BufReader::new(File::open(path)?), &mut writer),
    };
    if writer.is_aborted() || cancelled.load(Ordering::Acquire) {
        return Ok(None);
    }
    result.map(Some)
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
