//! Keep parsing, storage barriers and live-recording timers off the UI thread.
//! At most one batch is in flight and one is collecting on the UI side.

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::time::{Duration, Instant};

use super::files::FileHistory;
use super::job::Target;
use super::observe::{Detector, Event};
use crate::exchange::{BodyLifecycle, Exchange, Outcome, RecordId};
use crate::session::{MAX_RECORDS, Session};
use crate::settings::MediaSettings;

const TICK: Duration = Duration::from_secs(5);

#[derive(Default)]
struct Batch {
    // Keep the selection made when a response finished. An image already in
    // the queue must not be saved because a box was checked a frame later.
    records: Vec<(Exchange, Arc<MediaSettings>)>,
    controls: Vec<Control>,
    removed: HashSet<RecordId>,
    finish: bool,
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum Control {
    Stop(RecordId),
    Cancel(RecordId),
}

struct Reply {
    events: Vec<Event>,
    ack: bool,
    done: bool,
}

pub(super) struct Worker {
    pub target: Target,
    pub finishing: bool,
    pub done: bool,
    settings: Arc<MediaSettings>,
    pending: Batch,
    busy: bool,
    send: SyncSender<Batch>,
    receive: Receiver<Reply>,
}

impl Worker {
    pub(super) fn new(
        settings: MediaSettings,
        target: Target,
        history: FileHistory,
    ) -> std::io::Result<Self> {
        let (send, input) = mpsc::sync_channel(1);
        let (output, receive) = mpsc::sync_channel(2);
        let worker_target = target.clone();
        let settings = Arc::new(settings);
        let stream_policy = settings.clone();
        std::thread::Builder::new()
            .name("playback-detector".to_owned())
            .spawn(move || run(&input, &output, &worker_target, &stream_policy, history))?;
        Ok(Self {
            target,
            finishing: false,
            done: false,
            settings,
            pending: Batch::default(),
            busy: false,
            send,
            receive,
        })
    }

    pub(super) fn update_file_choices(&mut self, settings: MediaSettings) {
        self.settings = Arc::new(settings);
    }

    pub(super) fn observe(&mut self, records: Vec<Exchange>) {
        self.pending.records.extend(
            records
                .into_iter()
                .map(|record| (record, self.settings.clone())),
        );
        bound(&mut self.pending.records);
    }

    pub(super) fn records_removed(&mut self, removed: &HashSet<RecordId>) {
        self.pending
            .records
            .retain(|(r, _)| !removed.contains(&r.id()));
        self.pending.removed.extend(removed);
        self.dispatch();
    }

    pub(super) fn control(&mut self, command: Control) {
        if !self.pending.controls.contains(&command) {
            self.pending.controls.push(command);
            self.dispatch();
        }
    }

    pub(super) const fn finish(&mut self) {
        self.finishing = true;
        self.pending.finish = true;
    }

    // Only shutdown may block to flush the last recording.
    pub(super) fn poll(&mut self, wait: bool) -> Vec<Event> {
        let mut events = Vec::new();
        while !self.done {
            self.dispatch();
            let reply = if wait {
                self.receive.recv().ok()
            } else {
                match self.receive.try_recv() {
                    Ok(reply) => Some(reply),
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => None,
                }
            };
            let Some(reply) = reply else {
                self.done = true;
                break;
            };
            events.extend(reply.events);
            self.done = reply.done;
            if reply.ack {
                self.busy = false;
            }
        }
        events
    }

    fn dispatch(&mut self) {
        if self.busy
            || (self.pending.records.is_empty()
                && self.pending.controls.is_empty()
                && self.pending.removed.is_empty()
                && !self.pending.finish)
        {
            return;
        }
        // An acknowledgement means the previous batch was already consumed.
        self.busy = self
            .send
            .try_send(std::mem::take(&mut self.pending))
            .is_ok();
        self.done = !self.busy;
    }
}

fn run(
    input: &Receiver<Batch>,
    output: &SyncSender<Reply>,
    target: &Target,
    stream_policy: &MediaSettings,
    history: FileHistory,
) {
    let mut detector = Detector::new(history);
    let mut tick = Instant::now();
    loop {
        let mut wait = TICK.saturating_sub(tick.elapsed());
        if let Some(deadline) = detector.wake_after() {
            wait = wait.min(deadline);
        }
        let batch = match input.recv_timeout(wait) {
            Ok(batch) => Some(batch),
            Err(mpsc::RecvTimeoutError::Timeout) => None,
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        };
        let mut events = Vec::new();
        let ack = batch.is_some();
        let done = batch.as_ref().is_some_and(|batch| batch.finish);
        if let Some(batch) = batch {
            if !batch.removed.is_empty() {
                detector.records_removed(&batch.removed);
            }
            for group in batch.records.chunk_by(|a, b| Arc::ptr_eq(&a.1, &b.1)) {
                if let Some((_, settings)) = group.first() {
                    events.extend(detector.observe(
                        group.iter().map(|(record, _)| record),
                        settings,
                        &target.storage,
                    ));
                }
            }
            for control in batch.controls {
                match control {
                    Control::Stop(id) => events.push(detector.stop(id)),
                    Control::Cancel(id) => detector.cancel(id),
                }
            }
        }
        if done {
            events.extend(detector.finish_all(stream_policy));
        } else if !ack || tick.elapsed() >= TICK {
            events.extend(detector.tick(stream_policy));
            tick = Instant::now();
        }
        if ack || !events.is_empty() {
            if output.send(Reply { events, ack, done }).is_err() {
                break;
            }
            (target.wake)();
        }
        if done {
            break;
        }
    }
}

// An exchange can enter Session before either headers or body EOF. Track only
// new responses, retaining a shared handle across display-list eviction.
pub(super) fn settled(
    pending: &mut Vec<Exchange>,
    session: &Session,
    arrived: usize,
    files: bool,
) -> Vec<Exchange> {
    let records = session.records();
    pending.extend(
        records
            .iter()
            .skip(records.len().saturating_sub(arrived))
            .filter(|record| {
                record.replay_of().is_none()
                    && (record.request().method() == http::Method::GET
                        || (files
                            && !matches!(
                                *record.request().method(),
                                http::Method::CONNECT | http::Method::HEAD
                            )))
            })
            .cloned(),
    );
    completed(pending)
}

pub(super) fn completed(pending: &mut Vec<Exchange>) -> Vec<Exchange> {
    let mut ready = Vec::new();
    pending.retain(|record| match record.outcome() {
        Outcome::InFlight => true,
        Outcome::Response(response) if response.status().is_success() => {
            match response.body().lifecycle() {
                BodyLifecycle::Streaming => true,
                BodyLifecycle::Complete => {
                    ready.push(record.clone());
                    false
                }
                BodyLifecycle::Interrupted | BodyLifecycle::Cancelled => false,
            }
        }
        _ => false,
    });
    bound(pending);
    ready
}

fn bound<T>(records: &mut Vec<T>) {
    let overflow = records.len().saturating_sub(MAX_RECORDS);
    if overflow > 0 {
        records.drain(..overflow);
    }
}
