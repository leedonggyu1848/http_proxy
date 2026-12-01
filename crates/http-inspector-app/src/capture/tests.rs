use std::error::Error;
use std::net::{SocketAddr, TcpStream};
use std::sync::mpsc;
use std::time::Duration;

use http::Method;
use http_inspector_exchange::ExchangeBuilder;
use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::net::{TcpListener, TcpStream as AsyncStream};
use tokio::time::timeout;

use super::*;

#[test]
fn proxy_can_start_stop_and_restart() -> Result<(), Box<dyn Error>> {
    let mut capture = Capture::detached();
    let mut records = RecordList::new(2);
    capture.start(None, || {});
    assert!(capture.notice.is_none());
    let address = capture
        .proxy
        .as_ref()
        .ok_or("proxy did not start")?
        .local_addr();
    assert!(TcpStream::connect(address).is_ok());

    capture.stop(&mut records);
    assert!(capture.notice.is_none());
    assert!(capture.proxy.is_none());
    assert!(TcpStream::connect(address).is_err());

    capture.start(None, || {});
    assert!(capture.proxy.is_some());
    capture.stop(&mut records);
    Ok(())
}

#[tokio::test]
async fn failure_drains_records_and_releases_the_proxy() -> Result<(), Box<dyn Error>> {
    let mut capture = Capture::detached();
    let mut records = RecordList::new(1);
    let mut analysis = AnalysisPipeline::disabled();
    let older = ExchangeBuilder::http(Method::GET, "http://fixture.test/older")?.in_flight()?;
    let mut selected = Some(older.id());
    let _evicted = add_record(&mut records, &mut selected, older);

    let (signal, notified) = mpsc::sync_channel(1);
    capture.start(None, move || {
        let _ = signal.try_send(());
    });
    let address = capture
        .proxy
        .as_ref()
        .ok_or("proxy did not start")?
        .local_addr();
    let target = capture_one_request(address).await?;
    notified.recv_timeout(Duration::from_secs(2))?;

    capture.release_after_failure(
        "test failure".to_owned(),
        &mut records,
        &mut selected,
        &mut analysis,
    );

    assert!(capture.proxy.is_none());
    assert!(
        matches!(capture.notice, Some(CaptureNotice::Failed { message, stop_error: None }) if message == "test failure")
    );
    assert!(TcpStream::connect(address).is_err());
    assert_eq!(records.evicted(), 1);
    assert_eq!(selected, None);
    assert_eq!(
        records
            .iter()
            .next()
            .ok_or("record not received")?
            .request()
            .target(),
        target
    );
    assert!(analysis.url_map().node_count() > 0);
    Ok(())
}

async fn capture_one_request(proxy: SocketAddr) -> Result<String, Box<dyn Error>> {
    let upstream = TcpListener::bind("127.0.0.1:0").await?;
    let upstream_address = upstream.local_addr()?;
    let target = format!("http://{upstream_address}/new");
    let serve = async {
        let (connection, _) = upstream.accept().await?;
        let mut connection = BufReader::new(connection);
        let mut line = String::new();
        while connection.read_line(&mut line).await? != 0 {
            if line == "\r\n" {
                break;
            }
            line.clear();
        }
        connection
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nOK")
            .await
    };
    let request = async {
        let mut connection = AsyncStream::connect(proxy).await?;
        let request = format!(
            "GET {target} HTTP/1.1\r\nHost: {upstream_address}\r\nConnection: close\r\n\r\n"
        );
        connection.write_all(request.as_bytes()).await?;
        let mut response = String::new();
        connection.read_to_string(&mut response).await?;
        Ok::<_, io::Error>(response)
    };
    let ((), response) = timeout(Duration::from_secs(2), async {
        tokio::try_join!(serve, request)
    })
    .await??;
    assert!(response.ends_with("OK"));
    Ok(target)
}

#[test]
fn eviction_clears_only_the_selection_that_was_removed() -> Result<(), Box<dyn Error>> {
    let mut records = RecordList::new(2);
    let mut selected = None;
    let add = |records: &mut RecordList<Exchange>, selected: &mut Option<RecordId>, path| {
        let record = ExchangeBuilder::http(Method::GET, format!("http://fixture.test/{path}"))?
            .in_flight()?;
        let id = record.id();
        let _evicted = add_record(records, selected, record);
        Ok::<_, Box<dyn Error>>(id)
    };
    add(&mut records, &mut selected, "a")?;
    let id = add(&mut records, &mut selected, "b")?;
    selected = Some(id);
    add(&mut records, &mut selected, "c")?;
    assert_eq!(selected, Some(id));

    add(&mut records, &mut selected, "d")?;
    assert_eq!(selected, None);
    assert_eq!(records.evicted(), 2);
    Ok(())
}

#[test]
fn remember_reports_typed_errors_and_skips_non_user_ports() -> Result<(), Box<dyn Error>> {
    let port = ProxyPort::parse("8080").map_err(|error| error.to_string())?;
    let mut choice = PortChoice {
        text: port.to_string(),
        origin: PortOrigin::User,
        settings_directory: None,
        launch_warning: None,
    };
    assert!(matches!(
        choice.remember(port),
        Err(PortSaveError::SettingsDirectoryUnavailable)
    ));
    let file = tempfile::NamedTempFile::new()?;
    choice.settings_directory = Some(file.path().to_path_buf());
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
    capture.start(None, || {});
    assert!(!capture.is_running());
    assert!(matches!(
        capture.notice(),
        Some(CaptureNotice::Start { port: failed, .. }) if failed.value() == port
    ));
    Ok(())
}
