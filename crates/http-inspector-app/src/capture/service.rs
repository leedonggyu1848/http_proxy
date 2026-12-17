//! Proxy and session log shared by desktop and daemon sessions.
use super::{StartError, StopError};
use http_inspector_core::interception::{EngineState, ProxyConfig, ProxyHandle};
use http_inspector_core::replay::{ReplayDraft, ReplayError, ReplayTask};
use http_inspector_exchange::Exchange;
use http_inspector_exchange::credentials::CredentialVault;
use http_inspector_store::{BodyStore, FullLog};
use http_inspector_trust::HttpsInspection;
use std::io;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

#[derive(Debug)]
pub enum CaptureStartError {
    MissingCaDirectory,
    Engine(StartError),
}

/// Owns the current engine and the log shared across engine restarts.
pub struct CaptureService {
    proxy: Option<ProxyHandle>,
    pub(super) cache_disabled: bool,
    /// Shared with every engine this service starts, so restarts keep it.
    pub(super) credentials: CredentialVault,
    full_log: Option<FullLog>,
    log_init_error: Option<io::Error>,
}

impl Default for CaptureService {
    fn default() -> Self {
        Self::new()
    }
}

impl CaptureService {
    #[must_use]
    pub fn new() -> Self {
        let (full_log, log_init_error) = match FullLog::new() {
            Ok(log) => (Some(log), None),
            Err(error) => (None, Some(error)),
        };
        Self {
            proxy: None,
            cache_disabled: false,
            credentials: CredentialVault::new(),
            full_log,
            log_init_error,
        }
    }

    pub(super) fn detached() -> Self {
        Self {
            proxy: None,
            cache_disabled: false,
            credentials: CredentialVault::new(),
            full_log: None,
            log_init_error: None,
        }
    }

    pub(super) fn set_cache_disabled(&mut self, disabled: bool) {
        self.cache_disabled = disabled;
        if let Some(proxy) = &self.proxy {
            proxy.set_cache_disabled(disabled);
        }
    }

    pub fn start(
        &mut self,
        port: u16,
        https_inspection: bool,
        ca_directory: Option<&Path>,
        body_store: Option<&BodyStore>,
    ) -> Result<SocketAddr, CaptureStartError> {
        self.start_with_notifier(
            port,
            https_inspection,
            ca_directory,
            body_store,
            None::<fn()>,
        )
    }

    pub(super) fn start_with_notifier(
        &mut self,
        port: u16,
        https_inspection: bool,
        ca_directory: Option<&Path>,
        body_store: Option<&BodyStore>,
        notify: Option<impl Fn() + Send + Sync + 'static>,
    ) -> Result<SocketAddr, CaptureStartError> {
        let mut config = ProxyConfig::loopback(port)
            .with_cache_disabled(self.cache_disabled)
            .with_credential_vault(self.credentials.clone());
        if https_inspection {
            let directory = ca_directory.ok_or(CaptureStartError::MissingCaDirectory)?;
            config = config
                .with_https_inspection(HttpsInspection::new(directory.to_owned()).with_http2(true));
        }
        if let Some(store) = body_store {
            config = config.with_body_store(store.clone());
        }
        let proxy = match &self.full_log {
            Some(log) => ProxyHandle::start_recording(config, log.clone()),
            None => ProxyHandle::start(config),
        }
        .map_err(CaptureStartError::Engine)?;
        if let Some(notify) = notify {
            let _first = proxy.notify_on_event(notify);
        }
        let address = proxy.local_addr();
        self.proxy = Some(proxy);
        Ok(address)
    }

    pub fn stop(&mut self) -> Option<(u64, Result<(), StopError>)> {
        let proxy = self.proxy.take()?;
        Some((proxy.dropped_records(), proxy.stop()))
    }

    #[must_use]
    pub fn log_body_limit(&self) -> Option<u64> {
        self.full_log.as_ref().map(FullLog::body_limit)
    }

    #[must_use]
    pub fn log_body_limit_reached(&self) -> bool {
        self.full_log
            .as_ref()
            .is_some_and(FullLog::body_limit_reached)
    }

    #[must_use]
    pub fn failure(&self) -> Option<String> {
        match self.proxy.as_ref().map(ProxyHandle::state) {
            Some(EngineState::Failed { message }) => Some(message),
            _ => None,
        }
    }

    pub fn try_receive(&mut self) -> Option<Exchange> {
        self.proxy.as_mut()?.try_receive()
    }

    #[must_use]
    pub const fn is_running(&self) -> bool {
        self.proxy.is_some()
    }

    #[must_use]
    pub fn proxy_addr(&self) -> Option<SocketAddr> {
        self.proxy.as_ref().map(ProxyHandle::local_addr)
    }

    #[must_use]
    pub fn engine_dropped(&self) -> u64 {
        self.proxy.as_ref().map_or(0, ProxyHandle::dropped_records)
    }

    #[must_use]
    pub const fn has_session_log(&self) -> bool {
        self.full_log.is_some()
    }

    #[must_use]
    pub fn session_log_error(&self) -> Option<String> {
        self.full_log.as_ref().and_then(FullLog::error)
    }

    pub fn export_session_log(
        &self,
        path: PathBuf,
    ) -> io::Result<Option<std::sync::mpsc::Receiver<io::Result<PathBuf>>>> {
        self.full_log
            .as_ref()
            .map(|log| log.export(path))
            .transpose()
    }

    #[must_use]
    pub const fn log_init_error(&self) -> Option<&io::Error> {
        self.log_init_error.as_ref()
    }

    #[must_use]
    pub fn replay(&self, draft: &ReplayDraft) -> Option<Result<ReplayTask, ReplayError>> {
        self.proxy.as_ref().map(|proxy| proxy.replay(draft))
    }
}
