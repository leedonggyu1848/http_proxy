//! The running proxy and exchange ingestion. Neither needs a display.

mod service;
pub use service::{CaptureService, CaptureStartError};

use std::io;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use crate::settings::{self, Settings};
use crate::storage::Storage;
use http_inspector_core::replay::{ReplayDraft, ReplayError, ReplayTask};
use http_inspector_exchange::Exchange;
use http_inspector_exchange::credentials::CredentialVault;

pub use http_inspector_core::interception::{StartError, StopError};
pub use http_inspector_settings::port::{PortError, PortOrigin, PortSaveError, ProxyPort};

/// Port typed in the toolbar and where its current value came from.
struct PortChoice {
    text: String,
    origin: PortOrigin,
    settings: Settings,
    launch_warning: Option<String>,
}

impl PortChoice {
    fn from_launch() -> Self {
        let settings = Settings::from_environment();
        let launch = settings.launch_port(std::env::args_os());
        Self {
            text: launch.port.to_string(),
            origin: launch.origin,
            settings,
            launch_warning: launch.warning,
        }
    }

    /// Remembers a port the user typed once the proxy started on it.
    fn remember(&self, port: ProxyPort) -> Result<(), PortSaveError> {
        if self.origin != PortOrigin::User {
            return Ok(());
        }
        self.settings.save_port(port)
    }
}

/// Why the last start, stop, or run of the proxy needs the user's attention.
pub enum CaptureNotice {
    InvalidPort(PortError),
    MissingCaDirectory,
    Start {
        port: ProxyPort,
        error: StartError,
    },
    RememberPort(PortSaveError),
    Stop(StopError),
    Failed {
        message: String,
        stop_error: Option<StopError>,
    },
}

/// The proxy lifecycle: its port, HTTPS choice, session log, and last notice.
pub struct Capture {
    service: CaptureService,
    https_inspection: bool,
    ca_directory: Option<PathBuf>,
    port: PortChoice,
    notice: Option<CaptureNotice>,
}

impl Capture {
    /// Reads the launch port, settings, and CA directory from the environment.
    #[must_use]
    pub fn from_environment() -> Self {
        Self {
            service: CaptureService::new(),
            https_inspection: false,
            ca_directory: settings::ca_directory(),
            port: PortChoice::from_launch(),
            notice: None,
        }
    }

    /// Starts the proxy on the typed port, replacing any earlier notice.
    pub(crate) fn start(&mut self, storage: &Storage, notify: impl Fn() + Send + Sync + 'static) {
        match self.start_handle(storage, notify) {
            Ok(port) => {
                self.notice = self
                    .port
                    .remember(port)
                    .err()
                    .map(CaptureNotice::RememberPort);
            }
            Err(error) => self.notice = Some(error),
        }
    }

    fn start_handle(
        &mut self,
        storage: &Storage,
        notify: impl Fn() + Send + Sync + 'static,
    ) -> Result<ProxyPort, CaptureNotice> {
        let port = ProxyPort::parse(&self.port.text).map_err(CaptureNotice::InvalidPort)?;
        self.service
            .start_with_notifier(
                port.value(),
                self.https_inspection,
                self.ca_directory.as_deref(),
                storage.store(),
                Some(notify),
            )
            .map_err(|error| match error {
                CaptureStartError::MissingCaDirectory => CaptureNotice::MissingCaDirectory,
                CaptureStartError::Engine(error) => CaptureNotice::Start { port, error },
            })?;
        Ok(port)
    }

    /// Stops the proxy. Returns how many records its engine dropped, if it
    /// was running.
    pub(crate) fn stop(&mut self) -> Option<u64> {
        let (dropped, result) = self.service.stop()?;
        if let Err(error) = result {
            self.notice = Some(CaptureNotice::Stop(error));
        }
        Some(dropped)
    }

    /// Why the running proxy's engine failed, if it did.
    pub(crate) fn failure(&self) -> Option<String> {
        self.service.failure()
    }

    /// Releases a proxy whose engine failed with `message`. Returns how many
    /// records its engine dropped, if it was running.
    pub(crate) fn release_failed(&mut self, message: String) -> Option<u64> {
        let (dropped, result) = self.service.stop()?;
        let stop_error = result.err();
        self.notice = Some(CaptureNotice::Failed {
            message,
            stop_error,
        });
        Some(dropped)
    }

    /// The next record the running proxy captured, if any is waiting.
    pub(crate) fn try_receive(&mut self) -> Option<Exchange> {
        self.service.try_receive()
    }

    pub fn set_port_text(&mut self, text: String) {
        self.port.text = text;
        self.port.origin = PortOrigin::User;
    }

    pub const fn set_https_inspection(&mut self, enabled: bool) {
        self.https_inspection = enabled;
    }

    #[must_use]
    pub const fn cache_disabled(&self) -> bool {
        self.service.cache_disabled
    }

    pub fn set_cache_disabled(&mut self, disabled: bool) {
        self.service.set_cache_disabled(disabled);
    }

    /// Whether original `Authorization` and cookie values are collected and shown.
    #[must_use]
    pub fn credentials_shown(&self) -> bool {
        self.service.credentials.is_enabled()
    }

    /// Starts or stops collecting original credential values. Stopping drops
    /// every value collected so far.
    pub fn set_credentials_shown(&mut self, shown: bool) {
        self.service.credentials.set_enabled(shown);
    }

    /// Original credential values collected while they are shown.
    #[must_use]
    pub const fn credentials(&self) -> &CredentialVault {
        &self.service.credentials
    }

    pub fn clear_notice(&mut self) {
        self.notice = None;
    }

    #[must_use]
    pub const fn is_running(&self) -> bool {
        self.service.is_running()
    }

    #[must_use]
    pub fn proxy_addr(&self) -> Option<SocketAddr> {
        self.service.proxy_addr()
    }

    #[must_use]
    pub fn engine_dropped(&self) -> u64 {
        self.service.engine_dropped()
    }

    #[must_use]
    pub fn port_text(&self) -> &str {
        &self.port.text
    }

    #[must_use]
    pub const fn port_origin(&self) -> PortOrigin {
        self.port.origin
    }

    #[must_use]
    pub fn launch_warning(&self) -> Option<&str> {
        self.port.launch_warning.as_deref()
    }

    #[must_use]
    pub const fn https_inspection(&self) -> bool {
        self.https_inspection
    }

    #[must_use]
    pub fn ca_directory(&self) -> Option<&Path> {
        self.ca_directory.as_deref()
    }

    #[must_use]
    pub const fn notice(&self) -> Option<&CaptureNotice> {
        self.notice.as_ref()
    }

    #[must_use]
    pub const fn has_session_log(&self) -> bool {
        self.service.has_session_log()
    }

    /// The session log's last write error, if any.
    #[must_use]
    pub fn session_log_error(&self) -> Option<String> {
        self.service.session_log_error()
    }

    /// The session log's per-body byte limit, once a body has hit it.
    #[must_use]
    pub fn log_body_limit_reached(&self) -> Option<u64> {
        self.service
            .log_body_limit()
            .filter(|_| self.service.log_body_limit_reached())
    }

    /// Exports the current session log without exposing its writer handle.
    pub fn export_session_log(
        &self,
        path: PathBuf,
    ) -> io::Result<Option<std::sync::mpsc::Receiver<io::Result<PathBuf>>>> {
        self.service.export_session_log(path)
    }

    #[must_use]
    pub const fn log_init_error(&self) -> Option<&io::Error> {
        self.service.log_init_error()
    }

    /// Sends a user-approved draft through the running proxy.
    ///
    /// Returns `None` when the proxy is not running, so nothing is sent.
    #[must_use]
    pub fn replay(&self, draft: &ReplayDraft) -> Option<Result<ReplayTask, ReplayError>> {
        self.service.replay(draft)
    }

    /// A capture with no log, CA directory, or settings, on port 0.
    #[must_use]
    pub fn detached() -> Self {
        Self {
            service: CaptureService::detached(),
            https_inspection: false,
            ca_directory: None,
            port: PortChoice {
                text: "0".to_owned(),
                origin: PortOrigin::Default,
                settings: Settings::unavailable(),
                launch_warning: None,
            },
            notice: None,
        }
    }
}

#[cfg(test)]
mod tests;
