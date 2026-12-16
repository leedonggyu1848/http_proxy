use std::error::Error;
use std::io;
use std::net::SocketAddr;
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use http::header::{CONTENT_TYPE, LOCATION, REFERER};
use http::{HeaderValue, Method, StatusCode};
use http_inspector_analysis::pipeline::AnalysisPipeline;
use http_inspector_analysis::url::{OriginKey, PathSegmentPattern};
use http_inspector_analysis::url_map::{NodeId, ViewNodeKey};
use http_inspector_exchange::{
    BodyLifecycle, BodyPreviewWriter, BodySide, CaptureSource, CapturedRequest, CapturedResponse,
    Exchange, ExchangeBuilder, ExchangeWriter, FailureStage, HeaderPreview, MemoryBodySource,
    Outcome, RecordId, ResponseFixture, SessionId, TunnelState, TunnelWriter,
};
use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::net::{TcpListener, TcpStream as AsyncStream};
use tokio::sync::oneshot;
use tokio::time::timeout;

use super::{add, capture_one_request};
use crate::session::{DomainDeletePreview, GraphHost, Session};
use crate::storage::{SaveBody, SaveFormat, Storage};

fn completed_get(url: &str, body: &str) -> Result<Exchange, Box<dyn Error>> {
    let builder = if url.starts_with("https://") {
        ExchangeBuilder::inspected_https(Method::GET, url)?
    } else {
        ExchangeBuilder::http(Method::GET, url)?
    };
    Ok(builder.respond(
        ResponseFixture::new(StatusCode::OK).body(body.to_owned(), BodyLifecycle::Complete),
    )?)
}

fn json_post(url: &str, body: &str) -> Result<Exchange, Box<dyn Error>> {
    Ok(ExchangeBuilder::http(Method::POST, url)?
        .header(CONTENT_TYPE, HeaderValue::from_static("application/json"))
        .request_body(body.to_owned(), BodyLifecycle::Complete)
        .respond(ResponseFixture::new(StatusCode::OK).body("ok", BodyLifecycle::Complete))?)
}

fn websocket_exchange(target: &str, state: TunnelState) -> Exchange {
    let tunnel = TunnelWriter::new();
    match state {
        TunnelState::Open => {}
        TunnelState::Closed => tunnel.close(),
        TunnelState::Failed { stage, message } => tunnel.fail(stage, message),
        TunnelState::Incomplete => tunnel.abandon(),
    }
    let response_body = BodyPreviewWriter::new(0);
    response_body.complete();
    let writer = ExchangeWriter::start(
        RecordId::next(),
        SessionId::next(),
        CaptureSource::HttpProxy,
        CapturedRequest::new(
            Method::GET,
            target.to_owned(),
            HeaderPreview::default(),
            Vec::new(),
        ),
    );
    let record = writer.exchange().clone();
    assert!(
        writer.settle(Outcome::Response(
            CapturedResponse::new(
                StatusCode::SWITCHING_PROTOCOLS,
                http::Version::HTTP_11,
                "Switching Protocols".to_owned(),
                HeaderPreview::default(),
                response_body.preview(),
            )
            .with_upgrade(tunnel.preview()),
        ))
    );
    record
}

fn streaming_request_body_with_complete_response(target: &str) -> (Exchange, BodyPreviewWriter) {
    let request_body = BodyPreviewWriter::new(16);
    let response_body = BodyPreviewWriter::new(16);
    response_body.complete();
    let writer = ExchangeWriter::start(
        RecordId::next(),
        SessionId::next(),
        CaptureSource::HttpProxy,
        CapturedRequest::new(
            Method::POST,
            target.to_owned(),
            HeaderPreview::default(),
            Vec::new(),
        ),
    );
    writer.attach_request_body(request_body.preview());
    assert!(writer.settle(Outcome::Response(CapturedResponse::new(
        StatusCode::OK,
        http::Version::HTTP_11,
        "OK".to_owned(),
        HeaderPreview::default(),
        response_body.preview(),
    ))));
    (writer.exchange().clone(), request_body)
}

fn record_ids(session: &Session) -> Vec<RecordId> {
    session.records().iter().map(Exchange::id).collect()
}

fn node_v1(session: &Session, host: &str) -> Option<NodeId> {
    session
        .analysis()
        .url_map()
        .matching_node_ids(&ViewNodeKey {
            origin: OriginKey::new("http", host, None),
            path: vec![PathSegmentPattern::Literal("v1".to_owned())],
        })
        .first()
        .copied()
}

fn wait_for_post_schemas(
    session: &mut Session,
    wake_rx: &mpsc::Receiver<()>,
    nodes: &[NodeId],
) -> Result<(), Box<dyn Error>> {
    let deadline = Instant::now() + Duration::from_secs(5);
    while nodes.iter().any(|&node| {
        session
            .analysis()
            .endpoint_schemas()
            .request_count(&[node], &Method::POST)
            == 0
    }) {
        let remaining = deadline
            .checked_duration_since(Instant::now())
            .ok_or("timed out waiting for endpoint analysis")?;
        let _ = wake_rx.recv_timeout(remaining);
        let _ = session.poll();
    }
    Ok(())
}

macro_rules! poll_until {
    ($session:expr, $ready:expr) => {
        timeout(Duration::from_secs(2), async {
            let check = $ready;
            loop {
                let _ = $session.poll();
                if let Some(value) = check(&$session) {
                    return value;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await?
    };
}

fn start_proxy(storage: &Storage) -> Result<(Session, SocketAddr), Box<dyn Error>> {
    let mut session = Session::detached(8);
    session.start_proxy(storage);
    let proxy = session
        .capture()
        .proxy_addr()
        .ok_or("proxy did not start")?;
    Ok((session, proxy))
}

async fn read_http_head(stream: &mut AsyncStream) -> io::Result<()> {
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    while reader.read_line(&mut line).await? != 0 {
        if line == "\r\n" {
            break;
        }
        line.clear();
    }
    Ok(())
}

async fn spawn_gated_upstream(
    response: &'static [u8],
    write_before_gate: bool,
) -> io::Result<(
    SocketAddr,
    oneshot::Sender<()>,
    tokio::task::JoinHandle<io::Result<()>>,
)> {
    let upstream = TcpListener::bind("127.0.0.1:0").await?;
    let addr = upstream.local_addr()?;
    let (gate_tx, gate_rx) = oneshot::channel::<()>();
    let handle = tokio::spawn(async move {
        let (mut stream, _) = upstream.accept().await?;
        read_http_head(&mut stream).await?;
        if write_before_gate {
            stream.write_all(response).await?;
            let _ = gate_rx.await;
        } else {
            let _ = gate_rx.await;
            stream.write_all(response).await?;
        }
        Ok(())
    });
    Ok((addr, gate_tx, handle))
}

fn first_completed_record(session: &Session) -> Option<Exchange> {
    session
        .records()
        .iter()
        .next()
        .filter(|record| !record.is_live())
        .cloned()
}

#[test]
fn preview_validates_exact_normalized_hosts_and_preserves_newer_records()
-> Result<(), Box<dyn Error>> {
    let mut session = Session::detached(10);
    let target_a = completed_get("http://API.Example.COM.:8080/a", "a")?;
    let target_connect =
        ExchangeBuilder::connect("api.example.com:443").tunnel(1, 2, TunnelState::Closed)?;
    let target_v6 = completed_get("http://[::1]:8080/v6", "v6")?;
    let subdomain = completed_get("https://sub.api.example.com/x", "sub")?;
    let parent = completed_get("https://example.com/y", "parent")?;
    let (id_a, id_connect, id_v6, id_sub, id_parent) = (
        target_a.id(),
        target_connect.id(),
        target_v6.id(),
        subdomain.id(),
        parent.id(),
    );

    for record in [target_a, target_connect, target_v6, subdomain, parent] {
        let _ = add(&mut session, record);
    }

    for invalid in [
        "bad host",
        "api.example.com:8080",
        "https://api.example.com",
        ".",
    ] {
        assert!(session.preview_delete_domains([invalid]).is_err());
    }
    assert_eq!(
        session.preview_delete_domains::<[&str; 0], _>([])?,
        DomainDeletePreview::default()
    );

    let preview =
        session.preview_delete_domains(["  API.Example.COM. ", "[::1]", "api.example.com"])?;
    assert_eq!(
        preview,
        DomainDeletePreview {
            domains: vec![
                GraphHost::parse("[::1]")?,
                GraphHost::parse("api.example.com")?,
            ],
            record_ids: vec![id_a, id_connect, id_v6],
            skipped_live: 0,
        }
    );

    // A newer record for the same domain arrives before confirmation; snapshot delete keeps it.
    let newer = completed_get("https://api.example.com/newer", "new")?;
    let id_newer = newer.id();
    let _ = add(&mut session, newer);

    let rev_before = session.records().revision();
    assert_eq!(
        session.delete_records(preview.record_ids),
        vec![id_a, id_connect, id_v6]
    );
    assert_eq!(session.records().revision(), rev_before.wrapping_add(1));
    assert_eq!(record_ids(&session), vec![id_sub, id_parent, id_newer]);

    // Empty, stale, duplicate, and unknown IDs are idempotent and leave revision intact.
    let rev_after = session.records().revision();
    assert_eq!(session.delete_records([]), Vec::<RecordId>::new());
    assert_eq!(
        session.delete_records([id_a, id_a, id_connect, RecordId::next()]),
        Vec::<RecordId>::new()
    );
    assert_eq!(session.records().revision(), rev_after);
    Ok(())
}

#[test]
fn skips_live_http_streaming_bodies_open_tunnels_and_open_websockets() -> Result<(), Box<dyn Error>>
{
    let mut session = Session::detached(16);
    let done_http = completed_get("http://live.test/done", "ok")?;
    let in_flight = ExchangeBuilder::http(Method::GET, "http://live.test/inflight")?.in_flight()?;
    let streaming_resp = ExchangeBuilder::http(Method::GET, "http://live.test/stream-resp")?
        .respond(ResponseFixture::new(StatusCode::OK).body("part", BodyLifecycle::Streaming))?;
    let (streaming_req, req_body_writer) =
        streaming_request_body_with_complete_response("http://live.test/stream-req");
    let open_ws = websocket_exchange("http://live.test/ws-open", TunnelState::Open);
    let closed_ws = websocket_exchange("http://live.test/ws-closed", TunnelState::Closed);
    let failed_ws = websocket_exchange(
        "http://live.test/ws-failed",
        TunnelState::Failed {
            stage: FailureStage::Tunnel,
            message: "reset".to_owned(),
        },
    );
    let open_tunnel = ExchangeBuilder::connect("live.test:443").tunnel(1, 2, TunnelState::Open)?;
    let closed_tunnel =
        ExchangeBuilder::connect("live.test:443").tunnel(1, 2, TunnelState::Closed)?;

    let streaming_req_id = streaming_req.id();
    let expected_deletable = vec![
        done_http.id(),
        closed_ws.id(),
        failed_ws.id(),
        closed_tunnel.id(),
    ];
    let live_ids = vec![
        in_flight.id(),
        streaming_resp.id(),
        streaming_req_id,
        open_ws.id(),
        open_tunnel.id(),
    ];

    for record in [
        done_http,
        in_flight,
        streaming_resp,
        streaming_req,
        open_ws,
        closed_ws,
        failed_ws,
        open_tunnel,
        closed_tunnel,
    ] {
        let _ = add(&mut session, record);
    }

    let preview = session.preview_delete_domains(["live.test"])?;
    assert_eq!(preview.record_ids, expected_deletable);
    assert_eq!(preview.skipped_live, 5);

    // Passing live IDs explicitly to `delete_records` still skips them and leaves revision intact.
    let rev_before = session.records().revision();
    assert_eq!(
        session.delete_records(live_ids.clone()),
        Vec::<RecordId>::new()
    );
    assert_eq!(session.records().revision(), rev_before);

    // Deleting the snapshot removes only completed records and preserves live ones in order.
    assert_eq!(
        session.delete_records(preview.record_ids),
        expected_deletable
    );
    assert_eq!(record_ids(&session), live_ids);

    // Once the streaming request body ends, that exchange becomes eligible.
    req_body_writer.complete();
    let preview_after = session.preview_delete_domains(["live.test"])?;
    assert_eq!(preview_after.record_ids, vec![streaming_req_id]);
    assert_eq!(preview_after.skipped_live, 4);
    Ok(())
}

#[test]
fn small_capacity_eviction_preserves_historical_aggregates_and_loss_counters()
-> Result<(), Box<dyn Error>> {
    let old = json_post("http://history.test/v1", r#"{"old":1}"#)?;
    let keep = json_post("http://keep.test/v1", r#"{"keep":2}"#)?;
    let drop = json_post("http://drop.test/v1", r#"{"drop":3}"#)?;

    let bodies = Arc::new(
        MemoryBodySource::new()
            .with_body(old.id(), BodySide::Request, r#"{"old":1}"#)
            .with_body(keep.id(), BodySide::Request, r#"{"keep":2}"#)
            .with_body(drop.id(), BodySide::Request, r#"{"drop":3}"#),
    );
    let (wake_tx, wake_rx) = mpsc::channel();
    let mut session = Session::detached(2);
    session.analysis = AnalysisPipeline::start(bodies, move || {
        let _ = wake_tx.send(());
    });

    let (old_id, keep_id, drop_id) = (old.id(), keep.id(), drop.id());
    let _ = add(&mut session, old);
    let _ = add(&mut session, keep);
    assert_eq!(add(&mut session, drop).evicted, vec![old_id]);
    assert_eq!(session.records().evicted(), 1);

    let old_node = node_v1(&session, "history.test").ok_or("missing history node")?;
    let keep_node = node_v1(&session, "keep.test").ok_or("missing keep node")?;
    let drop_node = node_v1(&session, "drop.test").ok_or("missing drop node")?;
    wait_for_post_schemas(&mut session, &wake_rx, &[old_node, keep_node, drop_node])?;

    let preview = session.preview_delete_domains(["drop.test"])?;
    assert_eq!(preview.record_ids, vec![drop_id]);
    assert_eq!(session.delete_records(preview.record_ids), vec![drop_id]);

    // Attempting to delete an already-evicted record is a no-op and preserves its history.
    let rev_after = session.records().revision();
    assert_eq!(session.delete_records([old_id]), Vec::<RecordId>::new());
    assert_eq!(session.records().revision(), rev_after);

    assert_eq!(session.records().evicted(), 1);
    assert_eq!(record_ids(&session), vec![keep_id]);
    assert!(session.analysis().url_map().node(drop_node).is_none());
    assert!(
        !session
            .analysis()
            .url_map()
            .graph()
            .domains()
            .contains_key("drop.test")
    );
    assert_eq!(
        session
            .analysis()
            .endpoint_schemas()
            .merged(&[drop_node])
            .len(),
        0
    );

    // Reusing the pruned arena slot for a new host keeps the deleted generational handle stale.
    let _ = add(&mut session, completed_get("http://reuse.test/v1", "new")?);
    let reuse_node = node_v1(&session, "reuse.test").ok_or("missing reuse node")?;
    assert_ne!(reuse_node, drop_node);
    assert!(session.analysis().url_map().node(drop_node).is_none());

    // Historical aggregates for the evicted `history.test` record survive completely.
    assert!(session.analysis().url_map().node(old_node).is_some());
    assert_eq!(
        session
            .analysis()
            .url_map()
            .graph()
            .domains()
            .get("history.test")
            .map(|summary| summary.request_count),
        Some(1)
    );
    assert_eq!(
        session
            .analysis()
            .endpoint_schemas()
            .request_count(&[old_node], &Method::POST),
        1
    );
    assert_eq!(
        session
            .analysis()
            .endpoint_schemas()
            .request_count(&[keep_node], &Method::POST),
        1
    );
    Ok(())
}

#[test]
fn session_delete_prunes_nodes_and_keeps_still_referenced_cross_domain_edges()
-> Result<(), Box<dyn Error>> {
    let mut session = Session::detached(8);
    let app = completed_get("https://app.test/home", "home")?;
    let cdn = ExchangeBuilder::inspected_https(Method::GET, "https://cdn.test/bundle.js")?
        .header(REFERER, HeaderValue::from_static("https://app.test/home"))
        .respond(ResponseFixture::new(StatusCode::OK).body("js", BodyLifecycle::Complete))?;
    let redir = ExchangeBuilder::inspected_https(Method::GET, "https://go.test/r")?.respond(
        ResponseFixture::new(StatusCode::FOUND)
            .header(LOCATION, HeaderValue::from_static("https://dest.test/p")),
    )?;
    for record in [app, cdn, redir] {
        let _ = add(&mut session, record);
    }

    // Delete `app.test`: its URL tree origin is pruned, but `app.test` stays in graph as edge source.
    let preview_app = session.preview_delete_domains(["app.test"])?;
    assert_eq!(session.delete_records(preview_app.record_ids).len(), 1);
    assert!(
        !session
            .analysis()
            .url_map()
            .origins()
            .contains_key(&OriginKey::new("https", "app.test", None))
    );
    assert_eq!(
        session
            .analysis()
            .url_map()
            .graph()
            .domains()
            .get("app.test")
            .map(|d| d.request_count),
        Some(0)
    );

    // Delete `go.test`: redirect edge and unreferenced `dest.test` disappear too.
    let preview_go = session.preview_delete_domains(["go.test"])?;
    assert_eq!(session.delete_records(preview_go.record_ids).len(), 1);
    let domains = session.analysis().url_map().graph().domains();
    assert!(!domains.contains_key("go.test"));
    assert!(!domains.contains_key("dest.test"));

    // Delete `cdn.test`: now `app.test` has no remaining references and is pruned.
    let preview_cdn = session.preview_delete_domains(["cdn.test"])?;
    assert_eq!(session.delete_records(preview_cdn.record_ids).len(), 1);
    assert_eq!(session.analysis().url_map().node_count(), 0);
    assert!(session.analysis().url_map().graph().domains().is_empty());
    assert!(
        session
            .analysis()
            .url_map()
            .graph()
            .domain_edges()
            .is_empty()
    );
    Ok(())
}

#[tokio::test]
async fn live_proxy_skips_in_flight_http_and_keeps_exported_body_file() -> Result<(), Box<dyn Error>>
{
    let root = tempfile::tempdir()?;
    let output = tempfile::tempdir()?;
    let storage = Storage::at(root.path(), 64, 0);
    let (mut session, proxy) = start_proxy(&storage)?;
    let _target = capture_one_request(proxy).await?;
    let completed = poll_until!(session, first_completed_record);

    let save_req = SaveBody::new(
        &completed,
        BodySide::Response,
        SaveFormat::Decoded,
        output.path().to_path_buf(),
    )
    .ok_or("missing response")?;
    let saved = storage
        .save_body(save_req)?
        .recv_timeout(Duration::from_secs(2))??;
    assert_eq!(std::fs::read(saved.path())?, b"OK");

    let (upstream_addr, release_tx, serve) = spawn_gated_upstream(
        b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\nConnection: close\r\n\r\nSLOW",
        false,
    )
    .await?;
    let client = tokio::spawn(async move {
        let mut stream = AsyncStream::connect(proxy).await?;
        let req = format!(
            "GET http://{upstream_addr}/slow HTTP/1.1\r\nHost: {upstream_addr}\r\nConnection: close\r\n\r\n"
        );
        stream.write_all(req.as_bytes()).await?;
        let mut response = String::new();
        stream.read_to_string(&mut response).await?;
        Ok::<_, io::Error>(response)
    });

    let live_id = poll_until!(session, |s: &Session| s.records().get(1).map(Exchange::id));

    let preview = session.preview_delete_domains(["127.0.0.1"])?;
    assert_eq!(preview.record_ids, vec![completed.id()]);
    assert_eq!(preview.skipped_live, 1);

    assert_eq!(
        session.delete_records(preview.record_ids),
        vec![completed.id()]
    );
    assert_eq!(record_ids(&session), vec![live_id]);
    assert_eq!(std::fs::read(saved.path())?, b"OK");

    let _ = release_tx.send(());
    let response = timeout(Duration::from_secs(2), client).await???;
    assert!(response.ends_with("SLOW"));
    timeout(Duration::from_secs(2), serve).await???;
    session.stop_proxy();
    Ok(())
}

#[tokio::test]
async fn live_proxy_skips_open_websocket_until_closed() -> Result<(), Box<dyn Error>> {
    let (mut session, proxy) = start_proxy(&Storage::unavailable())?;
    let _target = capture_one_request(proxy).await?;
    let completed_id = poll_until!(session, first_completed_record).id();

    let (upstream_addr, close_tx, server) = spawn_gated_upstream(
        b"HTTP/1.1 101 Switching Protocols\r\n\
          Upgrade: websocket\r\n\
          Connection: Upgrade\r\n\
          Sec-WebSocket-Accept: s3pPLMBiTxaQ9kYGzzhZRbK+xOo=\r\n\r\n",
        true,
    )
    .await?;
    let mut ws_client = open_websocket_through_proxy(proxy, upstream_addr).await?;

    let ws_id = poll_until!(session, |s: &Session| {
        s.records()
            .get(1)
            .filter(|record| {
                matches!(record.outcome(), Outcome::Response(resp) if resp.upgrade().is_some())
            })
            .map(Exchange::id)
    });

    let preview = session.preview_delete_domains(["127.0.0.1"])?;
    assert_eq!(preview.record_ids, vec![completed_id]);
    assert_eq!(preview.skipped_live, 1);

    assert_eq!(
        session.delete_records([completed_id, ws_id]),
        vec![completed_id]
    );
    assert_eq!(record_ids(&session), vec![ws_id]);

    let _ = close_tx.send(());
    drop(ws_client.shutdown().await);
    drop(ws_client);
    timeout(Duration::from_secs(2), server).await???;

    poll_until!(session, |s: &Session| {
        s.record(ws_id)
            .is_some_and(|record| !record.is_live())
            .then_some(())
    });

    let preview_closed = session.preview_delete_domains(["127.0.0.1"])?;
    assert_eq!(preview_closed.record_ids, vec![ws_id]);
    assert_eq!(preview_closed.skipped_live, 0);
    assert_eq!(
        session.delete_records(preview_closed.record_ids),
        vec![ws_id]
    );
    assert!(session.records().is_empty());
    assert_eq!(session.analysis().url_map().node_count(), 0);
    session.stop_proxy();
    Ok(())
}

async fn open_websocket_through_proxy(
    proxy: SocketAddr,
    upstream: SocketAddr,
) -> io::Result<AsyncStream> {
    let mut client = AsyncStream::connect(proxy).await?;
    let request = format!(
        "GET http://{upstream}/chat HTTP/1.1\r\n\
         Host: {upstream}\r\n\
         Upgrade: websocket\r\n\
         Connection: Upgrade\r\n\
         Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\
         Sec-WebSocket-Version: 13\r\n\r\n"
    );
    client.write_all(request.as_bytes()).await?;
    let mut head = Vec::new();
    let mut byte = [0_u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        let read = client.read(&mut byte).await?;
        if read == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "proxy closed before 101",
            ));
        }
        head.extend_from_slice(&byte);
    }
    if !head.starts_with(b"HTTP/1.1 101") {
        return Err(io::Error::other(format!(
            "expected 101 Switching Protocols, got {:?}",
            String::from_utf8_lossy(&head)
        )));
    }
    Ok(client)
}
