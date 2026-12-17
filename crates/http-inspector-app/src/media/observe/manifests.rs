//! Parse captured manifests once and index their exact member URLs. Rolling
//! windows extend the original timeline so record eviction cannot truncate it.
use std::collections::{HashMap, HashSet};
use std::time::Instant;

use http_inspector_dash::{self as dash, DashSessionPlan};
use http_inspector_exchange::{BodySide, Exchange, ReadBodyOutcome};
use http_inspector_hls::{self as hls, HlsUrl, MediaPlaylist, Playlist, VariantStream};

use super::{Candidate, Detector, Event, MAX_CANDIDATES, MAX_RESOURCES, Role, identity};
use crate::settings::MediaSettings;
use crate::storage::Storage;

pub(super) enum Manifest {
    Hls(Vec<Variant>),
    Dash(Box<DashSessionPlan>),
}

pub(super) struct Variant {
    url: HlsUrl,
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
        if dash::is_dash_manifest_record(record) && allowed {
            let (session, live) = dash::inspect_playback_session(record, storage.store()).ok()?;
            return (!live || settings.record_live).then_some(Self::Dash(session, live));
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
                let mut candidate = self.candidates.remove(index);
                candidate.partial = true;
                if let Some(selection) = candidate.recording {
                    events.push(candidate.save(selection));
                }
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
        if !candidate.refresh(update) {
            return;
        }
        while self.candidates.len() >= MAX_CANDIDATES
            || self
                .candidates
                .iter()
                .map(|c| c.resources.len())
                .sum::<usize>()
                + candidate.resources.len()
                > MAX_RESOURCES
        {
            let Some(index) = self.candidates.iter().position(|c| c.recording.is_none()) else {
                candidate.partial = true;
                if let Some(selection) = candidate.recording {
                    events.push(candidate.save(selection));
                }
                return;
            };
            self.candidates.remove(index);
        }
        for (target, earlier, _) in &self.recent {
            candidate.accept(earlier, target, storage);
        }
        let index = self.candidates.len();
        self.candidates.push(candidate);
        self.advance(index, settings, events);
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
            live: false,
            ended: false,
            recording: None,
            resources: HashMap::new(),
            current: None,
            audio: None,
            seen: HashSet::new(),
            origins: HashSet::new(),
            cached: HashMap::new(),
            bytes: 0,
            partial: false,
        }
    }

    fn refresh(&mut self, update: Update) -> bool {
        match update {
            Update::Master(mut variants, _) => {
                if let Manifest::Hls(old) = &mut self.manifest {
                    for v in &mut variants {
                        if let Some(previous) = old
                            .iter_mut()
                            .find(|p| identity(&p.url) == identity(&v.url))
                        {
                            v.playlist = previous.playlist.take();
                        }
                    }
                }
                self.manifest = Manifest::Hls(variants);
            }
            Update::Media(mut media) => {
                let Manifest::Hls(variants) = &mut self.manifest else {
                    return false;
                };
                if variants.is_empty() {
                    variants.push(Variant {
                        url: media.url.clone(),
                        height: None,
                        bandwidth: 0,
                        playlist: None,
                    });
                }
                let Some(variant) = variants
                    .iter_mut()
                    .find(|v| identity(&v.url) == identity(&media.url))
                else {
                    return false;
                };
                {
                    if self.live
                        && let Some(previous) = variant.playlist.take()
                    {
                        self.partial |= extend_hls(previous, &mut media);
                    }
                    self.ended = self.live && media.end_list;
                    self.live |= !media.end_list;
                    variant.playlist = Some(media);
                }
            }
            Update::Dash(mut session, live) => {
                if self.live
                    && let Manifest::Dash(old) = &mut self.manifest
                {
                    self.partial |= extend_dash(old, &mut session);
                }
                self.ended = self.live && !live;
                self.live |= live;
                self.manifest = Manifest::Dash(Box::new(session));
            }
        }
        if let Manifest::Hls(variants) = &self.manifest {
            self.live |= variants
                .iter()
                .filter_map(|v| v.playlist.as_ref())
                .any(|p| !p.end_list);
        }
        self.resources = self.manifest.resources();
        self.cached
            .retain(|url, _| self.resources.contains_key(url));
        if self.recording.is_none() {
            self.updated = Instant::now();
        }
        true
    }
}

impl Manifest {
    pub(super) fn urls<'a>(&'a self, url: &'a HlsUrl) -> impl Iterator<Item = &'a HlsUrl> {
        let variants = match self {
            Self::Hls(variants) => variants.as_slice(),
            Self::Dash(_) => &[],
        };
        std::iter::once(url).chain(variants.iter().map(|v| &v.url))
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

fn extend_hls(mut old: MediaPlaylist, new: &mut MediaPlaylist) -> bool {
    if old.init_map.as_ref().map(|s| &s.url) != new.init_map.as_ref().map(|s| &s.url) {
        return true;
    }
    let last = old.segments.last().map_or(0, |s| s.media_sequence);
    let gap = new.media_sequence > last.saturating_add(1);
    old.segments
        .extend(new.segments.drain(..).filter(|s| s.media_sequence > last));
    new.segments = old.segments;
    new.media_sequence = old.media_sequence;
    gap
}

fn extend_dash(old: &mut DashSessionPlan, new: &mut DashSessionPlan) -> bool {
    let mut gap = false;
    for rep in &mut new.manifest.representations {
        let Some(previous) = old.manifest.representations.iter_mut().find(|p| {
            p.id == rep.id
                && p.adaptation_set_id == rep.adaptation_set_id
                && p.kind == rep.kind
                && p.codecs == rep.codecs
                && p.init.as_ref().map(|i| &i.url) == rep.init.as_ref().map(|i| &i.url)
        }) else {
            gap = true;
            continue;
        };
        let known: HashSet<_> = previous.segments.iter().map(|s| identity(&s.url)).collect();
        let before = rep.segments.len();
        rep.segments.retain(|s| !known.contains(&identity(&s.url)));
        gap |= before == rep.segments.len();
        previous.segments.append(&mut rep.segments);
        rep.segments = std::mem::take(&mut previous.segments);
        for (index, segment) in rep.segments.iter_mut().enumerate() {
            segment.index = index;
        }
    }
    gap
}
