//! Session-level HLS inspection: matching variants, cached segments, and Chrome reference requests.

mod model;

use std::collections::{HashMap, HashSet};

use http::{Method, StatusCode};
use http_inspector_encoding::{EmptyTokens, Encodings};
use http_inspector_exchange::{
    BodyLifecycle, BodySide, BodySource, Exchange, MediaType, Outcome, ReadBodyOutcome,
};

use super::headers::{SafeRequestHeaders, is_chrome_request};
use super::playlist::{MAX_PLAYLIST_BYTES, MediaPlaylist, Playlist, VariantStream, parse_playlist};
use super::url::{HlsUrl, Origin};
use http_inspector_store::{BodyStore, PreviewBodies, body_store};

pub use model::{
    CachedSegment, HlsBlockedReason, HlsInspectError, HlsSessionPlan, HlsVariantEntry,
    MediaDownloadPlan, ReferenceRequest, SegmentPlan, SegmentSource, VariantMediaState,
};

const HLS_MIME_TYPES: &[&str] = &[
    "application/vnd.apple.mpegurl",
    "application/x-mpegurl",
    "audio/mpegurl",
    "audio/x-mpegurl",
];

/// Reports whether `record` is a completed `200 OK` GET response that looks like an HLS playlist.
#[must_use]
pub fn is_hls_playlist_record(record: &Exchange) -> bool {
    if record.request().method() != Method::GET {
        return false;
    }
    let Outcome::Response(response) = record.outcome() else {
        return false;
    };
    if response.status() != StatusCode::OK {
        return false;
    }
    let mime_match = response.media_type().is_some_and(is_hls_media_type);
    let url_match =
        HlsUrl::parse_absolute(record.request().target()).is_ok_and(|url| url.is_m3u8_playlist());
    mime_match || url_match
}

fn is_hls_media_type(media_type: &MediaType) -> bool {
    HLS_MIME_TYPES
        .iter()
        .any(|candidate| media_type.essence().eq_ignore_ascii_case(candidate))
}

/// Inspects `playlist_record` against the current session `records` and optional `body_store`.
///
/// Reads playlist bodies via `BodySource`; call from a background worker rather than the UI thread.
pub fn inspect_hls_session(
    playlist_record: &Exchange,
    records: &[Exchange],
    body_store: Option<&BodyStore>,
) -> Result<HlsSessionPlan, HlsInspectError> {
    let source_url = HlsUrl::parse_absolute(playlist_record.request().target())?;
    let text = read_playlist_text(playlist_record, body_store)?;
    let parsed = parse_playlist(&source_url, &text)?;
    let session = playlist_record.session();
    let session_records: Vec<&Exchange> = records
        .iter()
        .filter(|record| record.session() == session)
        .collect();

    match parsed {
        Playlist::Master(master) => {
            let variants: Vec<HlsVariantEntry> = master
                .variants
                .iter()
                .map(|variant| inspect_variant(variant, &source_url, &session_records, body_store))
                .collect();
            let default_variant = pick_default_variant(&variants);
            Ok(HlsSessionPlan {
                source_record_id: playlist_record.id(),
                source_url,
                is_master: true,
                variants,
                default_variant,
            })
        }
        Playlist::Media(media) => {
            let plan = build_media_plan(media, &source_url, None, &session_records, body_store);
            let entry = HlsVariantEntry {
                quality_label: source_url
                    .last_path_segment()
                    .unwrap_or("Media playlist")
                    .to_owned(),
                bandwidth_label: "—".to_owned(),
                resolution: None,
                codecs: None,
                playlist_url: source_url.clone(),
                playlist_record_id: Some(playlist_record.id()),
                state: VariantMediaState::Ready(Box::new(plan)),
            };
            Ok(HlsSessionPlan {
                source_record_id: playlist_record.id(),
                source_url,
                is_master: false,
                variants: vec![entry],
                default_variant: 0,
            })
        }
    }
}

fn pick_default_variant(variants: &[HlsVariantEntry]) -> usize {
    variants
        .iter()
        .position(HlsVariantEntry::can_download)
        .or_else(|| {
            variants
                .iter()
                .position(|variant| variant.media().is_some())
        })
        .unwrap_or(0)
}

fn inspect_variant(
    variant: &VariantStream,
    source_url: &HlsUrl,
    session_records: &[&Exchange],
    body_store: Option<&BodyStore>,
) -> HlsVariantEntry {
    let quality_label = variant.quality_label();
    let matched_record = find_captured_playlist(session_records, &variant.url, body_store);
    let (playlist_record_id, state) = matched_record.map_or_else(
        || (None, VariantMediaState::NotCaptured),
        |record| {
            let parsed = read_playlist_text(record, body_store).and_then(|text| {
                parse_playlist(&variant.url, &text).map_err(HlsInspectError::from)
            });
            let state = match parsed {
                Ok(Playlist::Media(media)) => VariantMediaState::Ready(Box::new(build_media_plan(
                    media,
                    source_url,
                    Some(&quality_label),
                    session_records,
                    body_store,
                ))),
                Ok(Playlist::Master(_)) => VariantMediaState::Failed(
                    "Nested master playlists are not supported".to_owned(),
                ),
                Err(error) => VariantMediaState::Failed(error.to_string()),
            };
            (Some(record.id()), state)
        },
    );

    HlsVariantEntry {
        quality_label,
        bandwidth_label: variant.bandwidth_label(),
        resolution: variant.resolution.clone(),
        codecs: variant.codecs.clone(),
        playlist_url: variant.url.clone(),
        playlist_record_id,
        state,
    }
}

fn find_captured_playlist<'a>(
    session_records: &[&'a Exchange],
    target_url: &HlsUrl,
    body_store: Option<&BodyStore>,
) -> Option<&'a Exchange> {
    session_records.iter().rev().copied().find(|record| {
        record.request().method() == Method::GET
            && is_complete_ok_response(record, body_store)
            && HlsUrl::parse_absolute(record.request().target()).is_ok_and(|url| &url == target_url)
    })
}

fn build_media_plan(
    playlist: MediaPlaylist,
    source_url: &HlsUrl,
    variant_label: Option<&str>,
    session_records: &[&Exchange],
    body_store: Option<&BodyStore>,
) -> MediaDownloadPlan {
    let mut segment_urls: HashSet<&HlsUrl> = playlist.segments.iter().map(|s| &s.url).collect();
    let reference = find_reference_request(session_records, &segment_urls);
    // A shared init file alone cannot identify which quality Chrome played.
    if let Some(init) = &playlist.init_map {
        segment_urls.insert(&init.url);
    }
    let cached_by_url =
        CachedSegment::collect_latest(session_records.iter().copied(), &segment_urls, body_store);
    let origin_headers = collect_same_origin_headers(session_records, &segment_urls);

    let name = suggested_output_filename(source_url, &playlist, variant_label);
    let mut plan = MediaDownloadPlan::with_sources(playlist, &cached_by_url, name, |url| {
        headers_for_segment(&url.origin(), reference.as_ref(), &origin_headers)
    });
    plan.blocked = compute_blocked_reason(&plan.playlist, reference.as_ref());
    plan.reference = reference;
    plan
}

impl MediaDownloadPlan {
    /// Plans observed playback without a browser reference or captured headers.
    /// Callers restrict automatic requests to the origins seen during playback.
    #[must_use]
    pub fn for_playback(
        playlist: MediaPlaylist,
        cached: &HashMap<HlsUrl, CachedSegment>,
        suggested_file_name: String,
    ) -> Self {
        Self::with_sources(playlist, cached, suggested_file_name, |_| {
            SafeRequestHeaders::default()
        })
    }

    fn with_sources(
        playlist: MediaPlaylist,
        cached: &HashMap<HlsUrl, CachedSegment>,
        suggested_file_name: String,
        headers: impl Fn(&HlsUrl) -> SafeRequestHeaders,
    ) -> Self {
        let segments: Vec<_> = playlist
            .resources()
            .cloned()
            .enumerate()
            .map(|(index, mut segment)| {
                segment.index = index;
                let source = cached.get(&segment.url).cloned().map_or_else(
                    || SegmentSource::Fetch {
                        headers: headers(&segment.url),
                    },
                    SegmentSource::Cached,
                );
                SegmentPlan { segment, source }
            })
            .collect();
        let cached_count = segments.iter().filter(|s| s.is_cached()).count();
        Self {
            cached_count,
            missing_count: segments.len() - cached_count,
            convert_to_mp4: playlist.init_map.is_none(),
            playlist,
            segments,
            suggested_file_name,
            reference: None,
            blocked: None,
        }
    }
}

fn compute_blocked_reason(
    playlist: &MediaPlaylist,
    reference: Option<&ReferenceRequest>,
) -> Option<HlsBlockedReason> {
    if let Some(unsupported) = &playlist.unsupported {
        return Some(HlsBlockedReason::Unsupported(unsupported.clone()));
    }
    if playlist.segments.is_empty() {
        return Some(HlsBlockedReason::NoSegments);
    }
    if reference.is_none() {
        return Some(HlsBlockedReason::MissingChromeSegmentRequest);
    }
    None
}

fn find_reference_request(
    session_records: &[&Exchange],
    segment_urls: &HashSet<&HlsUrl>,
) -> Option<ReferenceRequest> {
    let mut fallback: Option<(&Exchange, HlsUrl)> = None;
    for &record in session_records.iter().rev() {
        let Some(url) = chrome_segment_url(record, segment_urls) else {
            continue;
        };
        if matches!(
            record.outcome(),
            Outcome::Response(response) if response.status() == StatusCode::OK
        ) {
            return Some(build_reference_request(record, url));
        }
        if fallback.is_none() {
            fallback = Some((record, url));
        }
    }
    fallback.map(|(record, url)| build_reference_request(record, url))
}

fn chrome_segment_url(record: &Exchange, segment_urls: &HashSet<&HlsUrl>) -> Option<HlsUrl> {
    if record.replay_of().is_some()
        || record.request().method() != Method::GET
        || !is_chrome_request(record)
    {
        return None;
    }
    let url = HlsUrl::parse_absolute(record.request().target()).ok()?;
    segment_urls.contains(&url).then_some(url)
}

fn build_reference_request(record: &Exchange, url: HlsUrl) -> ReferenceRequest {
    let captured = record.request().headers();
    let origin = url.origin();
    ReferenceRequest {
        record_id: record.id(),
        url,
        origin,
        same_origin_headers: SafeRequestHeaders::from_same_origin(captured),
        cross_origin_headers: SafeRequestHeaders::from_cross_origin(captured),
    }
}

/// Maps each origin to allowlisted headers from the latest captured segment request on that origin.
fn collect_same_origin_headers(
    session_records: &[&Exchange],
    segment_urls: &HashSet<&HlsUrl>,
) -> HashMap<Origin, SafeRequestHeaders> {
    let mut by_origin = HashMap::new();
    for &record in session_records.iter().rev() {
        let Some(url) = chrome_segment_url(record, segment_urls) else {
            continue;
        };
        by_origin
            .entry(url.origin())
            .or_insert_with(|| SafeRequestHeaders::from_same_origin(record.request().headers()));
    }
    by_origin
}

fn headers_for_segment(
    segment_origin: &Origin,
    reference: Option<&ReferenceRequest>,
    by_origin: &HashMap<Origin, SafeRequestHeaders>,
) -> SafeRequestHeaders {
    if let Some(reference) = reference
        && &reference.origin == segment_origin
    {
        return reference.same_origin_headers.clone();
    }
    if let Some(same_origin) = by_origin.get(segment_origin) {
        return same_origin.clone();
    }
    reference.map_or_else(SafeRequestHeaders::default, |reference| {
        reference.cross_origin_headers.clone()
    })
}

impl CachedSegment {
    /// Picks the newest complete GET response for each exact URL. Supply the
    /// records of one capture session in chronological order.
    #[must_use]
    pub fn collect_latest<'a>(
        session_records: impl DoubleEndedIterator<Item = &'a Exchange>,
        segment_urls: &HashSet<&HlsUrl>,
        body_store: Option<&BodyStore>,
    ) -> HashMap<HlsUrl, Self> {
        let mut cached = HashMap::new();
        for record in session_records.rev() {
            if record.request().method() != Method::GET {
                continue;
            }
            let Ok(url) = HlsUrl::parse_absolute(record.request().target()) else {
                continue;
            };
            if !segment_urls.contains(&url) || cached.contains_key(&url) {
                continue;
            }
            if let Some(segment) = Self::from_complete_response(record, body_store) {
                cached.insert(url, segment);
            }
        }
        cached
    }

    /// Captures `record` for reuse when it is a complete `200 OK` response with
    /// a decodable body in the preview or in `body_store`.
    #[must_use]
    pub fn from_complete_response(
        record: &Exchange,
        body_store: Option<&BodyStore>,
    ) -> Option<Self> {
        let Outcome::Response(response) = record.outcome() else {
            return None;
        };
        if response.status() != StatusCode::OK {
            return None;
        }
        if response.body().lifecycle() != BodyLifecycle::Complete {
            return None;
        }
        let encodings: Vec<String> = response
            .headers()
            .get("content-encoding")
            .map(str::to_owned)
            .collect();
        if Encodings::parse(encodings.iter().map(String::as_str), EmptyTokens::Skip).is_err() {
            return None;
        }
        let preview_complete = response
            .body()
            .snapshot()
            .is_some_and(|snapshot| snapshot.is_complete());
        let store_complete = body_store
            .and_then(|store| store.body(record.id(), BodySide::Response))
            .is_some_and(|stored| stored.is_complete());
        if !preview_complete && !store_complete {
            return None;
        }
        Some(Self {
            record_id: record.id(),
            exchange: record.clone(),
            encodings,
            observed_bytes: response.body().observed_bytes(),
        })
    }
}

fn is_complete_ok_response(record: &Exchange, body_store: Option<&BodyStore>) -> bool {
    CachedSegment::from_complete_response(record, body_store).is_some()
}

fn read_playlist_text(
    record: &Exchange,
    body_store: Option<&BodyStore>,
) -> Result<String, HlsInspectError> {
    let Outcome::Response(response) = record.outcome() else {
        return Err(HlsInspectError::IncompletePlaylist);
    };
    if response.status() != StatusCode::OK {
        return Err(HlsInspectError::IncompletePlaylist);
    }
    let outcome = body_store.map_or_else(
        || PreviewBodies.read(record, BodySide::Response, MAX_PLAYLIST_BYTES),
        |store| store.read(record, BodySide::Response, MAX_PLAYLIST_BYTES),
    );
    match outcome {
        ReadBodyOutcome::Complete(bytes) => {
            String::from_utf8(bytes).map_err(|_| HlsInspectError::InvalidUtf8)
        }
        ReadBodyOutcome::TooLarge => Err(HlsInspectError::PlaylistTooLarge),
        ReadBodyOutcome::DecodeFailed => Err(HlsInspectError::DecodeFailed),
        ReadBodyOutcome::Incomplete | ReadBodyOutcome::NotFound | ReadBodyOutcome::Unavailable => {
            Err(HlsInspectError::IncompletePlaylist)
        }
    }
}

fn suggested_output_filename(
    source_url: &HlsUrl,
    playlist: &MediaPlaylist,
    variant_label: Option<&str>,
) -> String {
    let base_stem = source_url
        .last_path_segment()
        .or_else(|| playlist.url.last_path_segment())
        .map(|seg| seg.rsplit_once('.').map_or(seg, |(stem, _)| stem))
        .and_then(body_store::sanitize_file_name)
        .unwrap_or_else(|| "hls-stream".to_owned());

    let candidate = match variant_label.and_then(body_store::sanitize_file_name) {
        Some(label) if !label.eq_ignore_ascii_case(&base_stem) => {
            format!("{base_stem}-{label}.mp4")
        }
        _ => format!("{base_stem}.mp4"),
    };
    body_store::sanitize_file_name(&candidate).unwrap_or_else(|| "hls-stream.mp4".to_owned())
}

#[cfg(test)]
mod tests;
