//! Parse captured manifests once and index their exact member URLs. Rolling
//! windows extend the original timeline so record eviction cannot truncate it.
use std::collections::{HashMap, HashSet};
use std::time::Instant;

use http_inspector_dash::{self as dash, DashRepresentation, DashSessionPlan};
use http_inspector_exchange::{BodySide, Exchange, ReadBodyOutcome};
use http_inspector_hls::{
    self as hls, CachedSegment, HlsUrl, MediaPlaylist, Playlist, VariantStream,
};

use super::{
    Candidate, Detector, Event, MAX_CANDIDATES, MAX_METADATA, MAX_RESOURCES, MAX_URL_BYTES,
    Retention, Role, Timeline, identity,
};
use crate::settings::{DownloadFormat, MediaSettings};
use crate::storage::Storage;

pub(super) enum Manifest {
    Hls(Vec<Variant>),
    Dash(Box<DashSessionPlan>),
}

pub(super) struct Variant {
    url: HlsUrl,
    codecs: Option<String>,
    pub(super) height: Option<u32>,
    pub(super) bandwidth: u64,
    pub(super) playlist: Option<MediaPlaylist>,
}

enum Update {
    Master(Vec<Variant>, bool),
    Media(MediaPlaylist),
    Dash(DashSessionPlan, bool),
}

impl Update {
    fn parse(
        record: &Exchange,
        url: &HlsUrl,
        settings: &MediaSettings,
        storage: &Storage,
    ) -> Option<Self> {
        let allowed = settings.allows_host(url.host());
        if dash::is_dash_manifest_record(record) {
            if !allowed || !settings.formats.contains(&DownloadFormat::Dash) {
                return None;
            }
            let (session, live) = dash::inspect_playback_session(record, storage.store()).ok()?;
            return (!live || settings.record_live).then_some(Self::Dash(session, live));
        }
        if !settings.formats.contains(&DownloadFormat::Hls) {
            return None;
        }
        let ReadBodyOutcome::Complete(bytes) =
            storage.read(record, BodySide::Response, hls::MAX_PLAYLIST_BYTES)
        else {
            return None;
        };
        let text = std::str::from_utf8(&bytes).ok()?;
        // Bound relative URI expansion as well as the unexpanded input.
        let count = text
            .lines()
            .filter(|s| !s.trim_start().starts_with('#'))
            .count();
        if count > MAX_RESOURCES || count.saturating_mul(url.as_str().len()) > 8 * 1024 * 1024 {
            return None;
        }
        if text.lines().any(|s| s.len() > MAX_URL_BYTES) {
            return None;
        }
        let protected = text
            .lines()
            .any(|s| s.trim_start().starts_with("#EXT-X-SESSION-KEY:"));
        match hls::parse_playlist(url, text).ok()? {
            Playlist::Master(master) if master.variants.len() <= 128 => Some(Self::Master(
                master.variants.into_iter().map(Variant::new).collect(),
                protected || !allowed,
            )),
            Playlist::Media(media)
                if allowed
                    && !protected
                    && media.unsupported.is_none()
                    && (media.end_list || settings.record_live)
                    && !media.segments.is_empty()
                    && media
                        .segments
                        .iter()
                        .all(|s| s.duration_secs.is_finite() && s.duration_secs > 0.0)
                    && media.total_duration_secs().is_finite() =>
            {
                Some(Self::Media(media))
            }
            _ => None,
        }
    }
}

impl Variant {
    fn new(variant: VariantStream) -> Self {
        let height = variant
            .resolution
            .as_deref()
            .and_then(|s| s.split_once(['x', 'X']))
            .and_then(|(_, height)| height.parse().ok());
        Self {
            url: variant.url,
            codecs: variant.codecs,
            height,
            bandwidth: variant
                .bandwidth
                .or(variant.average_bandwidth)
                .unwrap_or_default(),
            playlist: None,
        }
    }
}

impl Detector {
    pub(super) fn manifest(
        &mut self,
        record: &Exchange,
        url: HlsUrl,
        settings: &MediaSettings,
        storage: &Storage,
        events: &mut Vec<Event>,
    ) {
        let session = record.session();
        let key = identity(&url);
        if self.finished.contains(&(session, key.clone())) {
            return;
        }
        let existing = self.candidates.iter().position(|c| {
            c.session == session && c.manifest.urls(&c.url).any(|u| identity(u) == key)
        });
        let Some(mut update) = Update::parse(record, &url, settings, storage) else {
            if let Some(index) = existing {
                let candidate = self.candidates.remove(index);
                self.interrupt(candidate, events);
            }
            return;
        };
        let mut candidate = existing.map_or_else(
            || Candidate::new(record, url),
            |index| self.candidates.remove(index),
        );
        if let Update::Master(variants, blocked) = &mut update
            && !self.attach_variants(&candidate, variants, *blocked, events)
        {
            if candidate.recording.is_some() {
                events.push(Event::Incomplete(candidate.id));
            }
            return;
        }
        if candidate.refresh(update).is_none() || candidate.metadata > MAX_METADATA {
            self.interrupt(candidate, events);
            return;
        }
        while self.candidates.len() >= MAX_CANDIDATES
            || self.candidates.iter().map(|c| c.metadata).sum::<usize>() + candidate.metadata
                > MAX_METADATA
        {
            let Some(index) = self.candidates.iter().position(|c| c.recording.is_none()) else {
                self.interrupt(candidate, events);
                return;
            };
            self.candidates.remove(index);
        }
        let mut remaining = self.metadata_remaining().saturating_sub(candidate.metadata);
        let mut retention = Retention::Continue;
        for (target, earlier, _) in &self.recent {
            if candidate.accept(earlier, target, storage, &mut remaining)
                == Some(Retention::Exhausted)
            {
                retention = Retention::Exhausted;
            }
        }
        let index = self.candidates.len();
        self.candidates.push(candidate);
        self.advance(index, settings, retention, events);
    }

    fn interrupt(&mut self, mut candidate: Candidate, events: &mut Vec<Event>) {
        if let Some(selection) = candidate.recording {
            // A later playlist refresh can still reference the saved window.
            self.remember_candidate(&candidate);
            candidate.partial = true;
            events.push(candidate.save(selection, &mut self.overlap));
        }
    }

    // A child response can finish before its master. Absorb any outstanding
    // playlists and replay the recent requests against their new indices.
    fn attach_variants(
        &mut self,
        parent: &Candidate,
        variants: &mut [Variant],
        blocked: bool,
        events: &mut Vec<Event>,
    ) -> bool {
        let session = parent.session;
        let mut suppress = blocked
            || variants
                .iter()
                .any(|v| self.finished.contains(&(session, identity(&v.url))));
        for variant in &mut *variants {
            let key = identity(&variant.url);
            if let Some(i) = self
                .candidates
                .iter()
                .position(|c| c.session == session && identity(&c.url) == key)
            {
                if !blocked
                    && self
                        .candidates
                        .get(i)
                        .is_some_and(|c| c.recording.is_some())
                {
                    suppress = true;
                    continue;
                }
                let child = self.candidates.remove(i);
                if child.recording.is_some() {
                    events.push(Event::Incomplete(child.id));
                }
                if let Manifest::Hls(mut previous) = child.manifest {
                    variant.playlist = previous.pop().and_then(|v| v.playlist);
                }
            }
        }
        if suppress {
            self.remember(session, &parent.url);
            for variant in variants {
                self.remember(session, &variant.url);
            }
        }
        !suppress
    }
}

impl Candidate {
    fn new(record: &Exchange, url: HlsUrl) -> Self {
        Self {
            session: record.session(),
            id: record.id(),
            url,
            manifest: Manifest::Hls(Vec::new()),
            updated: Instant::now(),
            timeline: Timeline::Vod,
            recording: None,
            plan_pending: None,
            resources: HashMap::new(),
            metadata: 0,
            current: None,
            audio: None,
            seen: HashSet::new(),
            origins: HashSet::new(),
            cached: HashMap::new(),
            bytes: 0,
            partial: false,
        }
    }

    // Open DASH templates materialize one exact URL at a time. A number is
    // an ordering key only: never allocate the preceding range or invent URLs.
    pub(super) fn register_observed(
        &mut self,
        url: &HlsUrl,
        remaining: &mut usize,
    ) -> Option<Role> {
        let Manifest::Dash(session) = &mut self.manifest else {
            return None;
        };
        if self.timeline != Timeline::Live {
            return None;
        }
        let reps = &mut session.manifest.representations;
        let mut matched = None;
        for (index, rep) in reps.iter().enumerate() {
            let Ok(segment) = rep.observed_segment(url) else {
                self.partial = true;
                return None;
            };
            if let Some(segment) = segment
                && matched.replace((index, segment)).is_some()
            {
                return None; // ambiguous representation
            }
        }
        let (index, segment) = matched?;
        let rep = reps.get_mut(index)?;
        let cost = resource_cost(url);
        if cost > *remaining {
            self.partial = true;
            return None;
        }
        let position = rep
            .segments
            .binary_search_by_key(&segment.index, |s| s.index)
            .err()?;
        rep.segments.insert(position, segment);
        *remaining -= cost;
        self.metadata += cost;
        let role = if rep.kind.is_primary() {
            Role::Primary(index)
        } else {
            Role::Audio(index)
        };
        self.resources.insert(url.clone(), role);
        Some(role)
    }

    fn refresh(&mut self, update: Update) -> Option<()> {
        match update {
            Update::Master(mut variants, _) => {
                if let Manifest::Hls(old) = &mut self.manifest {
                    let mut mapping = vec![None; old.len()];
                    for (index, v) in variants.iter_mut().enumerate() {
                        if let Some((mapped, previous)) =
                            mapping.iter_mut().zip(&mut *old).find(|(_, p)| {
                                identity(&p.url) == identity(&v.url)
                                    && p.height == v.height
                                    && p.codecs == v.codecs
                            })
                        {
                            *mapped = Some(index);
                            v.playlist = previous.playlist.take();
                        }
                    }
                    self.remap(&mapping)?;
                }
                if self.recording.is_none()
                    && variants
                        .iter()
                        .filter_map(|v| v.playlist.as_ref())
                        .any(|p| !p.end_list)
                {
                    self.timeline = Timeline::Live;
                }
                self.manifest = Manifest::Hls(variants);
            }
            Update::Media(media) => self.refresh_media(media)?,
            Update::Dash(mut session, live) => {
                if let Manifest::Dash(old) = &self.manifest {
                    let mapping: Vec<_> = old
                        .manifest
                        .representations
                        .iter()
                        .map(|p| {
                            session
                                .manifest
                                .representations
                                .iter()
                                .position(|r| same_track(p, r))
                        })
                        .collect();
                    self.remap(&mapping)?;
                }
                if (self.timeline != Timeline::Vod || self.recording.is_some())
                    && let Manifest::Dash(old) = &mut self.manifest
                {
                    self.partial |= extend_dash(old, &mut session, &self.cached);
                }
                self.timeline.update(live);
                self.manifest = Manifest::Dash(Box::new(session));
            }
        }
        self.resources = self.manifest.resources();
        self.metadata = self.manifest.cost();
        self.cached
            .retain(|url, _| self.resources.contains_key(url));
        self.bytes = self
            .cached
            .values()
            .fold(0_u64, |n, c| n.saturating_add(c.observed_bytes));
        let members: HashSet<_> = self.resources.keys().map(identity).collect();
        self.seen.retain(|k| members.contains(k));
        if self.recording.is_none() {
            self.updated = Instant::now();
        }
        Some(())
    }

    // Representation indices belong to one snapshot. Translate every active
    // selection before replacing it, or finish the previous playable window.
    fn remap(&mut self, mapping: &[Option<usize>]) -> Option<()> {
        let lookup = |index| mapping.get(index).copied().flatten();
        if let Some(mut selection) = self.recording {
            selection.primary = lookup(selection.primary)?;
            if let Some(audio) = selection.audio {
                selection.audio = Some(lookup(audio)?);
            }
            self.recording = Some(selection);
        }
        self.current = self.current.and_then(lookup);
        self.audio = self.audio.and_then(lookup);
        Some(())
    }

    fn refresh_media(&mut self, mut media: MediaPlaylist) -> Option<()> {
        let Manifest::Hls(variants) = &mut self.manifest else {
            return None;
        };
        if variants.is_empty() {
            variants.push(Variant {
                url: media.url.clone(),
                height: None,
                codecs: None,
                bandwidth: 0,
                playlist: None,
            });
        }
        let (index, variant) = variants
            .iter_mut()
            .enumerate()
            .find(|(_, v)| identity(&v.url) == identity(&media.url))?;
        if (self.timeline != Timeline::Vod || self.recording.is_some())
            && let Some(previous) = &mut variant.playlist
        {
            if previous.init_map.as_ref().map(|s| identity(&s.url))
                != media.init_map.as_ref().map(|s| identity(&s.url))
            {
                return None;
            }
            if previous
                .init_map
                .as_ref()
                .is_some_and(|init| self.cached.contains_key(&init.url))
            {
                media.init_map = previous.init_map.take();
            }
            let next = previous.segments.last()?.media_sequence.saturating_add(1);
            let overlap = merge_window(
                &mut previous.segments,
                &mut media.segments,
                &self.cached,
                |s| &s.url,
            );
            self.partial |= !overlap && next != media.media_sequence;
            media.media_sequence = previous.media_sequence;
        }
        if self.recording.is_none_or(|s| s.primary == index) {
            self.timeline.update(!media.end_list);
        }
        variant.playlist = Some(media);
        Some(())
    }
}

fn resource_cost(url: &HlsUrl) -> usize {
    url.as_str().len().max(MAX_METADATA / MAX_RESOURCES)
}

impl Manifest {
    pub(super) fn urls<'a>(&'a self, url: &'a HlsUrl) -> impl Iterator<Item = &'a HlsUrl> {
        let variants = match self {
            Self::Hls(variants) => variants.as_slice(),
            Self::Dash(_) => &[],
        };
        std::iter::once(url).chain(variants.iter().map(|v| &v.url))
    }

    // Charge for each segment even when a manifest repeats the same URL.
    fn cost(&self) -> usize {
        match self {
            Self::Hls(variants) => variants
                .iter()
                .map(|v| {
                    resource_cost(&v.url)
                        + v.playlist.as_ref().map_or(0, |p| {
                            p.init_map
                                .as_deref()
                                .into_iter()
                                .chain(&p.segments)
                                .map(|s| {
                                    resource_cost(&s.url) + s.title.as_ref().map_or(0, String::len)
                                })
                                .sum::<usize>()
                        })
                })
                .sum(),
            Self::Dash(session) => session
                .manifest
                .representations
                .iter()
                .map(|r| {
                    // Reserve one maximum-length URL for each compiled template.
                    usize::from(r.is_open_template()) * MAX_URL_BYTES
                        + r.init
                            .iter()
                            .chain(&r.segments)
                            .map(|s| resource_cost(&s.url))
                            .sum::<usize>()
                })
                .sum(),
        }
    }

    fn resources(&self) -> HashMap<HlsUrl, Role> {
        let mut resources = HashMap::new();
        match self {
            Self::Hls(variants) => {
                for (index, variant) in variants.iter().enumerate() {
                    if let Some(media) = &variant.playlist {
                        if let Some(init) = &media.init_map {
                            resources.insert(init.url.clone(), Role::Init);
                        }
                        resources.extend(
                            media
                                .segments
                                .iter()
                                .map(|s| (s.url.clone(), Role::Primary(index))),
                        );
                    }
                }
            }
            Self::Dash(session) => {
                for (index, rep) in session.manifest.representations.iter().enumerate() {
                    if let Some(init) = &rep.init {
                        resources.insert(init.url.clone(), Role::Init);
                    }
                    let role = if rep.kind.is_primary() {
                        Role::Primary(index)
                    } else {
                        Role::Audio(index)
                    };
                    resources.extend(rep.segments.iter().map(|s| (s.url.clone(), role)));
                }
            }
        }
        resources
    }
}

fn same_track(left: &DashRepresentation, right: &DashRepresentation) -> bool {
    left.id == right.id
        && left.adaptation_set_id == right.adaptation_set_id
        && left.kind == right.kind
        && left.same_live_template(right)
        && left.height == right.height
        && left.language == right.language
        && left.container == right.container
        && left.codecs == right.codecs
        && left.init.as_ref().map(|s| identity(&s.url))
            == right.init.as_ref().map(|s| identity(&s.url))
}

fn extend_dash(
    old: &mut DashSessionPlan,
    new: &mut DashSessionPlan,
    cached: &HashMap<HlsUrl, CachedSegment>,
) -> bool {
    let mut gap = false;
    for rep in &mut new.manifest.representations {
        let Some(previous) = old
            .manifest
            .representations
            .iter_mut()
            .find(|p| same_track(p, rep))
        else {
            continue;
        };
        if previous
            .init
            .as_ref()
            .is_some_and(|init| cached.contains_key(&init.url))
        {
            rep.init = previous.init.take();
        }
        if rep.is_open_template() {
            rep.segments = std::mem::take(&mut previous.segments);
            continue;
        }
        gap |= !merge_window(&mut previous.segments, &mut rep.segments, cached, |s| {
            &s.url
        });
        for (index, s) in rep.segments.iter_mut().enumerate() {
            s.index = index;
        }
    }
    gap
}

// Retain an already captured segment with its original exact signed URL.
// For pending segments use the latest signature from the overlapping window.
fn merge_window<T>(
    old: &mut Vec<T>,
    new: &mut Vec<T>,
    cached: &HashMap<HlsUrl, CachedSegment>,
    url: fn(&T) -> &HlsUrl,
) -> bool {
    let positions: HashMap<_, _> = old
        .iter()
        .enumerate()
        .map(|(i, s)| (identity(url(s)), i))
        .collect();
    let mut overlap = false;
    for segment in new.drain(..) {
        if let Some(prior) = positions
            .get(&identity(url(&segment)))
            .and_then(|i| old.get_mut(*i))
        {
            overlap = true;
            if !cached.contains_key(url(prior)) {
                *prior = segment;
            }
        } else {
            old.push(segment);
        }
    }
    *new = std::mem::take(old);
    overlap
}
