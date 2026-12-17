//! Archive-aware planning: reading a captured MPD and matching captured segments.
//!
//! Segments that are not in the archive are planned as plain fetches. No
//! request headers are taken from captured traffic; manual credentials are
//! bound only to the HTTPS origin of the manifest itself.

use std::collections::{HashMap, HashSet};
use std::fmt;

use http::{Method, StatusCode};
use http_inspector_exchange::{
    BodySide, BodySource, Exchange, Outcome, ReadBodyOutcome, RecordId, SessionId,
};
use http_inspector_hls::{CachedSegment, HlsUrl, HttpScheme};
use http_inspector_store::{BodyStore, PreviewBodies, body_store};
use thiserror::Error;

use super::mpd::{
    DashContainer, DashManifest, DashParseError, DashRepresentation, DashSelection,
    DashSelectionError, DashTrackKind, MAX_MPD_BYTES, ManifestUse, parse_manifest,
};

const DASH_MIME_TYPE: &str = "application/dash+xml";
const FALLBACK_STEM: &str = "dash-stream";

/// Reports whether `record` is a completed `200 OK` GET response that looks like an MPD.
#[must_use]
pub fn is_dash_manifest_record(record: &Exchange) -> bool {
    if record.request().method() != Method::GET {
        return false;
    }
    let Outcome::Response(response) = record.outcome() else {
        return false;
    };
    if response.status() != StatusCode::OK {
        return false;
    }
    let mime_match = response
        .media_type()
        .is_some_and(|media| media.essence().eq_ignore_ascii_case(DASH_MIME_TYPE));
    let url_match = HlsUrl::parse_absolute(record.request().target())
        .is_ok_and(|url| url.extension().is_some_and(|ext| ext == "mpd"));
    mime_match || url_match
}

/// Reason a captured manifest could not be inspected.
#[derive(Clone, Copy, Debug, Eq, Error, PartialEq)]
pub enum DashInspectError {
    #[error("manifest URL is not an absolute HTTP(S) URL")]
    InvalidUrl,
    #[error("manifest response is not a complete 200 OK body")]
    IncompleteManifest,
    #[error("manifest is larger than {MAX_MPD_BYTES} bytes")]
    ManifestTooLarge,
    #[error("manifest body could not be decoded")]
    DecodeFailed,
    #[error(transparent)]
    Parse(#[from] DashParseError),
}

/// A parsed captured manifest and the selection offered by default.
#[derive(Clone)]
pub struct DashSessionPlan {
    pub source_record_id: RecordId,
    pub session: SessionId,
    pub source_url: HlsUrl,
    pub manifest: DashManifest,
    pub default_selection: DashSelection,
}

/// Reads and parses the manifest captured in `record`.
///
/// Reads the body via `BodySource`; call from a background worker rather than the UI thread.
pub fn inspect_dash_session(
    record: &Exchange,
    body_store: Option<&BodyStore>,
) -> Result<DashSessionPlan, DashInspectError> {
    inspect_session(record, body_store, ManifestUse::Manual).map(|(plan, _)| plan)
}

/// Inspects a captured playback snapshot.
///
/// A true second value identifies a live
/// window whose segments should only be saved from observed responses. The
/// parser never predicts future segments or fetches an updated manifest.
pub fn inspect_playback_session(
    record: &Exchange,
    body_store: Option<&BodyStore>,
) -> Result<(DashSessionPlan, bool), DashInspectError> {
    inspect_session(record, body_store, ManifestUse::Playback)
}

fn inspect_session(
    record: &Exchange,
    body_store: Option<&BodyStore>,
    usage: ManifestUse,
) -> Result<(DashSessionPlan, bool), DashInspectError> {
    let source_url = HlsUrl::parse_absolute(record.request().target())
        .map_err(|_| DashInspectError::InvalidUrl)?;
    let body = read_manifest(record, body_store)?;
    let (manifest, live) = parse_manifest(&source_url, &body, usage)?;
    let default_selection = manifest.default_selection();
    Ok((
        DashSessionPlan {
            source_record_id: record.id(),
            session: record.session(),
            source_url,
            manifest,
            default_selection,
        },
        live,
    ))
}

fn read_manifest(
    record: &Exchange,
    body_store: Option<&BodyStore>,
) -> Result<Vec<u8>, DashInspectError> {
    let Outcome::Response(response) = record.outcome() else {
        return Err(DashInspectError::IncompleteManifest);
    };
    if response.status() != StatusCode::OK {
        return Err(DashInspectError::IncompleteManifest);
    }
    let outcome = body_store.map_or_else(
        || PreviewBodies.read(record, BodySide::Response, MAX_MPD_BYTES),
        |store| store.read(record, BodySide::Response, MAX_MPD_BYTES),
    );
    match outcome {
        ReadBodyOutcome::Complete(bytes) => Ok(bytes),
        ReadBodyOutcome::TooLarge => Err(DashInspectError::ManifestTooLarge),
        ReadBodyOutcome::DecodeFailed => Err(DashInspectError::DecodeFailed),
        ReadBodyOutcome::Incomplete | ReadBodyOutcome::NotFound | ReadBodyOutcome::Unavailable => {
            Err(DashInspectError::IncompleteManifest)
        }
    }
}

/// Role of a planned resource within its track.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DashSegmentRole {
    Init,
    /// Media position in the presentation. Live templates may skip indices.
    Media(usize),
    /// Complete single-file representation (bare `BaseURL` or in-file `SegmentBase`),
    /// fetched once without a separate initialization segment.
    Whole,
}

/// Where a planned resource comes from.
#[derive(Clone)]
pub enum DashSegmentSource {
    /// A complete captured response in the same session.
    Cached(CachedSegment),
    /// Not captured; fetch with default safe headers (plus manual credentials, if approved).
    Fetch,
}

impl fmt::Debug for DashSegmentSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cached(cached) => f
                .debug_struct("Cached")
                .field("record_id", &cached.record_id)
                .field("observed_bytes", &cached.observed_bytes)
                .finish_non_exhaustive(),
            Self::Fetch => f.write_str("Fetch"),
        }
    }
}

/// One resource to obtain, in download order.
#[derive(Clone)]
pub struct DashSegmentPlan {
    pub role: DashSegmentRole,
    pub url: HlsUrl,
    pub duration_ms: Option<u64>,
    pub source: DashSegmentSource,
}

impl DashSegmentPlan {
    #[must_use]
    pub const fn is_cached(&self) -> bool {
        matches!(self.source, DashSegmentSource::Cached(_))
    }
}

impl fmt::Debug for DashSegmentPlan {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DashSegmentPlan")
            .field("role", &self.role)
            .field("duration_ms", &self.duration_ms)
            .field("cached", &self.is_cached())
            .finish_non_exhaustive()
    }
}

/// Ordered resources of one selected representation.
#[derive(Clone, Debug)]
pub struct DashTrackPlan {
    pub kind: DashTrackKind,
    /// Index into [`DashManifest::representations`].
    pub representation: usize,
    pub representation_id: String,
    pub container: DashContainer,
    /// Planned resources in download order: `[Whole]` for a single-file
    /// representation, or optional `Init` followed by `Media(0..n)`.
    pub segments: Vec<DashSegmentPlan>,
    pub cached_count: usize,
    pub missing_count: usize,
}

/// Download plan for one selection of a captured manifest.
#[derive(Clone)]
pub struct DashDownloadPlan {
    pub source_record_id: RecordId,
    /// The captured manifest URL; manual credentials are approved for its origin only.
    pub manifest_url: HlsUrl,
    pub primary: DashTrackPlan,
    pub audio: Option<DashTrackPlan>,
    pub suggested_file_name: String,
    pub cached_count: usize,
    pub missing_count: usize,
}

impl fmt::Debug for DashSessionPlan {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DashSessionPlan")
            .field("source_record_id", &self.source_record_id)
            .field("session", &self.session)
            .field("manifest", &self.manifest)
            .field("default_selection", &self.default_selection)
            .finish_non_exhaustive()
    }
}

impl fmt::Debug for DashDownloadPlan {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DashDownloadPlan")
            .field("source_record_id", &self.source_record_id)
            .field("primary", &self.primary)
            .field("audio", &self.audio)
            .field("suggested_file_name", &self.suggested_file_name)
            .field("cached_count", &self.cached_count)
            .field("missing_count", &self.missing_count)
            .finish_non_exhaustive()
    }
}

impl DashDownloadPlan {
    /// Selected tracks, primary first.
    pub fn tracks(&self) -> impl Iterator<Item = &DashTrackPlan> {
        std::iter::once(&self.primary).chain(self.audio.as_ref())
    }

    /// `https://authority` of the manifest when it is HTTPS and at least one
    /// resource still to fetch is on that same origin.
    ///
    /// Segment origins never choose where credentials go.
    #[must_use]
    pub fn manual_credentials_origin(&self) -> Option<String> {
        let url = &self.manifest_url;
        if url.scheme() != HttpScheme::Https {
            return None;
        }
        let origin = url.origin();
        self.tracks()
            .flat_map(|track| &track.segments)
            .any(|segment| !segment.is_cached() && segment.url.origin() == origin)
            .then(|| format!("https://{}", url.authority()))
    }
}

/// Plans `selection`, reusing complete captured segments from the manifest's session.
pub fn build_download_plan(
    session: &DashSessionPlan,
    selection: DashSelection,
    records: &[Exchange],
    body_store: Option<&BodyStore>,
) -> Result<DashDownloadPlan, DashSelectionError> {
    let manifest = &session.manifest;
    manifest.validate_selection(selection)?;
    let representation = |index: usize| {
        manifest
            .representations
            .get(index)
            .map(|rep| (index, rep))
            .ok_or(DashSelectionError::OutOfRange)
    };
    let primary = representation(selection.primary)?;
    let audio = selection.audio.map(representation).transpose()?;

    let wanted: HashSet<&HlsUrl> = std::iter::once(primary)
        .chain(audio)
        .flat_map(|(_, rep)| rep.init.iter().chain(&rep.segments))
        .map(|segment| &segment.url)
        .collect();
    let cached = collect_cached(session.session, records, &wanted, body_store);
    let primary = track_plan(primary, &cached);
    let audio = audio.map(|audio| track_plan(audio, &cached));
    let cached_count = primary.cached_count + audio.as_ref().map_or(0, |a| a.cached_count);
    let missing_count = primary.missing_count + audio.as_ref().map_or(0, |a| a.missing_count);
    let primary_rep = manifest
        .representations
        .get(selection.primary)
        .ok_or(DashSelectionError::OutOfRange)?;
    Ok(DashDownloadPlan {
        source_record_id: session.source_record_id,
        manifest_url: session.source_url.clone(),
        suggested_file_name: suggested_file_name(&session.source_url, primary_rep),
        primary,
        audio,
        cached_count,
        missing_count,
    })
}

/// Newest complete `200 OK` GET capture per wanted URL in `session`.
fn collect_cached(
    session: SessionId,
    records: &[Exchange],
    wanted: &HashSet<&HlsUrl>,
    body_store: Option<&BodyStore>,
) -> HashMap<HlsUrl, CachedSegment> {
    let mut cached = HashMap::new();
    for record in records.iter().rev() {
        if record.session() != session || record.request().method() != Method::GET {
            continue;
        }
        let Ok(url) = HlsUrl::parse_absolute(record.request().target()) else {
            continue;
        };
        if !wanted.contains(&url) || cached.contains_key(&url) {
            continue;
        }
        if let Some(segment) = CachedSegment::from_complete_response(record, body_store) {
            cached.insert(url, segment);
        }
    }
    cached
}

fn track_plan(
    (index, rep): (usize, &DashRepresentation),
    cached: &HashMap<HlsUrl, CachedSegment>,
) -> DashTrackPlan {
    let source = |url: &HlsUrl| {
        cached
            .get(url)
            .cloned()
            .map_or(DashSegmentSource::Fetch, DashSegmentSource::Cached)
    };
    let segments: Vec<DashSegmentPlan> = if rep.single_file {
        rep.segments
            .iter()
            .map(|segment| DashSegmentPlan {
                role: DashSegmentRole::Whole,
                url: segment.url.clone(),
                duration_ms: segment.duration_ms,
                source: source(&segment.url),
            })
            .collect()
    } else {
        rep.init
            .iter()
            .map(|init| DashSegmentPlan {
                role: DashSegmentRole::Init,
                url: init.url.clone(),
                duration_ms: None,
                source: source(&init.url),
            })
            .chain(rep.segments.iter().map(|segment| DashSegmentPlan {
                role: DashSegmentRole::Media(segment.index),
                url: segment.url.clone(),
                duration_ms: segment.duration_ms,
                source: source(&segment.url),
            }))
            .collect()
    };
    let cached_count = segments.iter().filter(|s| s.is_cached()).count();
    DashTrackPlan {
        kind: rep.kind,
        representation: index,
        representation_id: rep.id.clone(),
        container: rep.container,
        missing_count: segments.len() - cached_count,
        cached_count,
        segments,
    }
}

/// `<manifest stem>-<quality>.mp4`, sanitized to one path component.
fn suggested_file_name(source_url: &HlsUrl, primary: &DashRepresentation) -> String {
    let stem = source_url
        .last_path_segment()
        .map(|segment| segment.rsplit_once('.').map_or(segment, |(stem, _)| stem))
        .and_then(body_store::sanitize_file_name)
        .unwrap_or_else(|| FALLBACK_STEM.to_owned());
    let quality = primary
        .height
        .map(|height| format!("{height}p"))
        .or_else(|| body_store::sanitize_file_name(&primary.id));
    let candidate = match quality {
        Some(quality) if !quality.eq_ignore_ascii_case(&stem) => format!("{stem}-{quality}.mp4"),
        _ => format!("{stem}.mp4"),
    };
    body_store::sanitize_file_name(&candidate).unwrap_or_else(|| format!("{FALLBACK_STEM}.mp4"))
}

#[cfg(test)]
mod tests;
