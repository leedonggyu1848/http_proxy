//! Pick one playable rendition and hand off an ordinary engine plan. Capture
//! plans contain no Fetch entries and no authorized network origins.
use std::collections::HashMap;

use http_inspector_dash::{
    self as dash, DashSegmentRole, DashSegmentSource, DashSelection, DashTrackKind, DashTrackPlan,
};
use http_inspector_hls::{
    CachedSegment, HlsUrl, MediaDownloadPlan, MediaPlaylist, SegmentPlan, SegmentSource,
};
use http_inspector_store::body_store::sanitize_file_name;

use super::{Candidate, Manifest, Plan, Ready, Timeline};
use crate::settings::{DownloadMode, MediaQuality, MediaSettings};

#[derive(Clone, Copy)]
pub(super) struct Selection {
    pub(super) primary: usize,
    pub(super) audio: Option<usize>,
    pub(super) height: Option<u32>,
}

impl Candidate {
    pub(super) fn name(&self) -> String {
        let stem = self
            .url
            .last_path_segment()
            .map(|s| s.rsplit_once('.').map_or(s, |(stem, _)| stem))
            .and_then(sanitize_file_name)
            .unwrap_or_else(|| "media".to_owned());
        sanitize_file_name(&format!("{stem}.mp4")).unwrap_or_else(|| "media.mp4".to_owned())
    }

    pub(super) fn select(&self, settings: &MediaSettings, capture: bool) -> Option<Selection> {
        // Fallback uses only the played rendition and still honors the
        // full VOD quality cap. Explicit playback and live ignore that cap.
        let quality =
            if capture && (settings.mode != DownloadMode::Full || self.timeline != Timeline::Vod) {
                MediaQuality::Current
            } else {
                settings.quality
            };
        let current = self.recording.map_or(self.current, |s| Some(s.primary))?;
        let eligible = |index, height: Option<u32>| {
            if capture && index != current {
                return false;
            }
            match quality {
                MediaQuality::Current => index == current,
                MediaQuality::Highest => true,
                MediaQuality::UpTo1080 => height.is_some_and(|h| h <= 1080),
                MediaQuality::UpTo720 => height.is_some_and(|h| h <= 720),
            }
        };
        let min_secs = settings.min_duration_secs;
        match &self.manifest {
            Manifest::Hls(variants) => {
                let (primary, variant) = variants
                    .iter()
                    .enumerate()
                    .filter(|(i, v)| eligible(*i, v.height))
                    .filter(|(_, v)| {
                        v.playlist
                            .as_ref()
                            .is_some_and(|p| self.eligible_hls(p, capture, min_secs))
                    })
                    .max_by_key(|(_, v)| (v.height, v.bandwidth))?;
                Some(Selection {
                    primary,
                    audio: None,
                    height: variant.height,
                })
            }
            Manifest::Dash(session) => {
                let manifest = &session.manifest;
                let (primary, rep) = manifest
                    .primary_candidates()
                    .filter(|(i, r)| eligible(*i, r.height))
                    .filter(|(_, r)| {
                        self.timeline != Timeline::Vod
                            || self.recording.is_some()
                            || min_secs == 0
                            || manifest
                                .duration_ms
                                .or_else(|| {
                                    r.segments
                                        .iter()
                                        .try_fold(0_u64, |sum, s| sum.checked_add(s.duration_ms?))
                                })
                                .is_some_and(|d| d >= u64::from(min_secs) * 1000)
                    })
                    .filter(|(_, r)| {
                        capture
                            || r.init
                                .iter()
                                .chain(&r.segments)
                                .all(|s| self.reachable(&s.url, &session.source_url))
                    })
                    .max_by_key(|(_, r)| (r.height, r.bandwidth))?;
                let audio = if rep.kind == DashTrackKind::Video {
                    self.audio
                        .or_else(|| self.recording.and_then(|s| s.audio))
                        .or(session.default_selection.audio)
                } else {
                    None
                };
                Some(Selection {
                    primary,
                    audio,
                    height: rep.height,
                })
            }
        }
    }

    fn reachable(&self, url: &HlsUrl, manifest: &HlsUrl) -> bool {
        let origin = url.origin();
        self.origins.contains(&origin) || origin == self.url.origin() || origin == manifest.origin()
    }

    fn eligible_hls(&self, media: &MediaPlaylist, capture: bool, min_secs: u32) -> bool {
        let long_enough = self.timeline != Timeline::Vod
            || (media.end_list
                && (self.recording.is_some()
                    || media.total_duration_secs() >= f64::from(min_secs)));
        long_enough
            && (capture
                || media
                    .init_map
                    .as_deref()
                    .into_iter()
                    .chain(&media.segments)
                    .all(|s| self.reachable(&s.url, &media.url)))
    }

    pub(super) fn complete(&self, selection: Selection) -> bool {
        let count = self.cached.len();
        match &self.manifest {
            Manifest::Hls(variants) => variants
                .get(selection.primary)
                .and_then(|v| v.playlist.as_ref())
                .is_some_and(|p| {
                    count >= p.segments.len() + usize::from(p.init_map.is_some())
                        && p.init_map
                            .as_deref()
                            .into_iter()
                            .chain(&p.segments)
                            .all(|s| self.cached.contains_key(&s.url))
                }),
            Manifest::Dash(session) => {
                let reps = &session.manifest.representations;
                std::iter::once(selection.primary)
                    .chain(selection.audio)
                    .all(|i| {
                        reps.get(i).is_some_and(|r| {
                            count >= r.resource_count()
                                && r.init
                                    .iter()
                                    .chain(&r.segments)
                                    .all(|s| self.cached.contains_key(&s.url))
                        })
                    })
            }
        }
    }

    pub(super) fn job(&self, selection: Selection, capture: bool) -> Option<Ready> {
        let mut partial = self.partial || self.timeline == Timeline::Live;
        let mut origins = self.origins.clone();
        origins.insert(self.url.origin());
        let plan = match &self.manifest {
            Manifest::Hls(variants) => {
                let media = variants.get(selection.primary)?.playlist.as_ref()?;
                origins.insert(media.url.origin());
                let plan = hls_plan(media.clone(), &self.cached, capture, self.name())?;
                if !capture
                    && plan
                        .segments
                        .iter()
                        .any(|s| !origins.contains(&s.segment.url.origin()))
                {
                    return None;
                }
                partial |= plan.playlist.segments.len() != media.segments.len();
                Plan::Hls(Box::new(plan))
            }
            Manifest::Dash(session) => {
                let mut plan = dash::build_download_plan(
                    session,
                    DashSelection {
                        primary: selection.primary,
                        audio: selection.audio,
                    },
                    &[],
                    None,
                )
                .ok()?;
                plan.suggested_file_name = self.name();
                if !capture
                    && plan
                        .tracks()
                        .flat_map(|t| &t.segments)
                        .any(|s| !origins.contains(&s.url.origin()))
                {
                    return None;
                }
                let expected = plan.missing_count;
                if capture
                    && let Some(audio) = &plan.audio
                    && !aligned(&plan.primary, audio, &self.cached, &session.manifest)
                {
                    plan.audio = None;
                }
                if !populate(&mut plan.primary, &self.cached, capture) {
                    return None;
                }
                if let Some(audio) = &mut plan.audio
                    && !populate(audio, &self.cached, capture)
                {
                    plan.audio = None;
                }
                plan.cached_count = plan.tracks().map(|t| t.cached_count).sum();
                plan.missing_count = plan.tracks().map(|t| t.missing_count).sum();
                partial |= capture && plan.cached_count < expected;
                Plan::Dash(Box::new(plan))
            }
        };
        Some(Ready {
            plan,
            partial,
            quality: selection.height,
            origins: if capture {
                Vec::new()
            } else {
                origins.into_iter().collect()
            },
        })
    }
}

fn hls_plan(
    mut playlist: MediaPlaylist,
    cached: &HashMap<HlsUrl, CachedSegment>,
    capture: bool,
    suggested_file_name: String,
) -> Option<MediaDownloadPlan> {
    if capture {
        if playlist
            .init_map
            .as_ref()
            .is_some_and(|s| !cached.contains_key(&s.url))
        {
            return None;
        }
        playlist.segments.retain(|s| cached.contains_key(&s.url));
        playlist.media_sequence = playlist.segments.first()?.media_sequence;
        for (i, s) in playlist.segments.iter_mut().enumerate() {
            s.index = i;
        }
    }
    let segments: Vec<_> = playlist
        .init_map
        .as_deref()
        .into_iter()
        .chain(&playlist.segments)
        .cloned()
        .enumerate()
        .map(|(index, mut segment)| {
            segment.index = index;
            let source = cached.get(&segment.url).cloned().map_or_else(
                || SegmentSource::Fetch {
                    headers: http_inspector_hls::SafeRequestHeaders::default(),
                },
                SegmentSource::Cached,
            );
            SegmentPlan { segment, source }
        })
        .collect();
    let cached_count = segments.iter().filter(|s| s.is_cached()).count();
    // Automatic approval comes from observed playback. No browser reference,
    // cookies or headers are required or synthesized for automatic requests.
    Some(MediaDownloadPlan {
        cached_count,
        missing_count: segments.len() - cached_count,
        convert_to_mp4: playlist.init_map.is_none(),
        playlist,
        segments,
        suggested_file_name,
        reference: None,
        blocked: None,
    })
}

fn populate(
    track: &mut DashTrackPlan,
    cached: &HashMap<HlsUrl, CachedSegment>,
    capture: bool,
) -> bool {
    for segment in &mut track.segments {
        if let Some(body) = cached.get(&segment.url) {
            segment.source = DashSegmentSource::Cached(body.clone());
        } else if capture && segment.role == DashSegmentRole::Init {
            return false;
        }
    }
    if capture {
        track.segments.retain(dash::DashSegmentPlan::is_cached);
    }
    track.cached_count = track.segments.iter().filter(|s| s.is_cached()).count();
    track.missing_count = track.segments.len() - track.cached_count;
    track
        .segments
        .iter()
        .any(|s| s.role != DashSegmentRole::Init)
}

// Different seek gaps must not shift audio against video. Keep the primary
// alone when we cannot prove that the captured intervals agree.
fn aligned(
    primary: &DashTrackPlan,
    audio: &DashTrackPlan,
    cached: &HashMap<HlsUrl, CachedSegment>,
    manifest: &dash::DashManifest,
) -> bool {
    let complete = |t: &DashTrackPlan| t.segments.iter().all(|s| cached.contains_key(&s.url));
    let Some(video_rep) = manifest.representations.get(primary.representation) else {
        return false;
    };
    let Some(audio_rep) = manifest.representations.get(audio.representation) else {
        return false;
    };
    if video_rep.is_open_template() || audio_rep.is_open_template() {
        // Sparse templates contain no placeholders for missed segments, so
        // completeness alone does not tell us which time ranges were played.
        return complete(primary)
            && complete(audio)
            && video_rep
                .observed_spans_ms()
                .zip(audio_rep.observed_spans_ms())
                .is_some_and(|(video, sound)| {
                    video.len() == sound.len()
                        && video.into_iter().zip(sound).all(|((v1, v2), (a1, a2))| {
                            v1.abs_diff(a1) <= 100 && v2.abs_diff(a2) <= 100
                        })
                });
    }
    if complete(primary) && complete(audio) {
        return true;
    }
    if let (Some(video), Some(sound)) = (spans(primary, cached), spans(audio, cached)) {
        // AAC packet boundaries need not coincide exactly with video frames.
        return video.len() == sound.len()
            && video
                .into_iter()
                .zip(sound)
                .all(|((v1, v2), (a1, a2))| v1.abs_diff(a1) <= 100 && v2.abs_diff(a2) <= 100);
    }
    let indices = |t: &DashTrackPlan| {
        t.segments
            .iter()
            .filter(|s| s.role != DashSegmentRole::Init)
            .map(|s| (s.role, cached.contains_key(&s.url)))
            .collect::<Vec<_>>()
    };
    indices(primary) == indices(audio)
}

fn spans(
    track: &DashTrackPlan,
    cached: &HashMap<HlsUrl, CachedSegment>,
) -> Option<Vec<(u64, u64)>> {
    let mut spans = Vec::new();
    let mut start = 0_u64;
    for s in track
        .segments
        .iter()
        .filter(|s| s.role != DashSegmentRole::Init)
    {
        let end = start.checked_add(s.duration_ms?)?;
        if cached.contains_key(&s.url) {
            if let Some((_, last)) = spans.last_mut()
                && *last == start
            {
                *last = end;
            } else {
                spans.push((start, end));
            }
        }
        start = end;
    }
    Some(spans)
}
