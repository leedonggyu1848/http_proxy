//! Background playback detection. Only identity and deduplication strip signed
//! parameters. Body reuse and evidence always require an exact session and URL.
use std::collections::{HashMap, HashSet, VecDeque};
use std::time::{Duration, Instant};

use http::{Method, StatusCode};
use http_inspector_dash::{self as dash, DashDownloadPlan};
use http_inspector_exchange::{BodySide, Exchange, Outcome, RecordId, SessionId};
use http_inspector_hls::{self as hls, CachedSegment, HlsUrl, MediaDownloadPlan, Origin};

use super::files::FilePlan;
use crate::settings::{DownloadMode, MediaSettings};
use crate::storage::Storage;

mod manifests;
mod plan;

#[cfg(test)]
mod tests;

use manifests::Manifest;
use plan::Selection;

const IDLE: Duration = Duration::from_secs(90);
const MAX_CANDIDATES: usize = 16;
const MAX_RECENT: usize = 64;
const MAX_FINISHED: usize = 256;
const MAX_RESOURCES: usize = 40_000;
const MAX_URL_BYTES: usize = 8 * 1024;
const MAX_METADATA: usize = MAX_RESOURCES * 400;
const MAX_PINNED: usize = 8192;

#[derive(Clone)]
pub(super) enum Plan {
    Hls(Box<MediaDownloadPlan>),
    Dash(Box<DashDownloadPlan>),
}

pub(super) struct Ready {
    pub(super) plan: Plan,
    pub(super) origins: Vec<Origin>,
    pub(super) partial: bool,
    pub(super) quality: Option<u32>,
}

pub(super) struct Recording {
    pub(super) id: RecordId,
    pub(super) name: String,
    pub(super) live: bool,
    pub(super) segments: usize,
    pub(super) bytes: u64,
    pub(super) hls: bool,
    pub(super) quality: Option<u32>,
}

pub(super) enum Event {
    File(Box<FilePlan>),
    Recording(Recording),
    Ready {
        recording: Option<RecordId>,
        job: Ready,
    },
    Incomplete(RecordId),
}

#[derive(Default)]
pub(super) struct Detector {
    candidates: Vec<Candidate>,
    recent: VecDeque<(HlsUrl, Exchange, Instant)>,
    finished: VecDeque<(SessionId, String)>,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Timeline {
    Vod,
    Live,
    // A stream stays capture-only after its final playlist arrives.
    Ended,
}

impl Timeline {
    fn update(&mut self, live: bool) {
        if live {
            *self = Self::Live;
        } else if *self == Self::Live {
            *self = Self::Ended;
        }
    }
}

struct Candidate {
    session: SessionId,
    id: RecordId,
    url: HlsUrl,
    manifest: Manifest,
    updated: Instant,
    timeline: Timeline,
    recording: Option<Selection>,
    plan_pending: bool,
    resources: HashMap<HlsUrl, Role>,
    metadata: usize,
    // The signature of a repeated request can rotate without advancing playback.
    seen: HashSet<String>,
    current: Option<usize>,
    audio: Option<usize>,
    origins: HashSet<Origin>,
    cached: HashMap<HlsUrl, CachedSegment>,
    bytes: u64,
    partial: bool,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Retention {
    Continue,
    Exhausted,
}

#[derive(Clone, Copy)]
enum Role {
    Primary(usize),
    Audio(usize),
    Init,
}

impl Detector {
    pub(super) fn observe<'a>(
        &mut self,
        records: impl IntoIterator<Item = &'a Exchange>,
        settings: &MediaSettings,
        storage: &Storage,
    ) -> Vec<Event> {
        let mut events = Vec::new();
        if !settings.enabled() {
            return events;
        }
        let files = settings.has_files();
        let streams = settings.has_streams();
        for record in records {
            if files && let Some(file) = FilePlan::from_record(record, settings) {
                events.push(Event::File(Box::new(file)));
            }
            if streams {
                self.observe_one(record, settings, storage, &mut events);
            }
        }
        // Several segments can finish in one UI poll. Decide which resources
        // to fetch only after accounting for all those completed responses.
        for index in (0..self.candidates.len()).rev() {
            let Some(candidate) = self.candidates.get_mut(index) else {
                continue;
            };
            if std::mem::take(&mut candidate.plan_pending)
                && candidate.timeline == Timeline::Vod
                && candidate.seen.len() >= settings.min_segments
                && let Some(selection) = candidate.select(settings, false)
                && let Some(job) = candidate.job(selection, false)
                && job
                    .origins
                    .iter()
                    .all(|origin| settings.allows_host(origin.host()))
            {
                events.push(Event::Ready {
                    recording: None,
                    job,
                });
                self.remove(index);
            }
        }
        events
    }

    fn observe_one(
        &mut self,
        record: &Exchange,
        settings: &MediaSettings,
        storage: &Storage,
        events: &mut Vec<Event>,
    ) {
        if record.replay_of().is_some()
            || record.request().method() != Method::GET
            || record.request().target().len() > MAX_URL_BYTES
            || !matches!(record.outcome(), Outcome::Response(r) if r.status() == StatusCode::OK && r.body().observed_bytes() > 0)
        {
            return;
        }
        let Ok(url) = HlsUrl::parse_absolute(record.request().target()) else {
            return;
        };
        if hls::is_hls_playlist_record(record) || dash::is_dash_manifest_record(record) {
            self.manifest(record, url, settings, storage, events);
        } else if settings.allows_host(url.host()) {
            self.segment(record, &url, settings, storage, events);
            // A small reorder buffer covers parallel responses without rescanning
            // the session or pinning every unrelated request.
            self.recent.push_back((url, record.clone(), Instant::now()));
            if self.recent.len() > MAX_RECENT {
                self.recent.pop_front();
            }
        }
    }

    fn segment(
        &mut self,
        record: &Exchange,
        url: &HlsUrl,
        settings: &MediaSettings,
        storage: &Storage,
        events: &mut Vec<Event>,
    ) {
        let mut remaining = self.metadata_remaining();
        for index in (0..self.candidates.len()).rev() {
            if let Some(retention) = self
                .candidates
                .get_mut(index)
                .and_then(|c| c.accept(record, url, storage, &mut remaining))
            {
                self.advance(index, settings, retention, events);
            }
        }
    }

    fn metadata_remaining(&self) -> usize {
        MAX_METADATA.saturating_sub(self.candidates.iter().map(|c| c.metadata).sum())
    }

    fn advance(
        &mut self,
        index: usize,
        settings: &MediaSettings,
        retention: Retention,
        events: &mut Vec<Event>,
    ) {
        let pinned: usize = self.candidates.iter().map(|c| c.cached.len()).sum();
        let Some(candidate) = self.candidates.get_mut(index) else {
            return;
        };
        if pinned >= MAX_PINNED
            || candidate.seen.len() >= MAX_RESOURCES
            || candidate.origins.len() >= 128
        {
            candidate.partial = true;
            self.finish(index, events);
            return;
        }
        if candidate.seen.len() < settings.min_segments {
            return;
        }
        if candidate.timeline == Timeline::Vod && settings.mode == DownloadMode::Full {
            candidate.plan_pending = true;
            return;
        }
        let Some(selection) = candidate.select(settings, true) else {
            return;
        };
        candidate.recording = Some(selection);
        events.push(Event::Recording(Recording {
            id: candidate.id,
            name: candidate.name(),
            live: candidate.timeline != Timeline::Vod,
            hls: matches!(candidate.manifest, Manifest::Hls(_)),
            segments: candidate.cached.len(),
            bytes: candidate.bytes,
            quality: selection.height,
        }));
        // The final playlist often arrives before the last segment. Wait
        // for that response or the normal stop/idle path if there is a gap.
        if retention == Retention::Exhausted {
            candidate.partial = true;
            self.finish(index, events);
        } else if candidate.timeline != Timeline::Live && candidate.complete(selection) {
            self.finish(index, events);
        }
    }

    fn remove(&mut self, index: usize) -> Candidate {
        let candidate = self.candidates.remove(index);
        self.remember_candidate(&candidate);
        candidate
    }

    fn remember_candidate(&mut self, candidate: &Candidate) {
        for url in candidate.manifest.urls(&candidate.url) {
            self.remember(candidate.session, url);
        }
    }

    fn remember(&mut self, session: SessionId, url: &HlsUrl) {
        self.finished.push_back((session, identity(url)));
        if self.finished.len() > MAX_FINISHED {
            self.finished.pop_front();
        }
    }

    fn finish(&mut self, index: usize, events: &mut Vec<Event>) {
        let candidate = self.remove(index);
        if let Some(selection) = candidate.recording {
            events.push(candidate.save(selection));
        }
    }

    pub(super) fn stop(&mut self, id: RecordId) -> Event {
        let Some(index) = self.candidates.iter().position(|c| c.id == id) else {
            return Event::Incomplete(id);
        };
        let candidate = self.remove(index);
        candidate
            .recording
            .map_or(Event::Incomplete(id), |s| candidate.save(s))
    }

    pub(super) fn cancel(&mut self, id: RecordId) {
        if let Some(index) = self.candidates.iter().position(|c| c.id == id) {
            self.remove(index);
        }
    }

    pub(super) fn records_removed(&mut self, removed: &HashSet<RecordId>) {
        self.recent
            .retain(|(_, record, _)| !removed.contains(&record.id()));
        self.candidates.retain(|candidate| {
            candidate.recording.is_some()
                || (!removed.contains(&candidate.id)
                    && !candidate
                        .cached
                        .values()
                        .any(|s| removed.contains(&s.record_id)))
        });
    }

    pub(super) fn finish_all(&mut self) -> Vec<Event> {
        let mut events = Vec::new();
        for index in (0..self.candidates.len()).rev() {
            if self
                .candidates
                .get(index)
                .is_some_and(|c| c.recording.is_some())
            {
                self.finish(index, &mut events);
            }
        }
        events
    }

    pub(super) fn tick(&mut self) -> Vec<Event> {
        let mut events = Vec::new();
        self.recent.retain(|(_, _, at)| at.elapsed() < IDLE);
        for index in (0..self.candidates.len()).rev() {
            if let Some(candidate) = self.candidates.get(index)
                && candidate.updated.elapsed() >= IDLE
            {
                if candidate.recording.is_some() {
                    self.finish(index, &mut events);
                } else {
                    self.candidates.remove(index);
                }
            }
        }
        events
    }
}

impl Candidate {
    fn accept(
        &mut self,
        record: &Exchange,
        url: &HlsUrl,
        storage: &Storage,
        remaining: &mut usize,
    ) -> Option<Retention> {
        if record.session() != self.session || self.cached.contains_key(url) {
            return None;
        }
        let role = self
            .resources
            .get(url)
            .copied()
            .or_else(|| self.register_observed(url, remaining))?;
        let cache = cached_body(record, storage);
        match role {
            Role::Primary(index) => {
                self.seen.insert(identity(url));
                self.current = Some(index);
            }
            Role::Audio(index) => {
                // Audio can arrive after recording starts. Once a track was
                // actually played, later language preloads must not replace it.
                if self.recording.is_none() || self.audio.is_none() {
                    self.audio = Some(index);
                }
            }
            Role::Init => {}
        }
        self.origins.insert(url.origin());
        if let Some(body) = cache {
            self.updated = Instant::now();
            self.bytes = self.bytes.saturating_add(body.observed_bytes);
            self.cached.insert(url.clone(), body);
        } else if storage
            .store()
            .is_some_and(|s| s.limit_reached() || s.low_disk_space())
        {
            return Some(Retention::Exhausted);
        }
        Some(Retention::Continue)
    }

    fn save(&self, selection: Selection) -> Event {
        self.job(selection, true)
            .map_or(Event::Incomplete(self.id), |job| Event::Ready {
                recording: Some(self.id),
                job,
            })
    }
}

// A settled exchange may still be queued on the body writer. A zero-byte
// bounded read synchronizes with that writer without decoding a large segment.
fn cached_body(record: &Exchange, storage: &Storage) -> Option<CachedSegment> {
    CachedSegment::from_complete_response(record, storage.store()).or_else(|| {
        let store = storage.store()?;
        let _ = store.read_complete_decoded(record.id(), BodySide::Response, &[], 0);
        CachedSegment::from_complete_response(record, Some(store))
    })
}

fn identity(url: &HlsUrl) -> String {
    let Some((path, query)) = url.as_str().split_once('?') else {
        return url.as_str().to_owned();
    };
    let mut key = path.to_owned();
    let mut sep = '?';
    for item in query.split('&') {
        let name = item
            .split_once('=')
            .map_or(item, |(name, _)| name)
            .to_ascii_lowercase();
        if !matches!(
            name.as_str(),
            "sig"
                | "signature"
                | "token"
                | "exp"
                | "expires"
                | "policy"
                | "key-pair-id"
                | "hdnts"
                | "hdnea"
        ) && !name.starts_with("x-amz-")
            && !name.starts_with("x-goog-")
        {
            key.push(sep);
            key.push_str(item);
            sep = '&';
        }
    }
    key
}
