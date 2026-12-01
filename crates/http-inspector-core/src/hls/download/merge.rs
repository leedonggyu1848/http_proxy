//! Playlist-order merge of cached and fetched segments into one `.ts` output,
//! decoding cached bodies within a size bound.

use std::fs::File;
use std::io::{self, Write as _};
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

fn write_segment_bytes(
    seg: &SegmentPlan,
    config: &HlsDownloadConfig,
    work_dir: &TempDir,
    writer: &mut impl io::Write,
) -> Result<(u64, SegmentStatus), HlsDownloadError> {
    match &seg.source {
        SegmentSource::Cached(cached) => {
            let bytes = copy_cached_segment(cached, config.body_store.as_ref(), writer).map_err(
                |error| HlsDownloadError::CacheRead {
                    segment_index: seg.segment.index,
                    segment_number: seg.segment.index + 1,
                    segment_name: segment_display_name(seg),
                    detail: error.to_string(),
                },
            )?;
            Ok((bytes, SegmentStatus::Cached))
        }
        SegmentSource::Fetch { .. } => {
            let path = segment_temp_path(work_dir.path(), seg.segment.index);
            let bytes = copy_file_to(&path, writer).map_err(|error| {
                HlsDownloadError::Io(format!(
                    "missing downloaded segment #{}: {error}",
                    seg.segment.index + 1
                ))
            })?;
            Ok((bytes, SegmentStatus::Done))
        }
    }
}

pub(super) fn merge_segments_in_order(
    config: &HlsDownloadConfig,
    work_dir: &TempDir,
    shared: &SharedProgress,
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
            if shared.cancelled.load(Ordering::Acquire) {
                return HlsDownloadOutcome::Cancelled;
            }
            match write_segment_bytes(seg, config, work_dir, &mut writer) {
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
    if shared.cancelled.load(Ordering::Acquire) {
        return HlsDownloadOutcome::Cancelled;
    }
    if let Err(error) = temp_output.as_file_mut().sync_all() {
        return HlsDownloadOutcome::Failed(HlsDownloadError::Io(error.to_string()));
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

fn copy_cached_segment(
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
    dir.join(format!("seg_{index:06}.ts"))
}

pub(super) fn segment_display_name(seg: &SegmentPlan) -> String {
    seg.segment
        .url
        .last_path_segment()
        .map_or_else(|| seg.segment.raw_uri.clone(), str::to_owned)
}
