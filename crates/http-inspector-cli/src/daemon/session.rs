//! The daemon's capture session: the proxy, the retained records, and the
//! full-session log, managed like the desktop app's capture session.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

use http_inspector_analysis::filter::RecordList;
use http_inspector_app::capture::{CaptureService, CaptureStartError, StartError};
pub(crate) use http_inspector_app::session::MAX_RECORDS;
use http_inspector_core::replay::{ReplayDraft, ReplayError, ReplayTask};
use http_inspector_exchange::Exchange;
use http_inspector_settings::{paths, port};
use serde_json::{Value, json};

use crate::error::{CliError, ErrorCode};
use crate::protocol::{RecordRef, StartOptions};

/// Longest wait for the session log to finish an export.
const EXPORT_TIMEOUT: Duration = Duration::from_secs(120);

pub(crate) struct Session {
    capture: CaptureService,
    https_inspection: bool,
    /// The port the last proxy listened on, reused when it restarts.
    last_port: Option<u16>,
    proxy_error: Option<String>,
    records: RecordList<Exchange>,
    /// Incremented by `records clear`.
    generation: u64,
}

impl Session {
    pub(crate) fn new() -> Self {
        Self {
            capture: CaptureService::new(),
            https_inspection: false,
            last_port: None,
            proxy_error: None,
            records: RecordList::new(MAX_RECORDS),
            generation: 0,
        }
    }

    /// Starts the proxy unless it already runs. Returns `true` when it was
    /// already running.
    pub(crate) fn start(&mut self, options: StartOptions) -> Result<bool, CliError> {
        if let Some(address) = self.capture.proxy_addr() {
            self.check_running_matches(address.port(), options)?;
            return Ok(true);
        }
        let port = options.port.unwrap_or_else(|| {
            let saved = paths::settings_directory(|name| std::env::var_os(name))
                .as_deref()
                .and_then(port::load_port);
            port::launch_port(std::iter::empty(), std::env::var_os(port::PORT_ENV), saved)
                .port
                .value()
        });
        self.launch(port, options.https_inspection)?;
        Ok(false)
    }

    /// A running proxy satisfies `proxy start` only with the same settings.
    /// A missing port or port 0 accepts any port; HTTPS inspection must
    /// match, because a script that asked for it must not proceed without it.
    fn check_running_matches(&self, port: u16, options: StartOptions) -> Result<(), CliError> {
        let port_differs = options
            .port
            .is_some_and(|wanted| wanted != 0 && wanted != port);
        let https_differs = options.https_inspection != self.https_inspection;
        if !port_differs && !https_differs {
            return Ok(());
        }
        let https = if self.https_inspection { "on" } else { "off" };
        let hint = if port_differs {
            "run `http-proxy proxy stop` first to use another port".to_owned()
        } else {
            format!(
                "run `http-proxy proxy set --https-inspection {}`",
                if options.https_inspection {
                    "on"
                } else {
                    "off"
                }
            )
        };
        Err(CliError::new(
            ErrorCode::ProxyConflict,
            format!("The running proxy listens on 127.0.0.1:{port} with HTTPS inspection {https}"),
        )
        .with_hint(hint))
    }

    fn launch(&mut self, port: u16, https_inspection: bool) -> Result<(), CliError> {
        let ca_directory = https_inspection
            .then(|| paths::ca_directory(|name| std::env::var_os(name)))
            .flatten();
        let address = self
            .capture
            .start(port, https_inspection, ca_directory.as_deref(), None)
            .map_err(|error| capture_start_error(port, &error))?;
        self.last_port = Some(address.port());
        self.https_inspection = https_inspection;
        self.proxy_error = None;
        Ok(())
    }

    /// Restarts the proxy on the same port with HTTPS inspection changed.
    pub(crate) fn set_https_inspection(&mut self, enabled: bool) -> Result<(), CliError> {
        if !self.capture.is_running() {
            return Err(
                CliError::new(ErrorCode::ProxyNotRunning, "The proxy is not running")
                    .with_hint("run `http-proxy proxy start`"),
            );
        }
        if enabled == self.https_inspection {
            return Ok(());
        }
        let port = self.last_port.unwrap_or_default();
        self.stop_proxy()?;
        self.launch(port, enabled)
    }

    /// Stops the proxy after taking the records it already queued.
    pub(crate) fn stop_proxy(&mut self) -> Result<(), CliError> {
        self.drain();
        let Some((dropped, result)) = self.capture.stop() else {
            return Ok(());
        };
        self.records.proxy_stopped(dropped);
        result.map_err(|error| CliError::new(ErrorCode::Io, error.to_string()))
    }

    /// Moves queued exchanges into the record list. Returns whether any
    /// arrived. A proxy whose engine failed is released with its error.
    pub(crate) fn drain(&mut self) -> bool {
        if !self.capture.is_running() {
            return false;
        }
        let mut arrived = false;
        while let Some(record) = self.capture.try_receive() {
            let _evicted = self.records.push(record);
            arrived = true;
        }
        if let Some(message) = self.capture.failure() {
            if let Some((dropped, result)) = self.capture.stop() {
                self.records.proxy_stopped(dropped);
                let _stop_failed = result.is_err();
            }
            self.proxy_error = Some(message);
            arrived = true;
        }
        arrived
    }

    /// The listening proxy address, or the last one while it is stopped.
    pub(crate) fn proxy_address(&self) -> SocketAddr {
        self.capture.proxy_addr().unwrap_or_else(|| {
            SocketAddr::from(([127, 0, 0, 1], self.last_port.unwrap_or_default()))
        })
    }

    /// The listening proxy address, if the proxy runs.
    pub(crate) fn running_address(&self) -> Option<SocketAddr> {
        self.capture.proxy_addr()
    }

    /// Sends a replay through the running proxy.
    pub(crate) fn replay(&self, draft: &ReplayDraft) -> Result<ReplayTask, ReplayError> {
        self.capture
            .replay(draft)
            .unwrap_or(Err(ReplayError::ProxyNotRunning))
    }

    /// ID of the newest retained record, or 0.
    pub(crate) fn newest_id(&self) -> u64 {
        self.records
            .iter()
            .next_back()
            .map_or(0, |record| record.id().value())
    }

    pub(crate) const fn records(&self) -> &RecordList<Exchange> {
        &self.records
    }

    pub(crate) const fn generation(&self) -> u64 {
        self.generation
    }

    pub(crate) fn find(&self, id: RecordRef) -> Result<&Exchange, CliError> {
        self.records
            .iter()
            .find(|record| id.names(record.id()))
            .ok_or_else(|| {
                CliError::new(
                    ErrorCode::RecordNotFound,
                    format!("No retained record has ID {}", id.value()),
                )
                .with_hint("list record IDs with `http-proxy records list`")
            })
    }

    /// Removes every record, as **Clear** does. Returns how many were removed.
    pub(crate) fn clear(&mut self) -> usize {
        self.drain();
        let removed = self.records.len();
        self.records.clear(self.capture.engine_dropped());
        self.generation = self.generation.wrapping_add(1);
        removed
    }

    /// Hands the session log export to its writer thread. The caller waits
    /// for the result without holding the session lock.
    pub(crate) fn export_log(
        &self,
        path: PathBuf,
    ) -> Result<std::sync::mpsc::Receiver<std::io::Result<PathBuf>>, CliError> {
        if !self.capture.has_session_log() {
            let error = self
                .capture
                .log_init_error()
                .map_or_else(|| "session log unavailable".to_owned(), ToString::to_string);
            return Err(CliError::new(
                ErrorCode::Io,
                format!("The session log is unavailable: {error}"),
            ));
        }
        if std::fs::symlink_metadata(&path).is_ok() {
            return Err(file_exists(&path));
        }
        self.capture
            .export_session_log(path)
            .map_err(|error| export_error(&error))?
            .ok_or_else(|| {
                CliError::new(ErrorCode::Io, "The session log is unavailable".to_owned())
            })
    }

    pub(crate) fn status(&self) -> Value {
        let address = self.capture.proxy_addr();
        let engine_dropped = self.capture.engine_dropped();
        let log = if self.capture.has_session_log() {
            json!({
                "available": true,
                "error": self.capture.session_log_error(),
                "body_limit_bytes": self.capture.log_body_limit(),
                "body_limit_reached": self.capture.log_body_limit_reached(),
            })
        } else {
            json!({
                "available": false,
                "error": self.capture.log_init_error().map(ToString::to_string),
            })
        };
        json!({
            "running": self.capture.is_running(),
            "address": address.map(|address| address.to_string()),
            "port": address.map(|address| address.port()),
            "https_inspection": self.capture.is_running() && self.https_inspection,
            "proxy_error": self.proxy_error,
            "pid": std::process::id(),
            "records": self.records.len(),
            "record_limit": MAX_RECORDS,
            "records_dropped": self.records.dropped(engine_dropped),
            "records_evicted": self.records.evicted(),
            "session_log": log,
        })
    }
}

/// Waits for a session log export started by [`Session::export_log`].
pub(crate) fn finish_export(
    receiver: &std::sync::mpsc::Receiver<std::io::Result<PathBuf>>,
) -> Result<PathBuf, CliError> {
    match receiver.recv_timeout(EXPORT_TIMEOUT) {
        Ok(Ok(path)) => Ok(path),
        Ok(Err(error)) => Err(export_error(&error)),
        Err(_) => Err(CliError::new(
            ErrorCode::Busy,
            "The session log export did not finish in time",
        )
        .with_hint("retry `http-proxy log save` shortly")),
    }
}

fn file_exists(path: &std::path::Path) -> CliError {
    CliError::new(
        ErrorCode::FileExists,
        format!("{} already exists", path.display()),
    )
    .with_hint("choose a new file name; existing files are never overwritten")
}

fn export_error(error: &std::io::Error) -> CliError {
    match error.kind() {
        std::io::ErrorKind::WouldBlock => CliError::new(ErrorCode::Busy, error.to_string())
            .with_hint("retry `http-proxy log save` shortly"),
        std::io::ErrorKind::AlreadyExists => {
            CliError::new(ErrorCode::FileExists, error.to_string())
                .with_hint("choose a new file name; existing files are never overwritten")
        }
        _ => CliError::new(
            ErrorCode::Io,
            format!("Could not save the session log: {error}"),
        ),
    }
}

fn capture_start_error(port: u16, error: &CaptureStartError) -> CliError {
    match error {
        CaptureStartError::MissingCaDirectory => CliError::new(
            ErrorCode::HttpsUnavailable,
            "No data directory for the HTTPS inspection CA",
        )
        .with_hint("set HOME or XDG_DATA_HOME"),
        CaptureStartError::Engine(error) => start_error(port, error),
    }
}

fn start_error(port: u16, error: &StartError) -> CliError {
    match error {
        StartError::Bind(_) => CliError::new(
            ErrorCode::ProxyStartFailed,
            format!("Could not listen on 127.0.0.1:{port}: {error}"),
        )
        .with_hint(
            "another program, the desktop app, or another daemon may use the port; try `--port 0`",
        ),
        StartError::Https(_) => CliError::new(ErrorCode::HttpsUnavailable, error.to_string()),
        _ => CliError::new(ErrorCode::ProxyStartFailed, error.to_string()),
    }
}
