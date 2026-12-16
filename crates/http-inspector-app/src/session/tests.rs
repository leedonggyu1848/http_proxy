use std::error::Error;
use std::io;
use std::net::{SocketAddr, TcpStream};
use std::sync::mpsc;
use std::time::Duration;

use http::Method;
use http_inspector_exchange::ExchangeBuilder;
use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::net::{TcpListener, TcpStream as AsyncStream};
use tokio::time::timeout;

use super::*;
use crate::capture::CaptureNotice;
use crate::storage::{SaveBody, SaveFormat, Storage};

mod selective_delete;

fn fixture(path: &str) -> Result<Exchange, Box<dyn Error>> {
    Ok(ExchangeBuilder::http(Method::GET, format!("http://fixture.test/{path}"))?.in_flight()?)
}

/// Adds `record` the way the proxy's records arrive.
fn add(session: &mut Session, record: Exchange) -> SessionEvents {
    let mut events = SessionEvents::default();
    session.add(record, &mut events);
    events
}

#[test]
fn eviction_reports_only_the_records_that_were_removed() -> Result<(), Box<dyn Error>> {
    let mut session = Session::detached(2);
    let a = fixture("a")?;
    let first = a.id();
    assert_eq!(
        add(&mut session, a),
        SessionEvents {
            arrived: 1,
            ..SessionEvents::default()
        }
    );
    let b = fixture("b")?;
    let second = b.id();
    assert_eq!(add(&mut session, b).evicted, Vec::<RecordId>::new());

    assert_eq!(add(&mut session, fixture("c")?).evicted, vec![first]);
    assert_eq!(add(&mut session, fixture("d")?).evicted, vec![second]);
    assert_eq!(session.records().evicted(), 2);
    assert!(session.record(second).is_none());
    Ok(())
}

#[test]
fn analysis_follows_records_and_clear() -> Result<(), Box<dyn Error>> {
    let mut session = Session::detached(1);
    let _events = add(&mut session, fixture("api")?);
    assert!(session.analysis().url_map().node_count() > 0);

    session.clear();
    assert!(session.records().is_empty());
    assert_eq!(session.records().evicted(), 0);
    assert_eq!(session.analysis().url_map().node_count(), 0);
    Ok(())
}

#[test]
fn a_detached_session_polls_no_events() {
    let mut session = Session::detached(1);
    assert_eq!(session.poll(), SessionEvents::default());
    session.stop_proxy();
    assert!(session.capture().notice().is_none());
}

#[test]
fn start_and_stop_drive_the_proxy() {
    let mut session = Session::detached(1);
    session.start_proxy(&crate::storage::Storage::unavailable());
    assert!(session.capture().is_running());
    session.stop_proxy();
    assert!(!session.capture().is_running());
    assert!(session.capture().notice().is_none());
}

#[tokio::test]
async fn poll_reports_records_the_proxy_captured() -> Result<(), Box<dyn Error>> {
    let (signal, notified) = mpsc::sync_channel(1);
    let mut session = Session::detached(1);
    session.wake = Arc::new(move || {
        let _ = signal.try_send(());
    });
    session.start_proxy(&crate::storage::Storage::unavailable());
    let address = session
        .capture()
        .proxy_addr()
        .ok_or("proxy did not start")?;
    let target = capture_one_request(address).await?;
    notified.recv_timeout(Duration::from_secs(2))?;

    let events = timeout(Duration::from_secs(2), async {
        loop {
            let events = session.poll();
            if events.arrived > 0 {
                return events;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await?;

    assert_eq!(events.arrived, 1);
    assert!(!events.proxy_failed);
    let record = session.records().iter().next().ok_or("record not kept")?;
    assert_eq!(record.request().target(), target);
    session.stop_proxy();
    Ok(())
}

#[tokio::test]
async fn captured_body_saves_through_storage_without_overwriting() -> Result<(), Box<dyn Error>> {
    let root = tempfile::tempdir()?;
    let output = tempfile::tempdir()?;
    let storage = Storage::at(root.path(), 64, 0);
    let mut session = Session::detached(1);
    session.start_proxy(&storage);
    let address = session
        .capture()
        .proxy_addr()
        .ok_or("proxy did not start")?;
    let _target = capture_one_request(address).await?;
    let record = timeout(Duration::from_secs(2), async {
        loop {
            let _events = session.poll();
            if let Some(record) = session.records().iter().next() {
                return record.clone();
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await?;
    let request = SaveBody::new(
        &record,
        http_inspector_exchange::BodySide::Response,
        SaveFormat::Decoded,
        output.path().to_path_buf(),
    )
    .ok_or("response missing")?;
    let first = storage
        .save_body(request.clone())?
        .recv_timeout(Duration::from_secs(2))??;
    let second = storage
        .save_body(request)?
        .recv_timeout(Duration::from_secs(2))??;
    assert_eq!(std::fs::read(first.path())?, b"OK");
    assert_eq!(std::fs::read(second.path())?, b"OK");
    assert_ne!(first.path(), second.path());
    assert!(first.complete() && second.complete());
    session.stop_proxy();
    Ok(())
}

#[tokio::test]
async fn failure_drains_records_and_releases_the_proxy() -> Result<(), Box<dyn Error>> {
    let (signal, notified) = mpsc::sync_channel(1);
    let mut session = Session::detached(1);
    session.wake = Arc::new(move || {
        let _ = signal.try_send(());
    });
    let older = fixture("older")?;
    let older_id = older.id();
    let _events = add(&mut session, older);

    session.start_proxy(&crate::storage::Storage::unavailable());
    let address = session
        .capture()
        .proxy_addr()
        .ok_or("proxy did not start")?;
    let target = capture_one_request(address).await?;
    notified.recv_timeout(Duration::from_secs(2))?;

    let mut events = SessionEvents::default();
    session.release_after_failure("test failure".to_owned(), &mut events);

    assert!(events.proxy_failed);
    assert_eq!(events.arrived, 1);
    assert_eq!(events.evicted, vec![older_id]);
    assert!(!session.capture().is_running());
    assert!(
        matches!(session.capture().notice(), Some(CaptureNotice::Failed { message, stop_error: None }) if message == "test failure")
    );
    assert!(TcpStream::connect(address).is_err());
    assert_eq!(session.records().evicted(), 1);
    assert_eq!(
        session
            .records()
            .iter()
            .next()
            .ok_or("record not received")?
            .request()
            .target(),
        target
    );
    assert!(session.analysis().url_map().node_count() > 0);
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
