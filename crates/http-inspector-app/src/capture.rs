//! The running proxy and exchange ingestion. Neither needs a display.

use std::io;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use http_inspector_analysis::filter::RecordList;
use http_inspector_analysis::pipeline::AnalysisPipeline;
use http_inspector_core::https::HttpsInspection;
use http_inspector_core::interception::{EngineState, ProxyConfig, ProxyHandle};
use http_inspector_core::recording::{BodyStore, FullLog};
use http_inspector_core::settings;
use http_inspector_exchange::{Exchange, RecordId};

pub use http_inspector_core::interception::{StartError, StopError};
pub use http_inspector_core::settings::port::{PortError, PortOrigin, PortSaveError, ProxyPort};

/// Port typed in the toolbar and where its current value came from.
struct PortChoice {
    text: String,
    origin: PortOrigin,
    settings_directory: Option<PathBuf>,
    launch_warning: Option<String>,
}

impl PortChoice {
    fn from_launch() -> Self {
        let settings_directory = settings::paths::settings_directory(|name| std::env::var_os(name));
        let saved = settings_directory
            .as_deref()
            .and_then(settings::port::load_port);
        let launch = settings::port::launch_port(
            std::env::args_os(),
            std::env::var_os(settings::port::PORT_ENV),
            saved,
        );
        Self {
            text: launch.port.to_string(),
            origin: launch.origin,
            settings_directory,
            launch_warning: launch.warning,
        }
    }

    /// Remembers a port the user typed once the proxy started on it.
    fn remember(&self, port: ProxyPort) -> Result<(), PortSaveError> {
        if self.origin != PortOrigin::User {
            return Ok(());
        }
        let Some(directory) = self.settings_directory.as_deref() else {
            return Err(PortSaveError::SettingsDirectoryUnavailable);
        };
        settings::port::save_port(directory, port).map_err(PortSaveError::Save)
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
    proxy: Option<ProxyHandle>,
    full_log: Option<FullLog>,
    log_init_error: Option<io::Error>,
    https_inspection: bool,
    ca_directory: Option<PathBuf>,
    port: PortChoice,
    notice: Option<CaptureNotice>,
}

impl Capture {
    /// Reads the launch port, settings, and CA directory from the environment.
    #[must_use]
    pub fn from_environment() -> Self {
        let (full_log, log_init_error) = match FullLog::new() {
            Ok(log) => (Some(log), None),
            Err(error) => (None, Some(error)),
        };
        Self {
            proxy: None,
            full_log,
            log_init_error,
            https_inspection: false,
            ca_directory: settings::paths::ca_directory(|name| std::env::var_os(name)),
            port: PortChoice::from_launch(),
            notice: None,
        }
    }

    /// Starts the proxy on the typed port, replacing any earlier notice.
    pub fn start(&mut self, store: Option<&BodyStore>, notify: impl Fn() + Send + Sync + 'static) {
        match self.start_handle(store, notify) {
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
        store: Option<&BodyStore>,
        notify: impl Fn() + Send + Sync + 'static,
    ) -> Result<ProxyPort, CaptureNotice> {
        let port = ProxyPort::parse(&self.port.text).map_err(CaptureNotice::InvalidPort)?;
        let mut config = ProxyConfig::loopback(port.value());
        if self.https_inspection {
            let directory = self
                .ca_directory
                .clone()
                .ok_or(CaptureNotice::MissingCaDirectory)?;
            config = config.with_https_inspection(HttpsInspection::new(directory));
        }
        if let Some(store) = store {
            config = config.with_body_store(store.clone());
        }
        let proxy = match &self.full_log {
            Some(log) => ProxyHandle::start_recording(config, log.clone()),
            None => ProxyHandle::start(config),
        }
        .map_err(|error| CaptureNotice::Start { port, error })?;
        let _first_notifier = proxy.notify_on_event(notify);
        self.proxy = Some(proxy);
        Ok(port)
    }

    pub fn stop(&mut self, records: &mut RecordList<Exchange>) {
        if let Some(proxy) = self.take_proxy(records)
            && let Err(error) = proxy.stop()
        {
            self.notice = Some(CaptureNotice::Stop(error));
        }
    }

    fn take_proxy(&mut self, records: &mut RecordList<Exchange>) -> Option<ProxyHandle> {
        let proxy = self.proxy.take()?;
        records.proxy_stopped(proxy.dropped_records());
        Some(proxy)
    }

    pub fn release_failed(
        &mut self,
        records: &mut RecordList<Exchange>,
        selected: &mut Option<RecordId>,
        analysis: &mut AnalysisPipeline,
    ) {
        if let Some(EngineState::Failed { message }) = self.proxy.as_ref().map(ProxyHandle::state) {
            self.release_after_failure(message, records, selected, analysis);
        }
    }

    fn release_after_failure(
        &mut self,
        message: String,
        records: &mut RecordList<Exchange>,
        selected: &mut Option<RecordId>,
        analysis: &mut AnalysisPipeline,
    ) {
        self.receive(records, selected, analysis);
        let stop_error = self
            .take_proxy(records)
            .and_then(|proxy| proxy.stop().err());
        self.notice = Some(CaptureNotice::Failed {
            message,
            stop_error,
        });
    }

    pub fn receive(
        &mut self,
        records: &mut RecordList<Exchange>,
        selected: &mut Option<RecordId>,
        analysis: &mut AnalysisPipeline,
    ) {
        let Some(proxy) = self.proxy.as_mut() else {
            return;
        };
        while let Some(record) = proxy.try_receive() {
            analysis.record_added(&record);
            if let Some(evicted) = add_record(records, selected, record) {
                analysis.record_evicted(&evicted);
            }
        }
    }

    pub fn set_port_text(&mut self, text: String) {
        self.port.text = text;
        self.port.origin = PortOrigin::User;
    }

    pub const fn set_https_inspection(&mut self, enabled: bool) {
        self.https_inspection = enabled;
    }

    pub fn clear_notice(&mut self) {
        self.notice = None;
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
        self.full_log.is_some()
    }

    /// The session log's last write error, if any.
    #[must_use]
    pub fn session_log_error(&self) -> Option<String> {
        self.full_log.as_ref().and_then(FullLog::error)
    }

    /// The session log's per-body byte limit, once a body has hit it.
    #[must_use]
    pub fn log_body_limit_reached(&self) -> Option<u64> {
        self.full_log
            .as_ref()
            .filter(|log| log.body_limit_reached())
            .map(FullLog::body_limit)
    }

    /// The session log handle for saving it; removed when session log export
    /// moves into this crate (P7).
    #[doc(hidden)]
    #[must_use]
    pub const fn session_log(&self) -> Option<&FullLog> {
        self.full_log.as_ref()
    }

    #[must_use]
    pub const fn log_init_error(&self) -> Option<&io::Error> {
        self.log_init_error.as_ref()
    }

    /// Replay still needs the running proxy; removed once replay moves here.
    #[doc(hidden)]
    #[must_use]
    pub const fn proxy_handle(&self) -> Option<&ProxyHandle> {
        self.proxy.as_ref()
    }

    /// A capture with no log, CA directory, or settings, on port 0.
    #[must_use]
    pub fn detached() -> Self {
        Self {
            proxy: None,
            full_log: None,
            log_init_error: None,
            https_inspection: false,
            ca_directory: None,
            port: PortChoice {
                text: "0".to_owned(),
                origin: PortOrigin::Default,
                settings_directory: None,
                launch_warning: None,
            },
            notice: None,
        }
    }
}

/// Adds a record, clearing the selection when the record it displaced was selected.
pub fn add_record(
    records: &mut RecordList<Exchange>,
    selected: &mut Option<RecordId>,
    record: Exchange,
) -> Option<Exchange> {
    let evicted = records.push(record);
    if evicted
        .as_ref()
        .is_some_and(|record| *selected == Some(record.id()))
    {
        *selected = None;
    }
    evicted
}

#[cfg(test)]
mod tests;
