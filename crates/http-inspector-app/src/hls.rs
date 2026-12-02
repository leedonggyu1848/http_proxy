//! HLS inspection and download operations backed by session storage.
//! Download worker handles remain inside the app crate.

use std::net::SocketAddr;
use std::path::PathBuf;

use http_inspector_exchange::Exchange;
use http_inspector_hls::{
    HlsDownloadConfig, HlsDownloadHandle, inspect_hls_session, start_hls_download,
};

use crate::Wake;
use crate::storage::Storage;
use crate::task::BackgroundTask;

pub use http_inspector_hls::{
    HlsBlockedReason, HlsDownloadError, HlsDownloadOutcome, HlsDownloadPhase, HlsDownloadProgress,
    HlsDownloadSummary, HlsInspectError, HlsSessionPlan, HlsVariantEntry, MediaDownloadPlan,
    SegmentPlan, SegmentStatus, UnsupportedHlsFeature, VariantMediaState, is_hls_playlist_record,
};

/// Inspects the captured playlist on a worker and wakes the caller when ready.
pub fn inspect(
    playlist: Exchange,
    records: Vec<Exchange>,
    storage: Storage,
    wake: &Wake,
) -> BackgroundTask<Result<HlsSessionPlan, HlsInspectError>> {
    BackgroundTask::start("hls-inspect", wake, move || {
        Ok(inspect_captured(&playlist, &records, &storage))
    })
}

/// Inspects an already captured playlist without starting a worker.
pub fn inspect_captured(
    playlist: &Exchange,
    records: &[Exchange],
    storage: &Storage,
) -> Result<HlsSessionPlan, HlsInspectError> {
    inspect_hls_session(playlist, records, storage.store())
}

/// Starts a download with the body store owned by `storage`.
pub fn start_download(
    media: MediaDownloadPlan,
    directory: PathBuf,
    proxy_addr: Option<SocketAddr>,
    storage: &Storage,
    wake: Wake,
) -> Result<HlsDownload, HlsDownloadError> {
    let config = HlsDownloadConfig::new(media, directory, storage.store().cloned())
        .with_proxy_addr(proxy_addr);
    start_hls_download(config, move || wake()).map(|handle| HlsDownload { handle })
}

/// A running HLS download whose core handle is private to this crate.
pub struct HlsDownload {
    handle: HlsDownloadHandle,
}

impl HlsDownload {
    #[must_use]
    pub fn progress(&self) -> HlsDownloadProgress {
        self.handle.progress()
    }

    pub fn cancel(&self) {
        self.handle.cancel();
    }

    /// Waits for the worker to finish and returns its final outcome.
    #[must_use]
    pub fn wait(self) -> HlsDownloadOutcome {
        self.handle.wait()
    }

    #[must_use]
    pub fn try_finish(&self) -> Option<HlsDownloadOutcome> {
        self.handle.try_finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use http::{Method, StatusCode};
    use http_inspector_exchange::{BodyLifecycle, ExchangeBuilder, ResponseFixture, SessionId};

    fn captured(
        session: SessionId,
        url: &str,
        body: &[u8],
    ) -> Result<Exchange, Box<dyn std::error::Error>> {
        Ok(ExchangeBuilder::http(Method::GET, url)?
            .session(session)
            .respond(
                ResponseFixture::new(StatusCode::OK).body(body.to_vec(), BodyLifecycle::Complete),
            )?)
    }

    #[test]
    fn inspection_counts_captured_segments_after_refresh() -> Result<(), Box<dyn std::error::Error>>
    {
        let session = SessionId::next();
        let playlist = captured(
            session,
            "http://cdn.test/live/index.m3u8",
            b"#EXTM3U\n#EXTINF:4.0,\nseg0.ts\n#EXTINF:4.0,\nseg1.ts\n#EXT-X-ENDLIST\n",
        )?;
        let seg0 = captured(session, "http://cdn.test/live/seg0.ts", &[0x47; 188])?;
        let seg1 = captured(session, "http://cdn.test/live/seg1.ts", &[0x47; 188])?;
        let plan = inspect_captured(
            &playlist,
            &[playlist.clone(), seg0, seg1],
            &Storage::unavailable(),
        )?;
        let media = plan
            .variants
            .get(plan.default_variant)
            .ok_or("missing default variant")?
            .media()
            .ok_or("missing refreshed media plan")?;
        assert_eq!(media.cached_count, 2);
        assert_eq!(media.missing_count, 0);
        Ok(())
    }
}
