//! Session body storage, reads, saves, and exports.

mod bulk;
mod export;

use bulk::bodies_to_save;
pub use bulk::{BulkBodyFormat, BulkLayout, BulkRun, BulkSides, BulkSummary};
pub use export::{MapExportFormat, export_har, map_export_text};

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::Receiver;

use http_inspector_exchange::{BodySide, BodySource, Exchange, ReadBodyOutcome, RecordId};
use http_inspector_store::body_store::response_range;
use http_inspector_store::{
    BODY_STORE_LIMIT_BYTES, BODY_STORE_MIN_FREE_BYTES, BodyStore, PreviewBodies,
};

use crate::settings;

pub use http_inspector_file::save::{
    BODIES_FOLDER_PREFIX, MissingSaveDirectory, existing_directory, is_missing_directory,
    new_folder_path, save_bytes_new, save_rgba_png, unique_file_path,
};
pub use http_inspector_store::{
    ContentRange, RangePlan, SaveBody, SaveFormat, SavedBody, StoreGap, StoredBody, ViewCoverage,
    ViewRead,
};

const MIB: u64 = 1024 * 1024;
pub const DEFAULT_LIMIT_MIB: u64 = BODY_STORE_LIMIT_BYTES / MIB;
/// Maximum number of bytes read into memory for displaying a single body.
pub const VIEW_BODY_LIMIT_BYTES: usize = 64 * 1024 * 1024;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum StoreInitError {
    NoCacheDirectory,
    Open(String),
}

#[derive(Clone, Debug, Default)]
pub struct StoreStatus {
    pub directory: PathBuf,
    pub used_bytes: u64,
    pub error: Option<String>,
    pub limit_reached: bool,
    pub limit_bytes: u64,
    pub low_disk_space: bool,
    pub min_free_bytes: u64,
}

/// Owns the body store and keeps its handle inside the app crate.
#[derive(Clone)]
pub struct Storage {
    store: Option<BodyStore>,
    init_error: Option<StoreInitError>,
}

impl Storage {
    #[must_use]
    pub fn open(limit_mib: u64) -> Self {
        let Some(root) = settings::body_store_directory() else {
            return Self {
                store: None,
                init_error: Some(StoreInitError::NoCacheDirectory),
            };
        };
        Self::at(&root, limit_mib, BODY_STORE_MIN_FREE_BYTES)
    }

    #[must_use]
    pub fn at(root: &Path, limit_mib: u64, min_free_bytes: u64) -> Self {
        match BodyStore::with_limits(root, limit_mib * MIB, min_free_bytes) {
            Ok(store) => Self {
                store: Some(store),
                init_error: None,
            },
            Err(error) => Self {
                store: None,
                init_error: Some(StoreInitError::Open(error.to_string())),
            },
        }
    }

    #[must_use]
    pub const fn unavailable() -> Self {
        Self {
            store: None,
            init_error: None,
        }
    }

    #[must_use]
    pub const fn is_available(&self) -> bool {
        self.store.is_some()
    }

    #[must_use]
    pub const fn init_error(&self) -> Option<&StoreInitError> {
        self.init_error.as_ref()
    }

    #[must_use]
    pub fn body_source(&self) -> Arc<dyn BodySource> {
        self.store.as_ref().map_or_else(
            || Arc::new(PreviewBodies) as Arc<dyn BodySource>,
            |store| Arc::new(store.clone()) as Arc<dyn BodySource>,
        )
    }

    pub(crate) const fn store(&self) -> Option<&BodyStore> {
        self.store.as_ref()
    }

    #[must_use]
    pub fn status(&self) -> Option<StoreStatus> {
        self.store.as_ref().map(|store| StoreStatus {
            directory: store.directory().to_path_buf(),
            used_bytes: store.used_bytes(),
            error: store.error(),
            limit_reached: store.limit_reached(),
            limit_bytes: store.limit_bytes(),
            low_disk_space: store.low_disk_space(),
            min_free_bytes: store.min_free_bytes(),
        })
    }

    pub fn set_limit_mib(&self, limit_mib: u64) {
        if let Some(store) = &self.store {
            store.set_limit_bytes(limit_mib * MIB);
        }
    }

    #[must_use]
    pub fn body(&self, record: RecordId, side: BodySide) -> Option<StoredBody> {
        self.store.as_ref()?.body(record, side)
    }

    #[must_use]
    pub fn read(&self, record: &Exchange, side: BodySide, max_bytes: usize) -> ReadBodyOutcome {
        self.store.as_ref().map_or_else(
            || PreviewBodies.read(record, side, max_bytes),
            |store| store.read(record, side, max_bytes),
        )
    }

    /// Reads and decompresses one body for display, bounded by `max_decoded_bytes`.
    ///
    /// Incomplete bodies still return whatever prefix is available together
    /// with a [`ViewCoverage`] explaining why the bytes are partial.
    ///
    /// Call only from a background thread: when the in-memory preview is not
    /// complete, this waits for the store writer barrier and reads from disk.
    #[must_use]
    pub fn read_for_view(
        &self,
        record: &Exchange,
        side: BodySide,
        max_decoded_bytes: usize,
    ) -> ViewRead {
        self.read_view_format(record, side, SaveFormat::Decoded, max_decoded_bytes)
    }

    /// Reads one body for display exactly as received (without removing
    /// `Content-Encoding` layers), bounded by `max_bytes`.
    ///
    /// Call only from a background thread: when the in-memory preview is not
    /// complete, this waits for the store writer barrier and reads from disk.
    #[must_use]
    pub fn read_for_view_as_received(
        &self,
        record: &Exchange,
        side: BodySide,
        max_bytes: usize,
    ) -> ViewRead {
        self.read_view_format(record, side, SaveFormat::AsReceived, max_bytes)
    }

    fn read_view_format(
        &self,
        record: &Exchange,
        side: BodySide,
        format: SaveFormat,
        max_bytes: usize,
    ) -> ViewRead {
        self.store.as_ref().map_or_else(
            || PreviewBodies.read_for_view(record, side, format, max_bytes),
            |store| store.read_exchange_for_view(record, side, format, max_bytes),
        )
    }

    pub fn save_body(&self, request: SaveBody) -> io::Result<Receiver<io::Result<SavedBody>>> {
        self.store
            .as_ref()
            .ok_or_else(|| io::Error::other("body store unavailable"))?
            .save(request)
    }

    #[must_use]
    pub fn response_range(record: &Exchange) -> Option<ContentRange> {
        response_range(record)
    }

    pub fn plan_ranges<'a>(
        &self,
        target: &Exchange,
        records: impl Iterator<Item = &'a Exchange>,
    ) -> io::Result<Option<Receiver<io::Result<Option<RangePlan>>>>> {
        let directory = PathBuf::new();
        let response = |exchange: &Exchange| {
            SaveBody::new(
                exchange,
                BodySide::Response,
                SaveFormat::AsReceived,
                directory.clone(),
            )
        };
        let Some(target) = response(target) else {
            return Ok(None);
        };
        let candidates = records.filter_map(response).collect();
        self.store
            .as_ref()
            .ok_or_else(|| io::Error::other("body store unavailable"))?
            .plan_ranges_in_background(target, candidates)
            .map(Some)
    }

    pub fn merge_ranges(
        &self,
        plan: RangePlan,
        directory: PathBuf,
    ) -> io::Result<Receiver<io::Result<SavedBody>>> {
        self.store
            .as_ref()
            .ok_or_else(|| io::Error::other("body store unavailable"))?
            .save_ranges(plan, directory)
    }

    pub fn save_all(
        &self,
        records: &[&Exchange],
        sides: BulkSides,
        format: BulkBodyFormat,
        layout: BulkLayout,
        folder: PathBuf,
    ) -> io::Result<BulkRun> {
        let bodies = bodies_to_save(records, sides, format, self, &folder);
        self.store
            .as_ref()
            .ok_or_else(|| io::Error::other("body store unavailable"))?
            .save_all(bodies, layout.into(), folder)
            .map(BulkRun::new)
    }
}

#[cfg(test)]
mod tests;
