//! Static MPEG-DASH inspection and download operations backed by session
//! storage. Download worker handles remain inside the app crate.

use std::net::SocketAddr;
use std::path::PathBuf;

use http_inspector_dash::{
    DashDownloadConfig, DashDownloadHandle, build_download_plan, inspect_dash_session,
    start_dash_download, start_dash_download_with_manual,
};
use http_inspector_exchange::Exchange;
use http_inspector_hls::ManualCredentials;

use crate::Wake;
use crate::storage::Storage;

pub use crate::hls::{ManualAuth, ManualCredentialsError, SegmentStatus};
pub use http_inspector_dash::{
    DashContainer, DashDownloadError, DashDownloadOutcome, DashDownloadPhase, DashDownloadPlan,
    DashDownloadProgress, DashDownloadSummary, DashExcluded, DashInspectError, DashManifest,
    DashParseError, DashRepresentation, DashResource, DashSegmentRole, DashSelection,
    DashSelectionError, DashSessionPlan, DashStartError, DashTrackKind, DashTrackProgress,
    DashUnsupported, is_dash_manifest_record,
};

/// Parses an already captured manifest without network access.
///
/// Reads the body from storage; call it from a background thread.
pub fn inspect_captured(
    manifest: &Exchange,
    storage: &Storage,
) -> Result<DashSessionPlan, DashInspectError> {
    inspect_dash_session(manifest, storage.store())
}

/// Plans `selection`, reusing complete captured responses from the manifest's session.
pub fn build_plan(
    session: &DashSessionPlan,
    selection: DashSelection,
    records: &[Exchange],
    storage: &Storage,
) -> Result<DashDownloadPlan, DashSelectionError> {
    build_download_plan(session, selection, records, storage.store())
}

/// Returns the `https://authority` of the selected manifest when the plan can
/// accept manual credentials, or `None` (hide the inputs).
#[must_use]
pub fn manual_origin(plan: &DashDownloadPlan) -> Option<String> {
    plan.manual_credentials_origin()
}

fn download_config(
    plan: DashDownloadPlan,
    directory: PathBuf,
    proxy_addr: Option<SocketAddr>,
    storage: &Storage,
) -> DashDownloadConfig {
    DashDownloadConfig::new(plan, directory, storage.store().cloned()).with_proxy_addr(proxy_addr)
}

/// Starts a download that sends no credentials.
pub fn start_download(
    plan: DashDownloadPlan,
    directory: PathBuf,
    proxy_addr: Option<SocketAddr>,
    storage: &Storage,
    wake: Wake,
) -> Result<DashDownload, DashDownloadError> {
    let config = download_config(plan, directory, proxy_addr, storage);
    start_dash_download(config, move || wake()).map(|handle| DashDownload { handle })
}

/// Starts a download that may send `auth` to the manifest's HTTPS origin only.
///
/// `auth.displayed_origin` is checked again against `plan` here. Blank values
/// behave like [`start_download`]. The strings are dropped when this returns;
/// the worker keeps only validated header values until it ends.
pub fn start_download_with_manual(
    plan: DashDownloadPlan,
    directory: PathBuf,
    proxy_addr: Option<SocketAddr>,
    storage: &Storage,
    wake: Wake,
    auth: ManualAuth,
) -> Result<DashDownload, DashStartError> {
    let eligible = plan.manual_credentials_origin().map(|_| &plan.manifest_url);
    let credentials = ManualCredentials::for_url_origin(
        eligible,
        &auth.displayed_origin,
        &auth.cookie,
        &auth.authorization,
    )
    .map_err(DashStartError::Credentials)?;
    drop(auth);
    let config = download_config(plan, directory, proxy_addr, storage);
    start_dash_download_with_manual(config, credentials, move || wake())
        .map(|handle| DashDownload { handle })
}

/// A running DASH download whose core handle is private to this crate.
/// Dropping it cancels the job.
pub struct DashDownload {
    handle: DashDownloadHandle,
}

impl DashDownload {
    #[must_use]
    pub fn progress(&self) -> DashDownloadProgress {
        self.handle.progress()
    }

    pub fn cancel(&self) {
        self.handle.cancel();
    }

    /// Waits for the worker to finish and returns its final outcome.
    #[must_use]
    pub fn wait(self) -> DashDownloadOutcome {
        self.handle.wait()
    }

    #[must_use]
    pub fn try_finish(&self) -> Option<DashDownloadOutcome> {
        self.handle.try_finish()
    }
}

#[cfg(test)]
mod tests;
