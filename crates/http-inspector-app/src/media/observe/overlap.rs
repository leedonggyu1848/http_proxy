//! A response can finish before its playlist or before the playback threshold.
//! Keep the file choice from that response until the stream decision is known.

use std::collections::{HashSet, VecDeque};
use std::time::{Duration, Instant};

use http_inspector_dash::DashRepresentation;
use http_inspector_exchange::{Exchange, RecordId, SessionId};
use http_inspector_hls::{HlsUrl, MediaPlaylist};

use super::{
    Candidate, Event, FilePlan, IDLE, MAX_RESOURCES, MAX_URL_BYTES, Manifest, Role, Selection,
};
use crate::media::files::Resource;
use crate::session::MAX_RECORDS;
use crate::settings::DownloadFormat;

const REORDER: Duration = Duration::from_millis(500);

struct Waiting {
    reorder_until: Instant,
    deadline: Instant,
    session: SessionId,
    url: HlsUrl,
    file: FilePlan,
}

#[derive(Default)]
pub(super) struct Overlap {
    waiting: VecDeque<Waiting>,
    // During one batch, scan past a prefix of protected members only once.
    protected_prefix: usize,
    // Playback can outlast the job, including after cancellation or a
    // partial save. Retain member keys without pinning bodies or signed URLs.
    claimed: HashSet<Resource>,
    order: VecDeque<Resource>,
}

impl Overlap {
    pub(super) fn offer(
        &mut self,
        record: &Exchange,
        url: &HlsUrl,
        file: FilePlan,
        candidates: &[Candidate],
        events: &mut Vec<Event>,
    ) {
        // TS and M4S explicitly request individual fragments alongside the MP4.
        if file.format == DownloadFormat::Ts.label()
            || file.format == DownloadFormat::M4s.label()
            || file.resource.is_none()
            || record.request().target().len() > MAX_URL_BYTES
        {
            events.push(Event::File(Box::new(file)));
            return;
        }
        if file.resource.is_some_and(|key| self.claimed.contains(&key)) {
            return;
        }
        // A page of unrelated assets must not force the first segment out as
        // a JPEG just before the next segment confirms playback.
        if self.waiting.len() >= MAX_RECORDS {
            let member = |session, url: &HlsUrl| {
                candidates
                    .iter()
                    .any(|c| c.session == session && c.resources.contains_key(url))
            };
            let ordinary = self
                .waiting
                .iter()
                .enumerate()
                .skip(self.protected_prefix)
                .find_map(|(index, item)| {
                    (!member(item.session, &item.url)
                        && !item
                            .file
                            .resource
                            .is_some_and(|key| self.claimed.contains(&key)))
                    .then_some(index)
                });
            self.protected_prefix = ordinary.unwrap_or(self.waiting.len());
            if let Some(ordinary) = ordinary.and_then(|index| self.waiting.remove(index)) {
                events.push(Event::File(Box::new(ordinary.file)));
            } else {
                // All slots already belong to playlists. Keep any additional
                // members stream-only and pass standalone files straight on.
                if !member(record.session(), url) {
                    events.push(Event::File(Box::new(file)));
                }
                return;
            }
        }
        let reorder_until = Instant::now() + REORDER;
        self.waiting.push_back(Waiting {
            reorder_until,
            deadline: reorder_until,
            session: record.session(),
            url: url.clone(),
            file,
        });
    }

    pub(super) fn claim(&mut self, candidate: &Candidate, selection: Selection) {
        // Several renditions can share a URL. The fast lookup table holds
        // just one role per URL, so enumerate the selected tracks themselves.
        for url in candidate.members(selection) {
            let key = Resource::new(candidate.session, url);
            if self.claimed.insert(key) {
                self.order.push_back(key);
                if self.order.len() > MAX_RESOURCES
                    && let Some(first) = self.order.pop_front()
                {
                    self.claimed.remove(&first);
                }
            }
        }
    }

    pub(super) fn removed(&mut self, removed: &HashSet<RecordId>) {
        self.waiting.retain(|item| !removed.contains(&item.file.id));
    }

    pub(super) fn wake_after(&self) -> Option<Duration> {
        self.waiting
            .iter()
            .map(|item| item.deadline)
            .min()
            .map(|deadline| deadline.saturating_duration_since(Instant::now()))
    }

    pub(super) fn resolve(
        &mut self,
        candidates: &[Candidate],
        events: &mut Vec<Event>,
        done: bool,
    ) {
        self.protected_prefix = 0;
        for _ in 0..self.waiting.len() {
            let Some(mut item) = self.waiting.pop_front() else {
                break;
            };
            if item
                .file
                .resource
                .is_some_and(|key| self.claimed.contains(&key))
            {
                continue;
            }
            item.deadline = item.reorder_until;
            let recording = candidates.iter().any(|candidate| {
                if candidate.session != item.session {
                    return false;
                }
                let Some(role) = candidate.resources.get(&item.url) else {
                    return false;
                };
                let Some(selection) = candidate.recording else {
                    item.deadline = item.deadline.max(candidate.updated + IDLE);
                    return false;
                };
                candidate.selected(selection, *role, &item.url)
            });
            if recording {
                continue;
            }
            if !done && Instant::now() < item.deadline {
                self.waiting.push_back(item);
            } else {
                events.push(Event::File(Box::new(item.file)));
            }
        }
    }
}

impl Candidate {
    fn selected(&self, selection: Selection, role: Role, url: &HlsUrl) -> bool {
        match role {
            Role::Primary(i) if i == selection.primary => true,
            Role::Audio(i) if Some(i) == selection.audio => true,
            _ => self.members(selection).any(|member| member == url),
        }
    }

    fn members(&self, selection: Selection) -> impl Iterator<Item = &HlsUrl> {
        let (media, reps) = match &self.manifest {
            Manifest::Hls(variants) => (
                variants
                    .get(selection.primary)
                    .and_then(|v| v.playlist.as_ref()),
                &[][..],
            ),
            Manifest::Dash(session) => (None, session.manifest.representations.as_slice()),
        };
        let hls = media
            .into_iter()
            .flat_map(MediaPlaylist::resources)
            .map(|s| &s.url);
        let dash = std::iter::once(selection.primary)
            .chain(selection.audio)
            .filter_map(move |i| reps.get(i))
            .flat_map(DashRepresentation::resources)
            .map(|s| &s.url);
        hls.chain(dash)
    }
}
