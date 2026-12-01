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

use http_inspector_core::hls::{
    HlsDownloadConfig, HlsDownloadError, HlsDownloadHandle, HlsInspectError, HlsSessionPlan,
    inspect_hls_session, start_hls_download,
};
use http_inspector_core::recording::body_store::response_range;
use http_inspector_core::recording::{
    BODY_STORE_LIMIT_BYTES, BODY_STORE_MIN_FREE_BYTES, BodyStore, PreviewBodies,
};
use http_inspector_exchange::{BodySide, BodySource, Exchange, ReadBodyOutcome, RecordId};

use crate::settings;

pub use http_inspector_core::recording::{
    ContentRange, RangePlan, SaveBody, SaveFormat, SavedBody, StoredBody,
};

const MIB: u64 = 1024 * 1024;
pub const DEFAULT_LIMIT_MIB: u64 = BODY_STORE_LIMIT_BYTES / MIB;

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

    pub fn inspect_hls(
        &self,
        playlist: &Exchange,
        records: &[Exchange],
    ) -> Result<HlsSessionPlan, HlsInspectError> {
        inspect_hls_session(playlist, records, self.store.as_ref())
    }

    pub fn start_hls_download(
        &self,
        media: http_inspector_core::hls::MediaDownloadPlan,
        directory: PathBuf,
        proxy_addr: Option<std::net::SocketAddr>,
        notify: impl Fn() + Send + Sync + 'static,
    ) -> Result<HlsDownloadHandle, HlsDownloadError> {
        let config = HlsDownloadConfig::new(media, directory, self.store.clone())
            .with_proxy_addr(proxy_addr);
        start_hls_download(config, notify)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use http::StatusCode;
    use http_inspector_exchange::{BodyLifecycle, ExchangeBuilder, ResponseFixture};

    fn response() -> Result<Exchange, Box<dyn std::error::Error>> {
        Ok(
            ExchangeBuilder::http(http::Method::GET, "http://fixture.test/body")?.respond(
                ResponseFixture::new(StatusCode::OK).body("complete", BodyLifecycle::Complete),
            )?,
        )
    }

    #[test]
    fn unavailable_storage_reads_complete_preview() -> Result<(), Box<dyn std::error::Error>> {
        let record = response()?;
        assert_eq!(
            Storage::unavailable().read(&record, BodySide::Response, 128),
            ReadBodyOutcome::Complete(b"complete".to_vec()),
        );
        Ok(())
    }

    #[test]
    fn limits_and_store_status_follow_the_session() -> Result<(), Box<dyn std::error::Error>> {
        let root = tempfile::tempdir()?;
        let storage = Storage::at(root.path(), 1, 0);
        assert!(storage.is_available());
        assert_eq!(storage.status().map(|status| status.limit_bytes), Some(MIB));
        storage.set_limit_mib(2);
        assert_eq!(
            storage.status().map(|status| status.limit_bytes),
            Some(2 * MIB)
        );
        assert_eq!(storage.body(RecordId::new(999), BodySide::Response), None);
        Ok(())
    }

    #[test]
    fn unavailable_storage_rejects_save_and_merge() -> Result<(), Box<dyn std::error::Error>> {
        let record = response()?;
        let request = SaveBody::new(
            &record,
            BodySide::Response,
            SaveFormat::Decoded,
            PathBuf::new(),
        )
        .ok_or("response has no body")?;
        assert!(Storage::unavailable().save_body(request).is_err());
        assert!(
            Storage::unavailable()
                .plan_ranges(&record, std::iter::once(&record))
                .is_err()
        );
        Ok(())
    }

    #[test]
    fn bulk_run_reports_completion_without_exposing_the_worker()
    -> Result<(), Box<dyn std::error::Error>> {
        let root = tempfile::tempdir()?;
        let storage = Storage::at(root.path(), 1, 0);
        let folder = root.path().join("bulk");
        let run = storage.save_all(
            &[],
            BulkSides::Responses,
            BulkBodyFormat::Decoded,
            BulkLayout::Flat,
            folder.clone(),
        )?;
        assert_eq!(run.progress().total, 0);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let summary = loop {
            if let Some(result) = run.try_finish() {
                break result?;
            }
            if std::time::Instant::now() >= deadline {
                return Err("bulk save did not finish".into());
            }
            std::thread::yield_now();
        };
        assert_eq!(summary.directory(), folder);
        assert_eq!(summary.saved(), 0);
        assert!(folder.join("manifest.json").is_file());
        Ok(())
    }
}
