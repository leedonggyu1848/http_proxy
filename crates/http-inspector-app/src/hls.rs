//! HLS inspection and download operations backed by session storage.
//! Download worker handles remain inside the app crate.

use std::net::SocketAddr;
use std::path::PathBuf;

use http_inspector_exchange::Exchange;
use http_inspector_hls::{
    HlsDownloadConfig, HlsDownloadHandle, ManualCredentials, inspect_hls_session,
    start_hls_download, start_hls_download_with_manual,
};

use crate::Wake;
use crate::storage::Storage;

pub use http_inspector_hls::{
    HlsBlockedReason, HlsDownloadError, HlsDownloadOutcome, HlsDownloadPhase, HlsDownloadProgress,
    HlsDownloadSummary, HlsInspectError, HlsSessionPlan, HlsVariantEntry, ManualCredentialsError,
    ManualStartError, MediaDownloadPlan, SegmentPlan, SegmentStatus, UnsupportedHlsFeature,
    VariantMediaState, is_hls_playlist_record,
};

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
    let config = download_config(media, directory, proxy_addr, storage);
    start_hls_download(config, move || wake()).map(|handle| HlsDownload { handle })
}

fn download_config(
    media: MediaDownloadPlan,
    directory: PathBuf,
    proxy_addr: Option<SocketAddr>,
    storage: &Storage,
) -> HlsDownloadConfig {
    HlsDownloadConfig::new(media, directory, storage.store().cloned()).with_proxy_addr(proxy_addr)
}

/// Manually entered `Cookie` and `Authorization` for one download attempt.
///
/// Consumed by [`start_download_with_manual`]; `Debug` shows only the origin.
pub struct ManualAuth {
    /// Label from [`manual_origin`] that was displayed next to the inputs.
    pub displayed_origin: String,
    pub cookie: String,
    pub authorization: String,
}

impl ManualAuth {
    /// Consume the raw inputs before scheduling or retrying a job.
    pub(crate) fn into_credentials(
        self,
        eligible: Option<&http_inspector_hls::HlsUrl>,
    ) -> Result<Option<ManualCredentials>, ManualCredentialsError> {
        ManualCredentials::for_url_origin(
            eligible,
            &self.displayed_origin,
            &self.cookie,
            &self.authorization,
        )
    }
}

impl std::fmt::Debug for ManualAuth {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ManualAuth")
            .field("displayed_origin", &self.displayed_origin)
            .finish_non_exhaustive()
    }
}

/// Returns the `https://authority` the selected media playlist accepts manual
/// credentials for, or `None` for HTTP, blocked, or cache-only plans.
#[must_use]
pub fn manual_origin(media: &MediaDownloadPlan) -> Option<String> {
    media.manual_credentials_origin()
}

/// Starts a download that may send `auth` to the selected playlist's HTTPS origin only.
///
/// Blank values behave exactly like [`start_download`]. The strings are dropped
/// when this call returns; the worker keeps only validated header values until
/// it finishes or is cancelled.
pub fn start_download_with_manual(
    media: MediaDownloadPlan,
    directory: PathBuf,
    proxy_addr: Option<SocketAddr>,
    storage: &Storage,
    wake: Wake,
    auth: ManualAuth,
) -> Result<HlsDownload, ManualStartError> {
    let credentials = ManualCredentials::for_plan(
        &media,
        &auth.displayed_origin,
        &auth.cookie,
        &auth.authorization,
    )
    .map_err(ManualStartError::Credentials)?;
    drop(auth);
    let config = download_config(media, directory, proxy_addr, storage);
    start_hls_download_with_manual(config, credentials, move || wake())
        .map(|handle| HlsDownload { handle })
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

    #[test]
    fn manual_start_validates_before_spawning_and_masks_debug()
    -> Result<(), Box<dyn std::error::Error>> {
        let session = SessionId::next();
        let playlist = captured(
            session,
            "http://cdn.test/live/index.m3u8",
            b"#EXTM3U\n#EXTINF:4.0,\nseg0.ts\n#EXT-X-ENDLIST\n",
        )?;
        let seg0 = captured(session, "http://cdn.test/live/seg0.ts", &[0x47; 188])?;
        let records = [playlist.clone(), seg0];
        let plan = inspect_captured(&playlist, &records, &Storage::unavailable())?;
        let media = plan
            .variants
            .get(plan.default_variant)
            .and_then(HlsVariantEntry::media)
            .ok_or("missing media plan")?
            .clone();
        assert_eq!(manual_origin(&media), None);
        let attempt = |cookie: &str| {
            let auth = ManualAuth {
                displayed_origin: "https://cdn.test".to_owned(),
                cookie: cookie.to_owned(),
                authorization: "synthetic-secret".to_owned(),
            };
            assert!(!format!("{auth:?}").contains("synthetic-secret"));
            start_download_with_manual(
                media.clone(),
                PathBuf::new(),
                None,
                &Storage::unavailable(),
                std::sync::Arc::new(|| {}),
                auth,
            )
        };
        assert!(matches!(
            attempt("a=1\r\nX: y"),
            Err(ManualStartError::Credentials(
                ManualCredentialsError::InvalidCookie
            ))
        ));
        assert!(matches!(
            attempt("a=1"),
            Err(ManualStartError::Credentials(
                ManualCredentialsError::NotEligible
            ))
        ));
        Ok(())
    }
}
