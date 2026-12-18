//! Forwarding-path side of the store: `BodyRecorder` queues each forwarded
//! chunk into the bounded writer queue without waiting for the disk.

use std::sync::atomic::Ordering;
use std::sync::mpsc::TrySendError;

use bytes::Bytes;
use http_inspector_exchange::{BodyLifecycle, BodySide};

use super::index::{BodyKey, Index};
use super::writer::Command;
use super::{BodyStore, QUEUE_BYTES, StoreGap, lock_recovering};

/// Copies one forwarded body into the store.
///
/// After the first chunk that cannot be stored, later chunks are skipped so
/// the stored bytes are always an exact prefix of the body.
pub struct BodyRecorder {
    store: BodyStore,
    key: BodyKey,
    stopped: bool,
    ended: bool,
}

impl BodyRecorder {
    #[must_use]
    pub fn new(store: BodyStore, record: u64, side: BodySide) -> Self {
        let key = BodyKey { record, side };
        store.update_index(|index| index.begin(key));
        Self {
            store,
            key,
            stopped: false,
            ended: false,
        }
    }

    pub fn observe(&mut self, data: &[u8]) {
        self.record(data.len(), || Bytes::copy_from_slice(data));
    }

    /// Share forwarded frames with the writer. Copy small slices so a short
    /// tail does not keep an entire receive buffer alive in the queue.
    pub fn observe_bytes(&mut self, data: &Bytes) {
        if data.len() < 1024 {
            self.observe(data);
        } else {
            self.record(data.len(), || data.clone());
        }
    }

    fn record(&mut self, len: usize, bytes: impl FnOnce() -> Bytes) {
        if self.stopped || len == 0 {
            return;
        }
        if let Err(gap) = self.store.offer(self.key, len, bytes) {
            self.stopped = true;
            self.store.shared.mark_gap(self.key, gap);
        }
    }

    /// Records how the body ended. Only the first call has an effect.
    pub fn end(&mut self, lifecycle: BodyLifecycle) {
        if !self.ended {
            self.ended = true;
            let key = self.key;
            self.store.update_index(|index| index.end(key, lifecycle));
        }
    }
}

impl BodyStore {
    /// Acquire the bytes only after reserving space in both budgets.
    fn offer(
        &self,
        key: BodyKey,
        len: usize,
        bytes: impl FnOnce() -> Bytes,
    ) -> Result<(), StoreGap> {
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
        let length = u64::try_from(len).unwrap_or(u64::MAX);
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
            bytes: bytes(),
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
