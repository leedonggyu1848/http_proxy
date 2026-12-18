//! Progress shared between the job and its handle, read as snapshots.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};

use http_inspector_hls::SegmentStatus;
use http_inspector_hls::media::PauseGate;

use super::types::{DashDownloadPhase, DashDownloadProgress, DashTrackProgress};
use crate::plan::DashDownloadPlan;
use http_inspector_hls::media::DownloadTotals;

pub(super) struct SharedProgress {
    pub(super) pause: PauseGate,
    phase: Mutex<DashDownloadPhase>,
    tracks: Mutex<Vec<DashTrackProgress>>,
    pub(super) downloaded_bytes: AtomicU64,
    pub(super) cancelled: AtomicBool,
}

impl SharedProgress {
    pub(super) fn from_plan(plan: &DashDownloadPlan) -> Self {
        let tracks = plan
            .tracks()
            .map(|track| {
                let cached_count = track.segments.iter().filter(|seg| seg.is_cached()).count();
                DashTrackProgress {
                    kind: track.kind,
                    representation_id: track.representation_id.clone(),
                    total: track.segments.len(),
                    completed: cached_count,
                    reused: cached_count,
                    downloaded: 0,
                    statuses: track
                        .segments
                        .iter()
                        .map(|seg| {
                            if seg.is_cached() {
                                SegmentStatus::Cached
                            } else {
                                SegmentStatus::Queued
                            }
                        })
                        .collect(),
                }
            })
            .collect();
        Self {
            phase: Mutex::new(DashDownloadPhase::Downloading),
            tracks: Mutex::new(tracks),
            downloaded_bytes: AtomicU64::new(0),
            pause: PauseGate::default(),
            cancelled: AtomicBool::new(false),
        }
    }

    pub(super) fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    pub(super) fn set_phase(&self, phase: DashDownloadPhase) {
        *self.phase.lock().unwrap_or_else(PoisonError::into_inner) = phase;
    }

    pub(super) fn set_status(&self, track: usize, index: usize, status: SegmentStatus) {
        if let Some(progress) = self
            .tracks
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get_mut(track)
        {
            if status == SegmentStatus::Done {
                progress.completed += 1;
                progress.downloaded += 1;
            }
            if let Some(slot) = progress.statuses.get_mut(index) {
                *slot = status;
            }
        }
    }

    pub(super) fn mark_remaining_cancelled(&self) {
        let mut tracks = self.tracks.lock().unwrap_or_else(PoisonError::into_inner);
        for status in tracks
            .iter_mut()
            .flat_map(|track| track.statuses.iter_mut())
        {
            if matches!(status, SegmentStatus::Queued | SegmentStatus::Downloading) {
                *status = SegmentStatus::Cancelled;
            }
        }
    }

    pub(super) fn totals(&self) -> DownloadTotals {
        let tracks = self.tracks.lock().unwrap_or_else(PoisonError::into_inner);
        DownloadTotals {
            completed: tracks.iter().map(|track| track.completed).sum(),
            reused: tracks.iter().map(|track| track.reused).sum(),
            downloaded_bytes: self.downloaded_bytes.load(Ordering::Acquire),
        }
    }

    pub(super) fn snapshot(&self) -> DashDownloadProgress {
        DashDownloadProgress {
            phase: *self.phase.lock().unwrap_or_else(PoisonError::into_inner),
            tracks: self
                .tracks
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone(),
            downloaded_bytes: self.downloaded_bytes.load(Ordering::Acquire),
            cancelled: self.is_cancelled(),
        }
    }
}
