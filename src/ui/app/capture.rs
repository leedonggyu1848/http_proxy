//! The running proxy and exchange ingestion. Neither needs a display.

use std::io;
use std::path::PathBuf;

use http_inspector_analysis::filter::RecordList;
use http_inspector_analysis::pipeline::AnalysisPipeline;
use http_inspector_core::https::HttpsInspection;
use http_inspector_core::interception::{
    EngineState, ProxyConfig, ProxyHandle, StartError, StopError,
};
use http_inspector_core::recording::{BodyStore, FullLog};
use http_inspector_core::settings::{
    self,
    port::{PortError, PortSaveError, ProxyPort},
};
use http_inspector_exchange::{Exchange, RecordId};

/// Port typed in the toolbar and where its current value came from.
pub(crate) struct PortChoice {
    pub(crate) text: String,
    pub(crate) origin: settings::port::PortOrigin,
    pub(crate) settings_directory: Option<PathBuf>,
    pub(crate) launch_warning: Option<String>,
}

impl PortChoice {
    pub(crate) fn from_launch() -> Self {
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
    pub(crate) fn remember(
        &self,
        port: settings::port::ProxyPort,
    ) -> Result<(), settings::port::PortSaveError> {
        if self.origin != settings::port::PortOrigin::User {
            return Ok(());
        }
        let Some(directory) = self.settings_directory.as_deref() else {
            return Err(settings::port::PortSaveError::SettingsDirectoryUnavailable);
        };
        settings::port::save_port(directory, port).map_err(settings::port::PortSaveError::Save)
    }
}

pub(crate) enum CaptureNotice {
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

pub(crate) struct CaptureSession {
    pub(crate) proxy: Option<ProxyHandle>,
    pub(crate) full_log: Option<FullLog>,
    pub(crate) log_init_error: Option<io::Error>,
    pub(crate) https_inspection: bool,
    pub(crate) ca_directory: Option<PathBuf>,
    pub(crate) port: PortChoice,
    pub(crate) error: Option<CaptureNotice>,
}

impl CaptureSession {
    pub(super) fn new() -> Self {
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
            error: None,
        }
    }

    pub(super) fn start(
        &mut self,
        store: Option<&BodyStore>,
        notify: impl Fn() + Send + Sync + 'static,
    ) {
        match self.start_handle(store, notify) {
            Ok(port) => {
                self.error = self
                    .port
                    .remember(port)
                    .err()
                    .map(CaptureNotice::RememberPort);
            }
            Err(error) => self.error = Some(error),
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

    pub(crate) fn engine_dropped(&self) -> u64 {
        self.proxy.as_ref().map_or(0, ProxyHandle::dropped_records)
    }

    pub(super) fn stop(&mut self, records: &mut RecordList<Exchange>) {
        if let Some(proxy) = self.take_proxy(records)
            && let Err(error) = proxy.stop()
        {
            self.error = Some(CaptureNotice::Stop(error));
        }
    }

    fn take_proxy(&mut self, records: &mut RecordList<Exchange>) -> Option<ProxyHandle> {
        let proxy = self.proxy.take()?;
        records.proxy_stopped(proxy.dropped_records());
        Some(proxy)
    }

    pub(super) fn release_failed(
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
        self.error = Some(CaptureNotice::Failed {
            message,
            stop_error,
        });
    }

    pub(super) fn receive(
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

    #[cfg(test)]
    pub(super) fn fixture() -> Self {
        Self {
            proxy: None,
            full_log: None,
            log_init_error: None,
            https_inspection: false,
            ca_directory: None,
            port: PortChoice {
                text: "0".to_owned(),
                origin: settings::port::PortOrigin::Default,
                settings_directory: None,
                launch_warning: None,
            },
            error: None,
        }
    }
}

pub(super) fn add_record(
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
