//! Shared GUI download queue for captured files and HLS/DASH media.
//! The CLI never constructs a manager or starts an observer.

mod files;
mod job;
mod observe;
mod worker;

use std::collections::HashSet;
use std::net::SocketAddr;
use std::path::PathBuf;

use http_inspector_dash::{DashDownloadOutcome, DashDownloadPlan, DashStartError};
use http_inspector_hls::{
    HlsDownloadOutcome, ManualCredentialsError, ManualStartError, MediaDownloadPlan,
};

pub use self::job::{FileError, Job, JobId, Status};
use self::job::{Playback, Target};
use self::observe::{Event, Plan, Ready, Recording};
use self::worker::{Control, Worker};
use crate::Wake;
use crate::exchange::{Exchange, RecordId};
use crate::hls::ManualAuth;
use crate::session::{MAX_RECORDS, Session};
use crate::settings::{DownloadMode, MediaSettings};
use crate::storage::Storage;

const HISTORY_LIMIT: usize = 100;
// Retry plans pin cached exchanges and signed URLs, so keep far fewer of them
// than the lightweight rows. Pruning never deletes a published file.
const RETRY_LIMIT: usize = 8;
const AUTOMATIC_QUEUE_LIMIT: usize = 32;
// Ordinary page assets are lightweight single responses. Reserve a separate
// backlog so a page with many images cannot use all streaming job slots.
const FILE_QUEUE_LIMIT: usize = MAX_RECORDS;

/// Snapshot the published outputs before asking for confirmation.
pub struct DownloadDeletion(Vec<(JobId, PathBuf, u64)>);

impl DownloadDeletion {
    pub fn paths(&self) -> impl ExactSizeIterator<Item = &std::path::Path> {
        self.0.iter().map(|(_, path, _)| path.as_path())
    }

    /// Run off the UI thread. Skip missing files, links and size mismatches.
    #[must_use]
    pub fn delete(self) -> HashSet<JobId> {
        self.0
            .into_iter()
            .filter_map(|(id, path, bytes)| {
                let metadata = path.symlink_metadata().ok()?;
                if !metadata.is_file() || metadata.len() != bytes {
                    return None;
                }
                std::fs::remove_file(path).ok().map(|()| id)
            })
            .collect()
    }
}

#[derive(Default)]
pub struct MediaManager {
    settings: MediaSettings,
    jobs: Vec<Job>,
    next_id: u64,
    last_pruned: u64,
    notice: Option<JobId>,
    pending: Vec<Exchange>,
    workers: Vec<Worker>,
    file_history: files::FileHistory,
    proxy: Option<SocketAddr>,
}

impl MediaManager {
    #[must_use]
    pub fn new(settings: MediaSettings) -> Self {
        let mut manager = Self::default();
        manager.configure(settings);
        manager
    }

    #[must_use]
    pub const fn settings(&self) -> &MediaSettings {
        &self.settings
    }

    /// Invalid policies fail closed. A change to the capture policy finalizes
    /// existing recordings in their original destination before switching.
    pub fn configure(&mut self, settings: MediaSettings) {
        let settings = if settings.validate().is_ok() {
            settings
        } else {
            MediaSettings::default()
        };
        self.settings.notify = settings.notify;
        self.settings.concurrency = settings.concurrency;
        if !settings.notify {
            self.notice = None;
        }
        if self.settings != settings {
            if self.settings.same_stream_policy(&settings) {
                if let Some(worker) = self.workers.last_mut().filter(|worker| !worker.finishing) {
                    worker.update_file_choices(settings.clone());
                }
            } else {
                self.finish_capture();
            }
            self.settings = settings;
        }
    }

    /// Call after each `Session::poll`, including frames with zero new arrivals.
    pub fn capture(&mut self, session: &Session, arrived: usize, storage: &Storage, wake: Wake) {
        if !self.settings.enabled() {
            return;
        }
        let proxy = session.capture().proxy_addr();
        let stopped = self.proxy.is_some() && proxy.is_none();
        if self.proxy.is_some() && proxy.is_some() && proxy != self.proxy {
            self.finish_capture();
        }
        let ready = worker::settled(
            &mut self.pending,
            session,
            arrived,
            self.settings.has_files(),
        );
        // A pending body can reach EOF between the last GUI frame and exit.
        // Keep a worker with its storage and target available for that flush.
        if !ready.is_empty() || (self.settings.has_files() && !self.pending.is_empty()) {
            if self.workers.last().is_none_or(|worker| worker.finishing) {
                let target = Target {
                    directory: self.settings.directory.clone(),
                    storage: storage.clone(),
                    proxy_addr: proxy.or(self.proxy),
                    wake,
                };
                match Worker::new(self.settings.clone(), target, self.file_history.clone()) {
                    Ok(worker) => self.workers.push(worker),
                    Err(error) => tracing::warn!(%error, "failed to start playback detection"),
                }
            }
            if let Some(worker) = self.workers.last_mut().filter(|worker| !worker.finishing) {
                worker.observe(ready);
            }
        }
        if stopped {
            self.finish_capture();
        }
        self.proxy = proxy;
    }

    fn finish_capture(&mut self) {
        if let Some(worker) = self.workers.last_mut().filter(|worker| !worker.finishing) {
            worker.observe(worker::completed(&mut self.pending));
            worker.finish();
        }
        self.pending.clear();
        self.proxy = None;
    }

    /// Forget deleted evidence without cancelling downloads or recordings.
    /// An unrelated domain can be removed while a live capture is running.
    pub fn records_removed(&mut self, removed: &HashSet<RecordId>) {
        self.pending
            .retain(|record| !removed.contains(&record.id()));
        for worker in &mut self.workers {
            worker.records_removed(removed);
        }
    }

    /// Clearing the session invalidates all outstanding observation results.
    /// Display-list eviction alone must leave a live recording intact.
    pub fn reset(&mut self) {
        self.pending.clear();
        self.workers.clear();
        self.file_history = files::FileHistory::default();
        for job in &mut self.jobs {
            if job.playback.take().is_some() {
                job.recording = None;
            }
            if job.status == Status::Recording || (job.automatic && !job.running()) {
                job.cancel();
            }
            if job.can_retry() {
                job.forget_request();
            }
        }
    }

    /// On application exit, flush recordings and wait for temporary download
    /// workspaces to be cleaned up. No new network download is started.
    pub fn shutdown(&mut self) {
        self.finish_capture();
        self.poll_workers(true);
        for job in &mut self.jobs {
            if job.can_flush() {
                job.pause(false);
            } else {
                job.cancel();
            }
        }
        for job in &mut self.jobs {
            job.wait();
            job.fall_back();
        }
        for job in self
            .jobs
            .iter_mut()
            .filter(|job| job.status == Status::Queued)
        {
            if job.start(None).is_ok() {
                job.wait();
            }
        }
        self.jobs.retain(|job| !job.duplicate());
    }

    #[must_use]
    pub fn jobs(&self) -> &[Job] {
        &self.jobs
    }

    #[must_use]
    pub fn job(&self, id: JobId) -> Option<&Job> {
        self.jobs.iter().find(|job| job.id == id)
    }

    #[must_use]
    pub fn plan_deletion(&self, ids: &HashSet<JobId>) -> DownloadDeletion {
        DownloadDeletion(
            self.jobs
                .iter()
                .filter(|job| ids.contains(&job.id) && !job.status.active())
                .filter_map(|job| Some((job.id, job.path.clone()?, job.bytes)))
                .collect(),
        )
    }

    /// Keep live jobs attached to their workers even for stale UI selections.
    pub fn remove_history(&mut self, ids: &HashSet<JobId>) {
        self.jobs
            .retain(|job| job.status.active() || !ids.contains(&job.id));
        if self.notice.is_some_and(|id| self.job(id).is_none()) {
            self.notice = None;
        }
    }

    fn job_mut(&mut self, id: JobId) -> Option<&mut Job> {
        self.jobs.iter_mut().find(|job| job.id == id)
    }

    fn new_job(&mut self, target: &Target) -> Job {
        self.next_id += 1;
        Job::new(JobId(self.next_id), target.directory.clone())
    }

    #[must_use]
    pub fn active_count(&self) -> usize {
        self.jobs.iter().filter(|job| job.status.active()).count()
    }

    pub const fn take_notice(&mut self) -> Option<JobId> {
        self.notice.take()
    }

    pub fn set_quality(&mut self, id: JobId, quality: Option<u32>) {
        if let Some(job) = self.job_mut(id) {
            job.quality = quality;
        }
    }

    #[must_use]
    pub fn has_slot(&self) -> bool {
        self.slots() > 0
    }

    fn slots(&self) -> usize {
        self.settings
            .concurrency
            .saturating_sub(self.jobs.iter().filter(|job| job.running()).count())
    }

    pub fn pause(&mut self, id: JobId, paused: bool) {
        if let Some(job) = self.job_mut(id) {
            job.pause(paused);
        }
    }

    pub fn cancel(&mut self, id: JobId) {
        self.control(id, Control::Cancel);
        if let Some(job) = self.job_mut(id) {
            job.playback = None;
            job.cancel();
        }
    }

    pub fn stop(&mut self, id: JobId) {
        self.control(id, Control::Stop);
    }

    fn control(&mut self, id: JobId, command: fn(RecordId) -> Control) {
        if let Some(job) = self.job(id)
            && (job.status == Status::Recording || job.playback.is_some())
            && let Some(recording) = job.recording
            && let Some(worker) = self.workers.last_mut().filter(|worker| !worker.finishing)
        {
            worker.control(command(recording));
        }
    }

    pub fn retry(&mut self, id: JobId) {
        if let Some(job) = self.job_mut(id).filter(|job| job.can_retry()) {
            job.retry();
        }
    }

    /// A busy manager leaves the job awaiting credentials. It cannot retain
    /// the user's input for later automatic submission.
    pub fn authenticate(
        &mut self,
        id: JobId,
        auth: ManualAuth,
    ) -> Result<(), ManualCredentialsError> {
        let free = self.has_slot();
        let job = self
            .job_mut(id)
            .filter(|job| job.status == Status::Auth && job.can_retry())
            .ok_or(ManualCredentialsError::NotEligible)?;
        let credentials = job.credentials(auth)?;
        if free {
            job.start(credentials)?;
        }
        Ok(())
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "mirrors hls::start_download_with_manual with a manager receiver"
    )]
    pub fn start_hls(
        &mut self,
        plan: MediaDownloadPlan,
        directory: PathBuf,
        proxy_addr: Option<SocketAddr>,
        storage: &Storage,
        wake: Wake,
        auth: ManualAuth,
    ) -> Result<JobId, ManualStartError> {
        let target = Target {
            directory,
            storage: storage.clone(),
            proxy_addr,
            wake,
        };
        let job = self
            .manual(Plan::Hls(Box::new(plan)), target, auth)
            .map_err(ManualStartError::Credentials)?;
        if let Some(HlsDownloadOutcome::Failed(error)) = job.hls_outcome() {
            return Err(ManualStartError::Download(error.clone()));
        }
        Ok(self.add(job))
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "mirrors dash::start_download_with_manual with a manager receiver"
    )]
    pub fn start_dash(
        &mut self,
        plan: DashDownloadPlan,
        directory: PathBuf,
        proxy_addr: Option<SocketAddr>,
        storage: &Storage,
        wake: Wake,
        auth: ManualAuth,
    ) -> Result<JobId, DashStartError> {
        let target = Target {
            directory,
            storage: storage.clone(),
            proxy_addr,
            wake,
        };
        let job = self
            .manual(Plan::Dash(Box::new(plan)), target, auth)
            .map_err(DashStartError::Credentials)?;
        if let Some(DashDownloadOutcome::Failed(error)) = job.dash_outcome() {
            return Err(DashStartError::Download(error.clone()));
        }
        Ok(self.add(job))
    }

    fn manual(
        &mut self,
        plan: Plan,
        target: Target,
        auth: ManualAuth,
    ) -> Result<Job, ManualCredentialsError> {
        let mut job = self.new_job(&target);
        job.queue(plan, target, None);
        let credentials = job.credentials(auth)?;
        if self.has_slot() {
            job.start(credentials)?;
        } else if credentials.is_some() {
            job.finish_as(Status::Auth);
        }
        Ok(job)
    }

    fn add(&mut self, job: Job) -> JobId {
        let id = job.id;
        if !job.status.active() && self.settings.notify {
            self.notice = Some(id);
        }
        self.jobs.push(job);
        id
    }

    /// Advance workers, release finished handles and fill free slots. Paused
    /// and cancelling transfers keep their slot until their engine exits.
    pub fn poll(&mut self) {
        self.poll_workers(false);
        self.jobs.retain_mut(|job| {
            let finished = job.poll();
            if job.duplicate() {
                return false;
            }
            if finished && !job.fall_back() && self.settings.notify {
                self.notice = Some(job.id);
            }
            true
        });
        let mut slots = self.slots();
        for job in self
            .jobs
            .iter_mut()
            .filter(|job| job.status == Status::Queued)
        {
            if slots == 0 {
                break;
            }
            if job.start(None).is_err() {
                job.finish_as(Status::Auth);
            }
            if job.running() {
                slots -= 1;
            } else if !job.fall_back() && self.settings.notify {
                self.notice = Some(job.id);
            }
        }
        for job in &mut self.jobs {
            if !job.status.active()
                && job.playback.take().is_some()
                && let Some(id) = job.recording
                && let Some(worker) = self.workers.last_mut().filter(|worker| !worker.finishing)
            {
                worker.control(Control::Cancel(id));
            }
        }
        self.prune();
    }

    fn poll_workers(&mut self, wait: bool) {
        let mut workers = std::mem::take(&mut self.workers);
        let mut remaining = FILE_QUEUE_LIMIT.saturating_sub(
            self.jobs
                .iter()
                .filter(|job| job.file_format.is_some() && job.status.active())
                .count(),
        );
        for worker in &mut workers {
            for event in worker.poll(wait) {
                match event {
                    Event::File(file) => {
                        let mut job = self.new_job(&worker.target);
                        job.automatic = true;
                        job.queue_file(file, worker.target.clone());
                        if remaining == 0 {
                            job.forget_request();
                            job.finish_as(Status::Incomplete);
                        } else {
                            remaining -= 1;
                        }
                        self.add(job);
                    }
                    Event::Recording(info) => self.observe_recording(info, worker),
                    Event::Ready { recording, job } => {
                        self.finalize(recording, job, &worker.target);
                    }
                    Event::Full { playback, job } => {
                        if worker.finishing || self.settings.mode != DownloadMode::Full {
                            if let Some(info) = playback {
                                self.observe_recording(info, worker);
                            }
                        } else {
                            if self.at_capacity()
                                && let Some(info) = &playback
                            {
                                worker.control(Control::Cancel(info.id));
                            }
                            self.automatic(job, &worker.target, playback);
                        }
                    }
                    Event::Incomplete(id) => self.incomplete(id),
                }
            }
        }
        workers.retain(|worker| !worker.done);
        self.workers = workers;
    }

    fn observe_recording(&mut self, info: Recording, worker: &mut Worker) {
        if let Some(job) = self.recording(info.id) {
            if job.status == Status::Recording {
                job.record(info);
            } else if let Some(Playback::Collecting(current)) = &mut job.playback {
                *current = info;
            }
            return;
        }
        let mut job = self.new_job(&worker.target);
        let id = info.id;
        job.record(info);
        if self.at_capacity() {
            if !worker.finishing {
                worker.control(Control::Cancel(id));
            }
            job.finish_as(Status::Incomplete);
        }
        self.add(job);
    }

    fn recording(&mut self, id: RecordId) -> Option<&mut Job> {
        self.jobs.iter_mut().find(|job| job.recording == Some(id))
    }

    fn incomplete(&mut self, id: RecordId) {
        let notify = self.settings.notify;
        if let Some(job) = self.recording(id) {
            job.playback = None;
            if job.status != Status::Recording {
                return;
            }
            job.finish_as(Status::Incomplete);
            if notify {
                self.notice = Some(job.id);
            }
        }
    }

    fn finalize(&mut self, id: RecordId, mut ready: Ready, target: &Target) {
        if !cached(&ready.plan) {
            self.incomplete(id);
            return;
        }
        // A recording must never issue new requests, even if a later detector
        // accidentally supplies a nonempty list of allowed download origins.
        ready.origins.clear();
        if let Some(job) = self.recording(id) {
            if job.status == Status::Recording {
                job.ready(ready, target.clone());
            } else if job.playback.is_some() {
                job.playback = Some(Playback::Captured(ready, target.clone()));
            }
        }
    }

    fn at_capacity(&self) -> bool {
        self.jobs
            .iter()
            .filter(|job| job.automatic && job.file_format.is_none() && job.status.active())
            .count()
            >= AUTOMATIC_QUEUE_LIMIT
    }

    fn automatic(&mut self, ready: Ready, target: &Target, playback: Option<Recording>) {
        // Only Full mode may admit plans without a tracked recording.
        if self.settings.mode != DownloadMode::Full {
            return;
        }
        let mut job = self.new_job(target);
        job.ready(ready, target.clone());
        job.recording = playback.as_ref().map(|info| info.id);
        if self.at_capacity() {
            job.forget_request();
            job.finish_as(Status::Incomplete);
        } else {
            job.playback = playback.map(Playback::Collecting);
        }
        self.add(job);
    }

    fn prune(&mut self) {
        // Do not reorder the table or queue. A long-running video can finish
        // after hundreds of files created later, and is then the newest result.
        let newest = self
            .jobs
            .iter()
            .filter_map(|job| job.finished_order)
            .max()
            .unwrap_or_default();
        if newest <= self.last_pruned {
            return;
        }
        self.last_pruned = newest;
        let mut results: Vec<_> = self
            .jobs
            .iter_mut()
            .filter_map(|job| job.finished_order.map(|order| (order, job)))
            .collect();
        results.sort_unstable_by_key(|(order, _)| std::cmp::Reverse(*order));
        for (_, job) in results
            .iter_mut()
            .filter(|(_, job)| job.can_retry())
            .skip(RETRY_LIMIT)
        {
            job.forget_request();
        }
        if let Some(cutoff) = results.get(HISTORY_LIMIT).map(|(order, _)| *order) {
            self.jobs
                .retain(|job| job.finished_order.is_none_or(|order| order > cutoff));
        }
    }
}

fn cached(plan: &Plan) -> bool {
    match plan {
        Plan::Hls(plan) => plan
            .segments
            .iter()
            .all(http_inspector_hls::SegmentPlan::is_cached),
        Plan::Dash(plan) => plan
            .segments()
            .all(http_inspector_dash::DashSegmentPlan::is_cached),
    }
}

#[cfg(test)]
mod tests;
