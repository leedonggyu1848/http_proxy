//! A response can finish before its playlist or before the playback threshold.
//! Keep the file choice from that response until the stream decision is known.

use std::collections::{HashSet, VecDeque};
use std::time::{Duration, Instant};

use http_inspector_exchange::{Exchange, RecordId, SessionId};
use http_inspector_hls::HlsUrl;

use super::{
    Candidate, Event, FilePlan, IDLE, MAX_RESOURCES, MAX_URL_BYTES, Manifest, Plan, Role, Selection,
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
    // An automatic VOD plan leaves the detector before playback ends. Keep
    // exact member keys for later browser requests, without pinning bodies.
    claimed: HashSet<Resource>,
    order: VecDeque<Resource>,
}

impl Overlap {
    pub(super) fn offer(
        &mut self,
        record: &Exchange,
        url: &HlsUrl,
        file: FilePlan,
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
        let reorder_until = Instant::now() + REORDER;
        self.waiting.push_back(Waiting {
            reorder_until,
            deadline: reorder_until,
            session: record.session(),
            url: url.clone(),
            file,
        });
    }

    pub(super) fn claim(&mut self, session: SessionId, plan: &Plan) {
        let mut remember = |url: &HlsUrl| {
            let key = Resource::new(session, url);
            if self.claimed.insert(key) {
                self.order.push_back(key);
                if self.order.len() > MAX_RESOURCES
                    && let Some(first) = self.order.pop_front()
                {
                    self.claimed.remove(&first);
                }
            }
        };
        match plan {
            Plan::Hls(plan) => {
                for part in &plan.segments {
                    remember(&part.segment.url);
                }
            }
            Plan::Dash(plan) => {
                for part in plan.tracks().flat_map(|t| &t.segments) {
                    remember(&part.url);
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
                match *role {
                    Role::Primary(i) => i == selection.primary,
                    Role::Audio(i) => Some(i) == selection.audio,
                    Role::Init => candidate.selected_init(selection, &item.url),
                }
            });
            if recording {
                continue;
            }
            if !done && Instant::now() < item.deadline && self.waiting.len() < MAX_RECORDS {
                self.waiting.push_back(item);
            } else {
                events.push(Event::File(Box::new(item.file)));
            }
        }
    }
}

impl Candidate {
    fn selected_init(&self, selection: Selection, url: &HlsUrl) -> bool {
        match &self.manifest {
            Manifest::Hls(variants) => variants
                .get(selection.primary)
                .and_then(|v| v.playlist.as_ref()?.init_map.as_ref())
                .is_some_and(|init| &init.url == url),
            Manifest::Dash(session) => std::iter::once(selection.primary)
                .chain(selection.audio)
                .filter_map(|i| session.manifest.representations.get(i)?.init.as_ref())
                .any(|init| &init.url == url),
        }
    }
}
