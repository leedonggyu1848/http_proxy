//! Playlist-order merge of cached and fetched segments into one media output,
//! decoding cached bodies within a size bound.

use std::fs::File;
use std::io::{self, Read as _, Seek as _, SeekFrom, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

use http_inspector_encoding::{EmptyTokens, Encodings};
use http_inspector_exchange::{BodySide, Outcome};
use tempfile::{NamedTempFile, TempDir};

use super::super::plan::{CachedSegment, SegmentPlan, SegmentSource};
use super::progress::SharedProgress;
use super::types::{
    HlsDownloadConfig, HlsDownloadError, HlsDownloadOutcome, HlsDownloadSummary, SegmentStatus,
};
use http_inspector_store::{BodyStore, body_store};

const BROTLI_BUFFER: usize = 64 * 1024;
const MAX_DECODED_CACHED_BYTES: u64 = 512 * 1024 * 1024;

/// MPEG-TS packet size in bytes.
const TS_PACKET: usize = 188;
/// MPEG-TS sync byte that starts every packet.
const TS_SYNC_BYTE: u8 = 0x47;
/// Consecutive sync bytes (one per packet) required to accept an offset.
const TS_SYNC_PACKETS: usize = 3;
/// Largest leading prefix (for example a disguising image header) skipped.
const TS_SEARCH_WINDOW: usize = 4096;

/// Returns the first offset whose packet-aligned bytes carry the TS sync byte.
///
/// Offsets are tried in order, so a plain TS segment is accepted at offset 0.
/// Up to [`TS_SYNC_PACKETS`] packets are checked; a short buffer is judged by
/// the whole packets it holds, and less than one whole packet never matches.
fn find_sync_offset(buf: &[u8]) -> Option<usize> {
    let last = TS_SEARCH_WINDOW.min(buf.len().saturating_sub(1));
    (0..=last).find(|&offset| {
        let packets = ((buf.len() - offset) / TS_PACKET).min(TS_SYNC_PACKETS);
        packets >= 1 && (0..packets).all(|k| buf.get(offset + k * TS_PACKET) == Some(&TS_SYNC_BYTE))
    })
}

/// Writer that drops any bytes before the first MPEG-TS sync offset and passes
/// the rest through. It fails with `InvalidData` (and sets `rejected`) when no
/// sync offset exists in the leading bytes.
pub struct TsSyncWriter<'a, W: io::Write> {
    inner: &'a mut W,
    head: Vec<u8>,
    synced: bool,
    written: u64,
    rejected: bool,
}

impl<'a, W: io::Write> TsSyncWriter<'a, W> {
    /// Wraps `inner`; call [`Self::finish`] after the last write.
    pub const fn new(inner: &'a mut W) -> Self {
        Self {
            inner,
            head: Vec::new(),
            synced: false,
            written: 0,
            rejected: false,
        }
    }

    fn not_ts_error(&mut self) -> io::Error {
        self.rejected = true;
        io::Error::new(io::ErrorKind::InvalidData, "no MPEG-TS sync pattern found")
    }

    fn sync_and_flush_head(&mut self) -> io::Result<()> {
        let Some(offset) = find_sync_offset(&self.head) else {
            return Err(self.not_ts_error());
        };
        let head = std::mem::take(&mut self.head);
        let payload = head.get(offset..).unwrap_or_default();
        self.inner.write_all(payload)?;
        self.written = self
            .written
            .saturating_add(u64::try_from(payload.len()).unwrap_or(u64::MAX));
        self.synced = true;
        Ok(())
    }

    /// Reports whether the input was rejected as not MPEG-TS.
    #[must_use]
    pub const fn is_rejected(&self) -> bool {
        self.rejected
    }

    /// Judges segments shorter than the search window; returns bytes written.
    ///
    /// # Errors
    ///
    /// Fails with `InvalidData` when no sync offset was found.
    pub fn finish(&mut self) -> io::Result<u64> {
        if !self.synced {
            self.sync_and_flush_head()?;
        }
        Ok(self.written)
    }
}

impl<W: io::Write> io::Write for TsSyncWriter<'_, W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.synced {
            self.inner.write_all(buf)?;
            self.written = self
                .written
                .saturating_add(u64::try_from(buf.len()).unwrap_or(u64::MAX));
            return Ok(buf.len());
        }
        self.head.extend_from_slice(buf);
        if self.head.len() >= TS_SEARCH_WINDOW + TS_SYNC_PACKETS * TS_PACKET {
            self.sync_and_flush_head()?;
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        if self.synced {
            self.inner.flush()?;
        }
        Ok(())
    }
}

/// Checks the top-level ISO BMFF boxes of `file` in `start..end`.
///
/// An initialization segment (`init`) needs `ftyp` then `moov`; a media segment
/// needs complete `moof`+`mdat` pairs. Payloads are skipped by seeking, so even
/// large `mdat` boxes need no extra buffering. Leaves the cursor at `end`.
///
/// # Errors
///
/// Returns read and seek errors from `file`.
pub fn valid_fmp4(file: &mut File, start: u64, end: u64, init: bool) -> io::Result<bool> {
    let mut pos = start;
    let mut header = false;
    let mut complete = false;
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
            // An open-ended box would swallow subsequent segments.
            0 => return Ok(false),
            1 if end - pos >= 16 => {
                let mut extended = [0; 8];
                file.read_exact(&mut extended)?;
                (u64::from_be_bytes(extended), 16)
            }
            n => (u64::from(n), 8),
        };
        if length < minimum || length > end - pos {
            return Ok(false);
        }
        match &kind {
            b"ftyp" if init => header = true,
            b"moov" if init && header => complete = true,
            b"moof" if !init && !header => header = true,
            b"mdat" if !init && header => {
                header = false;
                complete = true;
            }
            b"ftyp" | b"moov" | b"moof" | b"mdat" => return Ok(false),
            _ => {}
        }
        pos += length;
    }
    file.seek(SeekFrom::Start(end))?;
    Ok(complete && (init || !header))
}

fn copy_segment(
    seg: &SegmentPlan,
    config: &HlsDownloadConfig,
    work_dir: &TempDir,
    writer: &mut impl io::Write,
) -> io::Result<u64> {
    let mut checked = config.policy.writer(work_dir.path(), writer);
    match &seg.source {
        SegmentSource::Cached(cached) => {
            copy_cached_segment(cached, config.body_store.as_ref(), &mut checked)
        }
        SegmentSource::Fetch { .. } => {
            let path = segment_temp_path(work_dir.path(), seg.segment.index);
            copy_file_to(&path, &mut checked)
        }
    }
}

fn write_segment_bytes(
    seg: &SegmentPlan,
    config: &HlsDownloadConfig,
    work_dir: &TempDir,
    writer: &mut io::BufWriter<&mut File>,
    start: u64,
) -> Result<(u64, SegmentStatus), HlsDownloadError> {
    let result = if config.plan.playlist.init_map.is_some() {
        let copied = copy_segment(seg, config, work_dir, writer);
        if let Ok(bytes) = copied {
            writer
                .flush()
                .map_err(|e| HlsDownloadError::Io(e.to_string()))?;
            if !valid_fmp4(
                writer.get_mut(),
                start,
                start + bytes,
                seg.segment.index == 0,
            )
            .map_err(|e| HlsDownloadError::Io(e.to_string()))?
            {
                return Err(HlsDownloadError::InvalidFmp4(segment_display_name(
                    seg, config,
                )));
            }
        }
        copied
    } else {
        let mut ts_writer = TsSyncWriter::new(writer);
        let result =
            copy_segment(seg, config, work_dir, &mut ts_writer).and_then(|_| ts_writer.finish());
        if ts_writer.rejected {
            return Err(HlsDownloadError::NotMpegTs {
                segment_index: seg.segment.index,
                segment_number: seg.segment.index + 1,
                segment_name: segment_display_name(seg, config),
            });
        }
        result
    };
    let status = match &seg.source {
        SegmentSource::Cached(_) => SegmentStatus::Cached,
        SegmentSource::Fetch { .. } => SegmentStatus::Done,
    };
    match result {
        Ok(written) => Ok((written, status)),
        Err(error) => Err(match &seg.source {
            SegmentSource::Cached(_) => HlsDownloadError::CacheRead {
                segment_index: seg.segment.index,
                segment_number: seg.segment.index + 1,
                segment_name: segment_display_name(seg, config),
                detail: error.to_string(),
            },
            SegmentSource::Fetch { .. } => HlsDownloadError::Io(format!(
                "missing downloaded segment #{}: {error}",
                seg.segment.index + 1
            )),
        }),
    }
}

pub(super) fn merge_segments_in_order(
    config: &HlsDownloadConfig,
    work_dir: &TempDir,
    shared: &SharedProgress,
    notify: &dyn Fn(),
) -> HlsDownloadOutcome {
    let mut temp_output = match NamedTempFile::new_in(&config.output_directory) {
        Ok(file) => file,
        Err(error) => {
            return HlsDownloadOutcome::Failed(HlsDownloadError::Io(format!(
                "could not create output file: {error}"
            )));
        }
    };

    let mut total_bytes: u64 = 0;
    let mut merged_count: usize = 0;

    {
        let mut writer = io::BufWriter::new(temp_output.as_file_mut());
        for seg in &config.plan.segments {
            if !shared.pause.before_assembly(&shared.cancelled) {
                return HlsDownloadOutcome::Cancelled;
            }
            match write_segment_bytes(seg, config, work_dir, &mut writer, total_bytes) {
                Ok((bytes, final_status)) => {
                    total_bytes = total_bytes.saturating_add(bytes);
                    merged_count += 1;
                    shared.set_segment_status(seg.segment.index, final_status);
                }
                Err(error) => return HlsDownloadOutcome::Failed(error),
            }
        }
        if let Err(error) = writer.flush() {
            return HlsDownloadOutcome::Failed(HlsDownloadError::Io(error.to_string()));
        }
    }

    if merged_count != config.plan.segments.len() {
        return HlsDownloadOutcome::Failed(HlsDownloadError::Io(
            "segment count mismatch during merge".to_owned(),
        ));
    }
    if !shared.pause.before_assembly(&shared.cancelled) {
        return HlsDownloadOutcome::Cancelled;
    }
    if let Err(error) = temp_output.as_file_mut().sync_all() {
        return HlsDownloadOutcome::Failed(HlsDownloadError::Io(error.to_string()));
    }

    if config.plan.convert_to_mp4 {
        if let Err(error) = config.policy.check_space(work_dir.path(), total_bytes) {
            return HlsDownloadOutcome::Failed(HlsDownloadError::Io(error.to_string()));
        }
        shared.set_phase(super::types::HlsDownloadPhase::Converting);
        notify();
        match super::mp4::convert(&temp_output, work_dir, &shared.cancelled) {
            Ok(Some((file, size))) => {
                temp_output = file;
                total_bytes = size;
            }
            Ok(None) => return HlsDownloadOutcome::Cancelled,
            Err(error) => return HlsDownloadOutcome::Failed(error),
        }
    }
    if shared.cancelled.load(Ordering::Acquire) {
        return HlsDownloadOutcome::Cancelled;
    }
    let path = match body_store::persist_unique_file(
        temp_output,
        &config.output_directory,
        &config.plan.suggested_file_name,
    ) {
        Ok(path) => path,
        Err(error) => {
            return HlsDownloadOutcome::Failed(HlsDownloadError::Io(format!(
                "could not publish output file: {error}"
            )));
        }
    };

    HlsDownloadOutcome::Completed(HlsDownloadSummary {
        path,
        total_bytes,
        total_segments: config.plan.segments.len(),
        reused_segments: config.plan.cached_count,
        downloaded_segments: config.plan.missing_count,
    })
}

/// Writes the decoded body of a captured, complete response to `output`.
///
/// # Errors
///
/// Fails when the body is unavailable, decoding fails, or the decoded body
/// exceeds 512 MiB.
pub fn copy_cached_segment(
    cached: &CachedSegment,
    body_store: Option<&BodyStore>,
    output: &mut impl io::Write,
) -> io::Result<u64> {
    if let Outcome::Response(response) = cached.exchange.outcome()
        && let Some(snapshot) = response.body().snapshot()
        && snapshot.is_complete()
    {
        return write_decoded_bytes(snapshot.bytes(), &cached.encodings, output);
    }
    let store = body_store.ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            "body store unavailable for cached segment",
        )
    })?;
    store.copy_complete_decoded_to(
        cached.record_id,
        BodySide::Response,
        &cached.encodings,
        output,
    )
}

fn write_decoded_bytes(
    bytes: &[u8],
    encodings: &[String],
    output: &mut impl io::Write,
) -> io::Result<u64> {
    use std::io::Read as _;
    let decode = Encodings::parse(encodings.iter().map(String::as_str), EmptyTokens::Skip)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error.to_string()))?;
    if decode.is_empty() {
        output.write_all(bytes)?;
        return Ok(u64::try_from(bytes.len()).unwrap_or(u64::MAX));
    }
    let probe = MAX_DECODED_CACHED_BYTES.saturating_add(1);
    let mut reader = decode.reader(bytes, probe, BROTLI_BUFFER)?.take(probe);
    let written = io::copy(&mut reader, output)?;
    if written > MAX_DECODED_CACHED_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "decoded cached segment exceeded maximum size",
        ));
    }
    Ok(written)
}

fn copy_file_to(path: &Path, output: &mut impl io::Write) -> io::Result<u64> {
    let mut input = io::BufReader::new(File::open(path)?);
    io::copy(&mut input, output)
}

pub(super) fn segment_temp_path(dir: &Path, index: usize) -> PathBuf {
    dir.join(format!("seg_{index:06}.part"))
}

pub(super) fn segment_display_name(seg: &SegmentPlan, config: &HlsDownloadConfig) -> String {
    if config.policy.is_automatic() {
        return format!("segment-{}", seg.segment.index + 1);
    }
    seg.segment
        .url
        .last_path_segment()
        .map_or_else(|| seg.segment.raw_uri.clone(), str::to_owned)
}

#[cfg(test)]
mod tests;
