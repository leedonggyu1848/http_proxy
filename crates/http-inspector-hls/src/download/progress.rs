//! Progress shared between the download job and its handle: atomic counters,
//! the current phase, and per-segment status, read as snapshots.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

use super::super::plan::MediaDownloadPlan;
use super::types::{HlsDownloadPhase, HlsDownloadProgress, SegmentStatus};
use crate::media::DownloadTotals;
use crate::pause::PauseGate;

pub(super) struct SharedProgress {
    pub(super) pause: PauseGate,
    phase: Mutex<HlsDownloadPhase>,
    total_segments: usize,
    reused_segments: usize,
    pub(super) completed_segments: AtomicUsize,
    pub(super) downloaded_segments: AtomicUsize,
    pub(super) downloaded_bytes: AtomicU64,
    pub(super) cancelled: AtomicBool,
    segment_statuses: Mutex<Vec<SegmentStatus>>,
}

impl SharedProgress {
    pub(super) fn from_plan(plan: &MediaDownloadPlan) -> Self {
        let segment_statuses: Vec<SegmentStatus> = plan
            .segments
            .iter()
            .map(|seg| {
                if seg.is_cached() {
                    SegmentStatus::Cached
                } else {
                    SegmentStatus::Queued
                }
            })
            .collect();
        Self {
            phase: Mutex::new(HlsDownloadPhase::Downloading),
            total_segments: plan.segments.len(),
            reused_segments: plan.cached_count,
            completed_segments: AtomicUsize::new(plan.cached_count),
            downloaded_segments: AtomicUsize::new(0),
            downloaded_bytes: AtomicU64::new(0),
            pause: PauseGate::default(),
            cancelled: AtomicBool::new(false),
            segment_statuses: Mutex::new(segment_statuses),
        }
    }

    pub(super) fn set_phase(&self, phase: HlsDownloadPhase) {
        *self
            .phase
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = phase;
    }

    pub(super) fn set_segment_status(&self, index: usize, status: SegmentStatus) {
        let mut guard = self
            .segment_statuses
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(slot) = guard.get_mut(index) {
            *slot = status;
        }
    }

    pub(super) fn mark_remaining_cancelled(&self) {
        let mut guard = self
            .segment_statuses
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for status in guard.iter_mut() {
            if matches!(status, SegmentStatus::Queued | SegmentStatus::Downloading) {
                *status = SegmentStatus::Cancelled;
            }
        }
    }

    pub(super) fn totals(&self) -> DownloadTotals {
        DownloadTotals {
            completed: self.completed_segments.load(Ordering::Acquire),
            reused: self.reused_segments,
            downloaded_bytes: self.downloaded_bytes.load(Ordering::Acquire),
        }
    }

    pub(super) fn snapshot(&self) -> HlsDownloadProgress {
        let phase = *self
            .phase
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let segment_statuses = self
            .segment_statuses
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        HlsDownloadProgress {
            phase,
            total_segments: self.total_segments,
            completed_segments: self.completed_segments.load(Ordering::Acquire),
            reused_segments: self.reused_segments,
            downloaded_segments: self.downloaded_segments.load(Ordering::Acquire),
            downloaded_bytes: self.downloaded_bytes.load(Ordering::Acquire),
            cancelled: self.cancelled.load(Ordering::Acquire),
            segment_statuses,
        }
    }
}
