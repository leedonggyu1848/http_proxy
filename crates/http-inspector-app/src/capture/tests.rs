use std::error::Error;
use std::net::TcpStream;

use super::*;

#[test]
fn session_log_export_stays_behind_capture() -> Result<(), Box<dyn Error>> {
    let mut capture = Capture::detached();
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("session.log");
    assert!(capture.export_session_log(path.clone())?.is_none());
    capture.service = CaptureService::new();
    let result = capture
        .export_session_log(path.clone())?
        .ok_or("session log missing")?
        .recv_timeout(std::time::Duration::from_secs(5))??;
    assert_eq!(result, path);
    assert!(path.is_file());
    Ok(())
}

#[test]
fn proxy_can_start_stop_and_restart() -> Result<(), Box<dyn Error>> {
    let mut capture = Capture::detached();
    capture.start(&crate::storage::Storage::unavailable(), || {});
    assert!(capture.notice.is_none());
    let address = capture.proxy_addr().ok_or("proxy did not start")?;
    assert!(TcpStream::connect(address).is_ok());

    let _dropped = capture.stop();
    assert!(capture.notice.is_none());
    assert!(!capture.is_running());
    assert!(TcpStream::connect(address).is_err());

    capture.start(&crate::storage::Storage::unavailable(), || {});
    assert!(capture.is_running());
    let _dropped = capture.stop();
    Ok(())
}

#[test]
fn remember_reports_typed_errors_and_skips_non_user_ports() -> Result<(), Box<dyn Error>> {
    let port = ProxyPort::parse("8080").map_err(|error| error.to_string())?;
    let mut choice = PortChoice {
        text: port.to_string(),
        origin: PortOrigin::User,
        settings: Settings::unavailable(),
        launch_warning: None,
    };
    assert!(matches!(
        choice.remember(port),
        Err(PortSaveError::SettingsDirectoryUnavailable)
    ));
    let file = tempfile::NamedTempFile::new()?;
    choice.settings = Settings::at(file.path());
    assert!(matches!(choice.remember(port), Err(PortSaveError::Save(_))));
    choice.origin = PortOrigin::Environment;
    assert!(choice.remember(port).is_ok());
    Ok(())
}

#[test]
fn an_occupied_port_reports_a_start_notice_and_stays_stopped() -> Result<(), Box<dyn Error>> {
    let occupied = std::net::TcpListener::bind("127.0.0.1:0")?;
    let port = occupied.local_addr()?.port();
    let mut capture = Capture::detached();
    capture.set_port_text(port.to_string());
    capture.start(&crate::storage::Storage::unavailable(), || {});
    assert!(!capture.is_running());
    assert!(matches!(
        capture.notice(),
        Some(CaptureNotice::Start { port: failed, .. }) if failed.value() == port
    ));
    Ok(())
}

#[test]
fn replay_needs_a_running_proxy() -> Result<(), Box<dyn Error>> {
    use http_inspector_exchange::{BodyLifecycle, ExchangeBuilder};

    let exchange = ExchangeBuilder::http(http::Method::GET, "http://example.test/p")?
        .request_body(Vec::new(), BodyLifecycle::Complete)
        .in_flight()?;
    let draft = ReplayDraft::new(exchange)?;
    let mut capture = Capture::detached();
    assert!(capture.replay(&draft).is_none());

    capture.start(&crate::storage::Storage::unavailable(), || {});
    assert!(capture.replay(&draft).is_some());
    let _dropped = capture.stop();
    Ok(())
}

#[test]
fn hiding_credentials_drops_collected_values() {
    let mut capture = Capture::detached();
    assert!(!capture.credentials_shown());
    let mut headers = http::HeaderMap::new();
    let _ = headers.insert(http::header::COOKIE, http::HeaderValue::from_static("id=7"));

    capture.set_credentials_shown(true);
    capture.credentials().record(
        http_inspector_exchange::RecordId::next(),
        http_inspector_exchange::credentials::CredentialSide::Request,
        &headers,
    );
    assert_eq!(capture.credentials().len(), 1);

    capture.set_credentials_shown(false);
    assert!(!capture.credentials_shown());
    assert!(capture.credentials().is_empty());
}
