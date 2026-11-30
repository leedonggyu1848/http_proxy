//! Forwarding-path side of the store: `BodyRecorder` copies each forwarded
//! chunk into the bounded writer queue without waiting for the disk.

use std::sync::atomic::Ordering;
use std::sync::mpsc::TrySendError;

use http_inspector_exchange::{BodyLifecycle, BodySide};

use super::index::{BodyKey, Index};
use super::writer::Command;
use super::{BodyStore, QUEUE_BYTES, StoreGap, lock_recovering};

/// Copies one forwarded body into the store.
///
/// After the first chunk that cannot be stored, later chunks are skipped so
/// the stored bytes are always an exact prefix of the body.
pub(crate) struct BodyRecorder {
    store: BodyStore,
    key: BodyKey,
    stopped: bool,
    ended: bool,
}

impl BodyRecorder {
    pub(crate) fn new(store: BodyStore, record: u64, side: BodySide) -> Self {
        let key = BodyKey { record, side };
        store.update_index(|index| index.begin(key));
        Self {
            store,
            key,
            stopped: false,
            ended: false,
        }
    }

    pub(crate) fn observe(&mut self, data: &[u8]) {
        if self.stopped || data.is_empty() {
            return;
        }
        if let Err(gap) = self.store.offer(self.key, data) {
            self.stopped = true;
            self.store.shared.mark_gap(self.key, gap);
        }
    }

    /// Records how the body ended. Only the first call has an effect.
    pub(crate) fn end(&mut self, lifecycle: BodyLifecycle) {
        if !self.ended {
            self.ended = true;
            let key = self.key;
            self.store.update_index(|index| index.end(key, lifecycle));
        }
    }
}

impl BodyStore {
    /// Queues a copy of `data` without waiting for the writer.
    fn offer(&self, key: BodyKey, data: &[u8]) -> Result<(), StoreGap> {
        let shared = &self.shared;
        if shared.closing.load(Ordering::Acquire) {
            return Err(StoreGap::StoreClosed);
        }
        if shared.failed.load(Ordering::Acquire) {
            return Err(StoreGap::WriteFailed);
        }
        if shared.disk_low.load(Ordering::Acquire) {
            return Err(StoreGap::LowDiskSpace);
        }
        let length = u64::try_from(data.len()).unwrap_or(u64::MAX);
        if !shared.reserve(length) {
            return Err(StoreGap::SessionLimit);
        }
        let release = |gap| {
            shared.used_bytes.fetch_sub(length, Ordering::AcqRel);
            shared.queued_bytes.fetch_sub(length, Ordering::AcqRel);
            gap
        };
        let queued = shared.queued_bytes.fetch_add(length, Ordering::AcqRel);
        if queued.saturating_add(length) > QUEUE_BYTES {
            return Err(release(StoreGap::QueueFull));
        }
        let command = Command::Chunk {
            key,
            bytes: data.to_vec(),
        };
        match self.sender.try_send(command) {
            Ok(()) => Ok(()),
            Err(TrySendError::Full(_)) => Err(release(StoreGap::QueueFull)),
            Err(TrySendError::Disconnected(_)) => Err(release(StoreGap::StoreClosed)),
        }
    }

    fn update_index(&self, update: impl FnOnce(&mut Index)) {
        update(&mut lock_recovering(&self.shared.index));
    }
}
