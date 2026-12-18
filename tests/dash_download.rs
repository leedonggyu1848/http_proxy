//! End-to-end integration tests for static MPEG-DASH VOD inspection,
//! archive capture reuse, manual HTTPS origin-scoped credentials, redirect
//! policies, cancellation, and local `ffmpeg` MP4 remuxing.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::io::Write as _;
use std::net::SocketAddr;
use std::path::Path;
use std::process::Command;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use flate2::Compression;
use flate2::write::GzEncoder;
use http::header::{AUTHORIZATION, COOKIE, HeaderName, HeaderValue};
use http::{Method, StatusCode};
use http_inspector_app::dash as app_dash;
use http_inspector_app::storage::Storage;
use http_inspector_core::interception::{ProxyConfig, ProxyHandle};
use http_inspector_dash::{
    DashContainer, DashDownloadConfig, DashDownloadError, DashDownloadOutcome, DashDownloadPhase,
    DashDownloadPlan, DashInspectError, DashResource, DashSegmentPlan, DashSegmentRole,
    DashSegmentSource, DashSelection, DashSelectionError, DashStartError, DashTrackKind,
    DashTrackPlan, build_download_plan, inspect_dash_session, is_dash_manifest_record,
    start_dash_download, start_dash_download_with_manual,
};
use http_inspector_exchange::{
    BodyLifecycle, BodySide, Exchange, ExchangeBuilder, Outcome, RecordId, ResponseFixture,
    SessionId,
};
use http_inspector_hls::{HlsUrl, ManualCredentials, ManualCredentialsError};
use http_inspector_store::BodyStore;
use http_inspector_store::body_store::BodyRecorder;
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Notify;
use tokio::time::timeout;
use tokio_rustls::TlsAcceptor;

pub mod common;
#[path = "dash_download/playback.rs"]
mod playback;

use common::{
    ReceivedRequest, TEST_TIMEOUT, TestError, TestResult, loopback_tls_acceptor, next_record,
    read_headers, read_request, settled, wait_for_body_end,
};

const SYNTHETIC_COOKIE: &str = "sid=synthetic-dash-cookie";
const SYNTHETIC_AUTHORIZATION: &str = "Bearer synthetic-dash-token";
const SYNTHETIC_SIGNED_QUERY: &str = "sig=synthetic-signed-query-secret";

struct MediaFixtures {
    _dir: TempDir,
    fmp4_files: HashMap<String, Vec<u8>>,
    single_video_mp4: Vec<u8>,
    single_audio_mp4: Vec<u8>,
    muxed_ts: Vec<Vec<u8>>,
    video_ts: Vec<Vec<u8>>,
}

static FIXTURES: OnceLock<Result<MediaFixtures, String>> = OnceLock::new();

fn media_fixtures() -> TestResult<&'static MediaFixtures> {
    let result = FIXTURES.get_or_init(|| build_media_fixtures().map_err(|e| e.to_string()));
    match result {
        Ok(fixtures) => Ok(fixtures),
        Err(message) => Err(message.clone().into()),
    }
}

fn run_ffmpeg_fixture(args: &[&str], dir: &Path) -> TestResult<()> {
    let output = Command::new("ffmpeg")
        .current_dir(dir)
        .args(["-nostdin", "-hide_banner", "-v", "error", "-y"])
        .args(args)
        .output()
        .map_err(|error| format!("failed to run ffmpeg: {error}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("ffmpeg fixture failed ({}): {stderr}", output.status).into());
    }
    Ok(())
}

fn read_numbered_ts(dir: &Path, prefix: &str) -> TestResult<Vec<Vec<u8>>> {
    let mut parts = Vec::new();
    for idx in 0..10 {
        let path = dir.join(format!("{prefix}{idx}.ts"));
        if !path.exists() {
            break;
        }
        parts.push(std::fs::read(path)?);
    }
    if parts.is_empty() {
        return Err(format!("no TS segments generated for {prefix}").into());
    }
    Ok(parts)
}

fn build_fmp4_fixture(root: &Path) -> TestResult<HashMap<String, Vec<u8>>> {
    let dash_dir = root.join("fmp4");
    std::fs::create_dir(&dash_dir)?;
    let args = [
        "-f",
        "lavfi",
        "-i",
        "testsrc=size=160x90:rate=10:duration=2",
        "-f",
        "lavfi",
        "-i",
        "sine=frequency=440:sample_rate=48000:duration=2",
        "-map",
        "0:v",
        "-map",
        "1:a",
        "-c:v",
        "libx264",
        "-preset",
        "ultrafast",
        "-pix_fmt",
        "yuv420p",
        "-g",
        "10",
        "-keyint_min",
        "10",
        "-sc_threshold",
        "0",
        "-c:a",
        "aac",
        "-b:a",
        "64k",
        "-ar",
        "48000",
        "-ac",
        "1",
        "-f",
        "dash",
        "-seg_duration",
        "1",
        "-use_timeline",
        "1",
        "-use_template",
        "1",
        "-init_seg_name",
        "init-stream$RepresentationID$.m4s",
        "-media_seg_name",
        "chunk-stream$RepresentationID$-$Number%05d$.m4s",
        "demo.mpd",
    ];
    run_ffmpeg_fixture(&args, &dash_dir)?;
    let mut fmp4_files = HashMap::new();
    for entry in std::fs::read_dir(&dash_dir)? {
        let entry = entry?;
        if entry.file_type()?.is_file() {
            let name = entry.file_name().to_string_lossy().into_owned();
            fmp4_files.insert(name, std::fs::read(entry.path())?);
        }
    }
    Ok(fmp4_files)
}

type SegmentBytesList = Vec<Vec<u8>>;

fn build_ts_fixtures(root: &Path) -> TestResult<(SegmentBytesList, SegmentBytesList)> {
    let ts_dir = root.join("ts");
    std::fs::create_dir(&ts_dir)?;
    let muxed_args = [
        "-f",
        "lavfi",
        "-i",
        "testsrc=size=160x90:rate=10:duration=4",
        "-f",
        "lavfi",
        "-i",
        "sine=frequency=440:sample_rate=48000:duration=4",
        "-c:v",
        "libx264",
        "-preset",
        "ultrafast",
        "-pix_fmt",
        "yuv420p",
        "-g",
        "10",
        "-keyint_min",
        "10",
        "-sc_threshold",
        "0",
        "-c:a",
        "aac",
        "-b:a",
        "64k",
        "-ar",
        "48000",
        "-ac",
        "1",
        "-f",
        "hls",
        "-hls_time",
        "1",
        "-hls_list_size",
        "0",
        "-hls_segment_filename",
        "muxed-%d.ts",
        "muxed.m3u8",
    ];
    let video_args = [
        "-f",
        "lavfi",
        "-i",
        "testsrc=size=160x90:rate=10:duration=2",
        "-c:v",
        "libx264",
        "-preset",
        "ultrafast",
        "-pix_fmt",
        "yuv420p",
        "-g",
        "10",
        "-f",
        "hls",
        "-hls_time",
        "1",
        "-hls_list_size",
        "0",
        "-hls_segment_filename",
        "video-%d.ts",
        "video.m3u8",
    ];
    run_ffmpeg_fixture(&muxed_args, &ts_dir)?;
    run_ffmpeg_fixture(&video_args, &ts_dir)?;
    Ok((
        read_numbered_ts(&ts_dir, "muxed-")?,
        read_numbered_ts(&ts_dir, "video-")?,
    ))
}

fn build_single_file_fixtures(root: &Path) -> TestResult<(Vec<u8>, Vec<u8>)> {
    let single_dir = root.join("single");
    std::fs::create_dir(&single_dir)?;
    let video_args = [
        "-f",
        "lavfi",
        "-i",
        "testsrc=size=160x90:rate=10:duration=2",
        "-c:v",
        "libx264",
        "-preset",
        "ultrafast",
        "-pix_fmt",
        "yuv420p",
        "-g",
        "10",
        "-movflags",
        "+frag_keyframe+empty_moov+default_base_moof",
        "-f",
        "mp4",
        "video-single.mp4",
    ];
    let audio_args = [
        "-f",
        "lavfi",
        "-i",
        "sine=frequency=440:sample_rate=48000:duration=2",
        "-c:a",
        "aac",
        "-b:a",
        "64k",
        "-ar",
        "48000",
        "-ac",
        "1",
        "-movflags",
        "+frag_keyframe+empty_moov+default_base_moof",
        "-f",
        "mp4",
        "audio-single.mp4",
    ];
    run_ffmpeg_fixture(&video_args, &single_dir)?;
    run_ffmpeg_fixture(&audio_args, &single_dir)?;
    Ok((
        std::fs::read(single_dir.join("video-single.mp4"))?,
        std::fs::read(single_dir.join("audio-single.mp4"))?,
    ))
}

fn build_media_fixtures() -> TestResult<MediaFixtures> {
    let dir = TempDir::new()?;
    let fmp4_files = build_fmp4_fixture(dir.path())?;
    let (muxed_ts, video_ts) = build_ts_fixtures(dir.path())?;
    let (single_video_mp4, single_audio_mp4) = build_single_file_fixtures(dir.path())?;
    Ok(MediaFixtures {
        _dir: dir,
        fmp4_files,
        single_video_mp4,
        single_audio_mp4,
        muxed_ts,
        video_ts,
    })
}

/// Probes streams via `ffprobe` and verifies full decoding via `ffmpeg -f null -`.
fn verify_mp4_streams(path: &Path) -> TestResult<Vec<(String, String)>> {
    let probe = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-show_entries",
            "stream=codec_type,codec_name",
            "-of",
            "csv=p=0",
        ])
        .arg(path)
        .output()
        .map_err(|error| format!("failed to run ffprobe: {error}"))?;
    if !probe.status.success() {
        let stderr = String::from_utf8_lossy(&probe.stderr);
        return Err(format!("ffprobe failed ({}): {stderr}", probe.status).into());
    }
    let streams: Vec<(String, String)> = String::from_utf8(probe.stdout)?
        .lines()
        .filter_map(|line| {
            let (codec_name, codec_type) = line.trim().split_once(',')?;
            Some((codec_type.to_owned(), codec_name.to_owned()))
        })
        .collect();

    let decode = Command::new("ffmpeg")
        .args(["-nostdin", "-hide_banner", "-v", "error", "-i"])
        .arg(path)
        .args(["-f", "null", "-"])
        .output()
        .map_err(|error| format!("failed to run ffmpeg: {error}"))?;
    if !decode.status.success() {
        let stderr = String::from_utf8_lossy(&decode.stderr);
        return Err(format!("ffmpeg decode failed ({}): {stderr}", decode.status).into());
    }
    Ok(streams)
}

fn segment_url_tags(urls: impl IntoIterator<Item = String>) -> String {
    let mut out = String::new();
    for url in urls {
        let _ = write!(out, r#"<SegmentURL media="{url}" />"#);
    }
    out
}

fn gzip_bytes(input: &[u8]) -> TestResult<Vec<u8>> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(input)?;
    Ok(encoder.finish()?)
}

fn dir_entry_count(path: &Path) -> TestResult<usize> {
    Ok(std::fs::read_dir(path)?.count())
}

fn assert_no_secrets(label: &str, text: &str) -> TestResult<()> {
    for secret in [
        SYNTHETIC_COOKIE,
        SYNTHETIC_AUTHORIZATION,
        SYNTHETIC_SIGNED_QUERY,
    ] {
        if text.contains(secret) {
            return Err(format!("{label} leaked secret {secret:?}: {text}").into());
        }
    }
    Ok(())
}

#[derive(Clone)]
struct HttpRoute {
    status: u16,
    reason: &'static str,
    content_type: &'static str,
    content_encoding: Option<&'static str>,
    location: Option<String>,
    body: Vec<u8>,
    forbid_sensitive: bool,
    on_hit: Option<Arc<Notify>>,
    hold_until: Option<Arc<Notify>>,
}

impl HttpRoute {
    fn ok(content_type: &'static str, body: Vec<u8>) -> Self {
        Self {
            status: 200,
            reason: "OK",
            content_type,
            content_encoding: None,
            location: None,
            body,
            forbid_sensitive: false,
            on_hit: None,
            hold_until: None,
        }
    }

    fn status(status: u16, reason: &'static str) -> Self {
        Self {
            status,
            reason,
            content_type: "text/plain",
            content_encoding: None,
            location: None,
            body: Vec::new(),
            forbid_sensitive: false,
            on_hit: None,
            hold_until: None,
        }
    }
}

#[derive(Default)]
struct HttpServerState {
    hits: HashMap<String, usize>,
    headers: HashMap<String, Vec<Vec<(String, String)>>>,
}

async fn spawn_http_server(
    routes: HashMap<String, HttpRoute>,
) -> TestResult<(SocketAddr, Arc<Mutex<HttpServerState>>)> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    let routes = Arc::new(routes);
    let state = Arc::new(Mutex::new(HttpServerState::default()));
    let server_state = Arc::clone(&state);

    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let routes = Arc::clone(&routes);
            let state = Arc::clone(&server_state);
            tokio::spawn(handle_http_connection(stream, routes, state));
        }
    });

    Ok((addr, state))
}

async fn handle_http_connection(
    mut stream: TcpStream,
    routes: Arc<HashMap<String, HttpRoute>>,
    state: Arc<Mutex<HttpServerState>>,
) {
    let Ok(req) = read_request(&mut stream).await else {
        return;
    };
    {
        let mut guard = state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *guard.hits.entry(req.target.clone()).or_insert(0) += 1;
        let hdrs = req
            .headers
            .iter()
            .map(|(k, v)| (k.clone(), String::from_utf8_lossy(v).into_owned()))
            .collect();
        guard
            .headers
            .entry(req.target.clone())
            .or_default()
            .push(hdrs);
    }

    let path_only = req.target.split('?').next().unwrap_or(&req.target);
    let Some(route) = routes.get(&req.target).or_else(|| routes.get(path_only)) else {
        let _ = stream
            .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            .await;
        return;
    };
    if let Some(on_hit) = &route.on_hit {
        on_hit.notify_waiters();
    }
    if route.forbid_sensitive && has_sensitive_header(&req) {
        let _ = stream
            .write_all(
                b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            )
            .await;
        return;
    }
    if let Some(hold) = &route.hold_until {
        hold.notified().await;
    }
    let encoding = route
        .content_encoding
        .map_or_else(String::new, |enc| format!("Content-Encoding: {enc}\r\n"));
    let location = route
        .location
        .as_deref()
        .map_or_else(String::new, |loc| format!("Location: {loc}\r\n"));
    let head = format!(
        "HTTP/1.1 {} {}\r\nContent-Type: {}\r\n{}{}Content-Length: {}\r\nConnection: close\r\n\r\n",
        route.status,
        route.reason,
        route.content_type,
        encoding,
        location,
        route.body.len(),
    );
    if stream.write_all(head.as_bytes()).await.is_ok() {
        let _ = stream.write_all(&route.body).await;
    }
}

fn has_sensitive_header(req: &ReceivedRequest) -> bool {
    req.headers.iter().any(|(name, value)| {
        let text = String::from_utf8_lossy(value);
        name.eq_ignore_ascii_case("cookie")
            || name.eq_ignore_ascii_case("authorization")
            || name.eq_ignore_ascii_case("proxy-authorization")
            || text.contains("[REDACTED]")
    })
}

async fn get_via_proxy(
    proxy: &mut ProxyHandle,
    upstream: SocketAddr,
    path: &str,
    extra_headers: &[(&str, &str)],
) -> TestResult<Exchange> {
    let mut client = TcpStream::connect(proxy.local_addr()).await?;
    let mut request = format!(
        "GET http://{upstream}{path} HTTP/1.1\r\nHost: {upstream}\r\nConnection: close\r\n"
    );
    for (name, value) in extra_headers {
        request.push_str(name);
        request.push_str(": ");
        request.push_str(value);
        request.push_str("\r\n");
    }
    request.push_str("\r\n");
    client.write_all(request.as_bytes()).await?;
    let mut response = Vec::new();
    let _ = timeout(TEST_TIMEOUT, client.read_to_end(&mut response)).await?;
    let exchange = next_record(proxy).await?;
    let _ = settled(&exchange).await?;
    if let Outcome::Response(resp) = exchange.outcome() {
        let _ = wait_for_body_end(resp.body()).await?;
    }
    Ok(exchange)
}

async fn wait_for_body_store(store: &BodyStore, exchange: &Exchange) -> TestResult<()> {
    let poll = async {
        loop {
            if store
                .body(exchange.id(), http_inspector_exchange::BodySide::Response)
                .is_some_and(|stored| stored.is_complete())
            {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    timeout(TEST_TIMEOUT, poll).await?;
    Ok(())
}

/// `(path, cookie, authorization)` recorded for each HTTPS request.
type TlsHits = Arc<Mutex<Vec<(String, Option<String>, Option<String>)>>>;

#[derive(Clone)]
enum TlsPolicy {
    RequireBoth {
        cookie: &'static str,
        authorization: &'static str,
    },
    RequireCookie(&'static str),
    ForbidCredentials,
}

#[derive(Clone)]
struct TlsRoute {
    policy: TlsPolicy,
    status: u16,
    reason: &'static str,
    location: Option<String>,
    body: Vec<u8>,
}

impl TlsRoute {
    fn ok(policy: TlsPolicy, body: Vec<u8>) -> Self {
        Self {
            policy,
            status: 200,
            reason: "OK",
            location: None,
            body,
        }
    }

    fn redirect(policy: TlsPolicy, location: String) -> Self {
        Self {
            policy,
            status: 302,
            reason: "Found",
            location: Some(location),
            body: Vec::new(),
        }
    }
}

async fn spawn_tls_server(
    acceptor: TlsAcceptor,
    routes: HashMap<String, TlsRoute>,
) -> TestResult<(u16, TlsHits)> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let hits = serve_tls_listener(listener, acceptor, routes);
    Ok((port, hits))
}

fn serve_tls_listener(
    listener: TcpListener,
    acceptor: TlsAcceptor,
    routes: HashMap<String, TlsRoute>,
) -> TlsHits {
    let routes = Arc::new(routes);
    let hits: TlsHits = Arc::default();
    let server_hits = Arc::clone(&hits);
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let acceptor = acceptor.clone();
            let routes = Arc::clone(&routes);
            let hits = Arc::clone(&server_hits);
            tokio::spawn(handle_tls_connection(stream, acceptor, routes, hits));
        }
    });
    hits
}

async fn handle_tls_connection(
    stream: TcpStream,
    acceptor: TlsAcceptor,
    routes: Arc<HashMap<String, TlsRoute>>,
    hits: TlsHits,
) {
    let Ok(mut tls) = acceptor.accept(stream).await else {
        return;
    };
    let Ok(head) = read_headers(&mut tls).await else {
        return;
    };
    let text = String::from_utf8_lossy(&head).into_owned();
    let target = text
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .unwrap_or("/")
        .to_owned();
    let find = |name: &str| {
        text.lines().find_map(|line| {
            let (key, value) = line.split_once(':')?;
            key.eq_ignore_ascii_case(name)
                .then(|| value.trim().to_owned())
        })
    };
    let (cookie, authorization) = (find("cookie"), find("authorization"));
    hits.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .push((target.clone(), cookie.clone(), authorization.clone()));

    let path_only = target.split('?').next().unwrap_or(&target);
    let Some(route) = routes.get(&target).or_else(|| routes.get(path_only)) else {
        let _ = tls
            .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            .await;
        let _ = tls.shutdown().await;
        return;
    };

    let allowed = match route.policy {
        TlsPolicy::RequireBoth {
            cookie: expected_cookie,
            authorization: expected_auth,
        } => {
            cookie.as_deref() == Some(expected_cookie)
                && authorization.as_deref() == Some(expected_auth)
        }
        TlsPolicy::RequireCookie(expected) => cookie.as_deref() == Some(expected),
        TlsPolicy::ForbidCredentials => cookie.is_none() && authorization.is_none(),
    };
    let response = if allowed {
        let location = route
            .location
            .as_deref()
            .map_or_else(String::new, |loc| format!("Location: {loc}\r\n"));
        let mut out = format!(
            "HTTP/1.1 {} {}\r\nContent-Type: application/octet-stream\r\n{}Content-Length: {}\r\nConnection: close\r\n\r\n",
            route.status,
            route.reason,
            location,
            route.body.len()
        )
        .into_bytes();
        out.extend_from_slice(&route.body);
        out
    } else if matches!(route.policy, TlsPolicy::ForbidCredentials) {
        b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec()
    } else {
        b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec()
    };
    let _ = tls.write_all(&response).await;
    let _ = tls.shutdown().await;
}

fn captured_https_mpd(session: SessionId, url: &str, body: &[u8]) -> TestResult<Exchange> {
    Ok(ExchangeBuilder::inspected_https(Method::GET, url)?
        .session(session)
        .header(COOKIE, HeaderValue::from_static("captured=never-sent"))
        .header(
            AUTHORIZATION,
            HeaderValue::from_static("Bearer captured-never-sent"),
        )
        .respond(
            ResponseFixture::new(StatusCode::OK)
                .header(
                    HeaderName::from_static("content-type"),
                    HeaderValue::from_static("application/dash+xml"),
                )
                .body(body.to_vec(), BodyLifecycle::Complete),
        )?)
}

fn captured_http_mpd(session: SessionId, url: &str, body: &[u8]) -> TestResult<Exchange> {
    Ok(ExchangeBuilder::http(Method::GET, url)?
        .session(session)
        .respond(
            ResponseFixture::new(StatusCode::OK)
                .header(
                    HeaderName::from_static("content-type"),
                    HeaderValue::from_static("application/dash+xml"),
                )
                .body(body.to_vec(), BodyLifecycle::Complete),
        )?)
}

async fn run_dash_job(
    config: DashDownloadConfig,
    credentials: Option<ManualCredentials>,
    use_manual: bool,
) -> TestResult<DashDownloadOutcome> {
    let handle = if use_manual {
        start_dash_download_with_manual(config, credentials, || {})
            .map_err(|error| format!("{error:?}"))?
    } else {
        start_dash_download(config, || {})?
    };
    Ok(tokio::task::spawn_blocking(move || handle.wait()).await?)
}

fn fmp4_routes_for_capture(fixtures: &MediaFixtures) -> TestResult<HashMap<String, HttpRoute>> {
    let mut routes = HashMap::new();
    for (name, bytes) in &fixtures.fmp4_files {
        let mut route = if name == "chunk-stream0-00001.m4s" {
            let mut r = HttpRoute::ok("video/mp4", gzip_bytes(bytes)?);
            r.content_encoding = Some("gzip");
            r
        } else {
            let is_mpd = Path::new(name)
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("mpd"));
            HttpRoute::ok(
                if is_mpd {
                    "application/dash+xml"
                } else {
                    "video/mp4"
                },
                bytes.clone(),
            )
        };
        if name != "demo.mpd" && name != "init-stream0.m4s" && name != "chunk-stream0-00001.m4s" {
            route.forbid_sensitive = true;
        }
        routes.insert(format!("/vod/{name}"), route);
    }
    Ok(routes)
}

fn negative_cache_records(session: SessionId, upstream: SocketAddr) -> TestResult<Vec<Exchange>> {
    let other_session = SessionId::next();
    let bad_403 = ExchangeBuilder::http(
        Method::GET,
        format!("http://{upstream}/vod/chunk-stream0-00002.m4s"),
    )?
    .session(session)
    .respond(
        ResponseFixture::new(StatusCode::FORBIDDEN).body(b"nope".to_vec(), BodyLifecycle::Complete),
    )?;
    let bad_206 = ExchangeBuilder::http(
        Method::GET,
        format!("http://{upstream}/vod/init-stream1.m4s"),
    )?
    .session(session)
    .respond(
        ResponseFixture::new(StatusCode::PARTIAL_CONTENT)
            .body(b"partial".to_vec(), BodyLifecycle::Complete),
    )?;
    let bad_incomplete = ExchangeBuilder::http(
        Method::GET,
        format!("http://{upstream}/vod/chunk-stream1-00001.m4s"),
    )?
    .session(session)
    .in_flight()?;
    let bad_other_session = ExchangeBuilder::http(
        Method::GET,
        format!("http://{upstream}/vod/chunk-stream1-00002.m4s"),
    )?
    .session(other_session)
    .respond(
        ResponseFixture::new(StatusCode::OK).body(b"wrong".to_vec(), BodyLifecycle::Complete),
    )?;
    Ok(vec![bad_403, bad_206, bad_incomplete, bad_other_session])
}

fn assert_capture_reuse_and_clean_headers(state: &Arc<Mutex<HttpServerState>>) {
    let guard = state
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    assert_eq!(guard.hits.get("/vod/init-stream0.m4s"), Some(&1));
    assert_eq!(guard.hits.get("/vod/chunk-stream0-00001.m4s"), Some(&1));
    for (path, requests) in &guard.headers {
        if matches!(
            path.as_str(),
            "/vod/demo.mpd" | "/vod/init-stream0.m4s" | "/vod/chunk-stream0-00001.m4s"
        ) {
            continue;
        }
        for headers in requests {
            for (name, _) in headers {
                assert!(
                    !name.eq_ignore_ascii_case("cookie")
                        && !name.eq_ignore_ascii_case("authorization")
                        && !name.eq_ignore_ascii_case("referer")
                        && !name.eq_ignore_ascii_case("user-agent"),
                    "unexpected header {name} on {path}"
                );
            }
        }
    }
}

async fn assert_unique_second_download(
    plan: DashDownloadPlan,
    out_dir: &Path,
    first_path: &Path,
    proxy_addr: SocketAddr,
    storage: &Storage,
) -> TestResult<()> {
    let second = app_dash::start_download_with_manual(
        plan,
        out_dir.to_path_buf(),
        Some(proxy_addr),
        storage,
        Arc::new(|| {}),
        app_dash::ManualAuth {
            displayed_origin: String::new(),
            cookie: "   ".to_owned(),
            authorization: String::new(),
        },
    )
    .map_err(|e| format!("{e:?}"))?;
    let DashDownloadOutcome::Completed(second_summary) =
        tokio::task::spawn_blocking(move || second.wait()).await?
    else {
        return Err("expected second Completed".into());
    };
    assert_ne!(first_path, second_summary.path.as_path());
    assert_eq!(dir_entry_count(out_dir)?, 2);
    Ok(())
}

#[tokio::test]
async fn downloads_static_fmp4_dash_with_capture_reuse_and_no_captured_auth() -> TestResult {
    let fixtures = media_fixtures()?;
    let (upstream, state) = spawn_http_server(fmp4_routes_for_capture(fixtures)?).await?;
    let store_dir = TempDir::new()?;
    let store = BodyStore::open(store_dir.path())?;
    let mut proxy = ProxyHandle::start(ProxyConfig::loopback(0).with_body_store(store.clone()))?;

    let headers = [
        ("Cookie", "captured_cookie=secret"),
        ("Authorization", "Bearer captured-token"),
        ("Referer", "http://player.example/watch"),
        ("User-Agent", "SyntheticBrowser/1.0"),
    ];
    let mpd = get_via_proxy(&mut proxy, upstream, "/vod/demo.mpd", &headers).await?;
    let init_v = get_via_proxy(&mut proxy, upstream, "/vod/init-stream0.m4s", &headers).await?;
    let seg_v1 = get_via_proxy(
        &mut proxy,
        upstream,
        "/vod/chunk-stream0-00001.m4s",
        &headers,
    )
    .await?;
    for rec in [&mpd, &init_v, &seg_v1] {
        wait_for_body_store(&store, rec).await?;
    }

    let mut records = vec![mpd.clone(), init_v, seg_v1];
    records.extend(negative_cache_records(mpd.session(), upstream)?);

    let storage = Storage::unavailable();
    assert!(app_dash::is_dash_manifest_record(&mpd));
    let inspected = app_dash::inspect_captured(&mpd, &storage)?;
    let plan = app_dash::build_plan(&inspected, inspected.default_selection, &records, &storage)?;
    assert_eq!(plan.cached_count, 2);
    assert!(plan.missing_count > 0);
    assert_eq!(app_dash::manual_origin(&plan), None);
    let store_inspected = inspect_dash_session(&mpd, Some(&store))?;
    assert_eq!(
        build_download_plan(
            &store_inspected,
            store_inspected.default_selection,
            &records,
            Some(&store),
        )?
        .cached_count,
        2
    );

    let out_dir = TempDir::new()?;
    let proxy_addr = proxy.local_addr();
    let plan_for_second = plan.clone();
    let download = app_dash::start_download(
        plan,
        out_dir.path().to_path_buf(),
        Some(proxy_addr),
        &storage,
        Arc::new(|| {}),
    )?;
    let DashDownloadOutcome::Completed(summary) =
        tokio::task::spawn_blocking(move || download.wait()).await?
    else {
        return Err("expected Completed from app_dash::start_download".into());
    };
    assert_eq!(summary.reused_segments, 2);
    assert_eq!(
        summary.reused_segments + summary.downloaded_segments,
        summary.total_segments
    );
    assert_eq!(dir_entry_count(out_dir.path())?, 1);
    let streams = verify_mp4_streams(&summary.path)?;
    assert!(streams.iter().any(|(t, c)| t == "video" && c == "h264"));
    assert!(streams.iter().any(|(t, c)| t == "audio" && c == "aac"));
    assert_capture_reuse_and_clean_headers(&state);
    assert_unique_second_download(
        plan_for_second,
        out_dir.path(),
        &summary.path,
        proxy_addr,
        &storage,
    )
    .await?;
    proxy.stop()?;
    Ok(())
}

#[tokio::test]
async fn downloads_video_only_selection_without_audio() -> TestResult {
    let fixtures = media_fixtures()?;
    let mut routes = HashMap::new();
    for (name, bytes) in &fixtures.fmp4_files {
        routes.insert(
            format!("/vod/{name}"),
            HttpRoute::ok("video/mp4", bytes.clone()),
        );
    }
    let (upstream, _) = spawn_http_server(routes).await?;
    let mpd_bytes = fixtures
        .fmp4_files
        .get("demo.mpd")
        .ok_or("missing demo.mpd fixture")?;
    let session = SessionId::next();
    let mpd = captured_http_mpd(
        session,
        &format!("http://{upstream}/vod/demo.mpd"),
        mpd_bytes,
    )?;
    let inspected = inspect_dash_session(&mpd, None)?;
    let primary = inspected.default_selection.primary;
    let plan = build_download_plan(
        &inspected,
        DashSelection {
            primary,
            audio: None,
        },
        &[mpd],
        None,
    )?;

    let out_dir = TempDir::new()?;
    let config = DashDownloadConfig::new(plan, out_dir.path().to_path_buf(), None);
    let DashDownloadOutcome::Completed(summary) = run_dash_job(config, None, false).await? else {
        return Err("expected video-only Completed".into());
    };
    let streams = verify_mp4_streams(&summary.path)?;
    assert_eq!(streams.len(), 1);
    assert_eq!(streams.first().map(|(t, _)| t.as_str()), Some("video"));
    Ok(())
}

fn build_ts_and_hybrid_mpd(fixtures: &MediaFixtures) -> (HashMap<String, HttpRoute>, String) {
    let mut routes = HashMap::new();
    for (idx, bytes) in fixtures.muxed_ts.iter().enumerate() {
        routes.insert(
            format!("/ts/muxed-{idx}.ts"),
            HttpRoute::ok("video/mp2t", bytes.clone()),
        );
    }
    for (idx, bytes) in fixtures.video_ts.iter().enumerate() {
        routes.insert(
            format!("/ts/video-{idx}.ts"),
            HttpRoute::ok("video/mp2t", bytes.clone()),
        );
    }
    let mut audio_chunks: Vec<String> = Vec::new();
    for (name, bytes) in &fixtures.fmp4_files {
        if name.contains("stream1") {
            routes.insert(
                format!("/ts/{name}"),
                HttpRoute::ok("audio/mp4", bytes.clone()),
            );
            if name.starts_with("chunk-stream1-") {
                audio_chunks.push(name.clone());
            }
        }
    }
    audio_chunks.sort();

    let muxed_urls =
        segment_url_tags((0..fixtures.muxed_ts.len()).map(|i| format!("muxed-{i}.ts")));
    let video_urls =
        segment_url_tags((0..fixtures.video_ts.len()).map(|i| format!("video-{i}.ts")));
    let audio_urls = segment_url_tags(audio_chunks);
    let mpd = format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<MPD type="static" mediaPresentationDuration="PT4S">
  <Period id="0">
    <AdaptationSet mimeType="video/mp2t">
      <Representation id="muxed" bandwidth="500000" codecs="avc1.64000c,mp4a.40.2">
        <SegmentList duration="1">{muxed_urls}</SegmentList>
      </Representation>
    </AdaptationSet>
    <AdaptationSet contentType="video" mimeType="video/mp2t">
      <Representation id="vts" bandwidth="400000" codecs="avc1.64000c">
        <SegmentList duration="1">{video_urls}</SegmentList>
      </Representation>
    </AdaptationSet>
    <AdaptationSet contentType="audio" mimeType="audio/mp4">
      <Representation id="afmp4" bandwidth="64000" codecs="mp4a.40.2">
        <SegmentList duration="1">
          <Initialization sourceURL="init-stream1.m4s" />
          {audio_urls}
        </SegmentList>
      </Representation>
    </AdaptationSet>
  </Period>
</MPD>"#
    );
    (routes, mpd)
}

#[tokio::test]
async fn downloads_muxed_ts_preserving_audio_and_ts_video_with_separate_fmp4_audio() -> TestResult {
    let fixtures = media_fixtures()?;
    let (routes, mpd_xml) = build_ts_and_hybrid_mpd(fixtures);
    let (upstream, _) = spawn_http_server(routes).await?;

    let session = SessionId::next();
    let mpd = captured_http_mpd(
        session,
        &format!("http://{upstream}/ts/stream.mpd"),
        mpd_xml.as_bytes(),
    )?;
    let inspected = inspect_dash_session(&mpd, None)?;
    let find_rep = |id: &str| -> TestResult<usize> {
        inspected
            .manifest
            .representations
            .iter()
            .position(|r| r.id == id)
            .ok_or_else(|| format!("missing representation {id}").into())
    };
    let (muxed_idx, vts_idx, audio_idx) =
        (find_rep("muxed")?, find_rep("vts")?, find_rep("afmp4")?);
    let records = std::slice::from_ref(&mpd);

    assert!(matches!(
        build_download_plan(
            &inspected,
            DashSelection {
                primary: muxed_idx,
                audio: Some(audio_idx),
            },
            records,
            None,
        ),
        Err(DashSelectionError::AudioWithMuxed)
    ));

    for selection in [
        DashSelection {
            primary: muxed_idx,
            audio: None,
        },
        DashSelection {
            primary: vts_idx,
            audio: Some(audio_idx),
        },
    ] {
        let plan = build_download_plan(&inspected, selection, records, None)?;
        let out = TempDir::new()?;
        let DashDownloadOutcome::Completed(summary) = run_dash_job(
            DashDownloadConfig::new(plan, out.path().to_path_buf(), None),
            None,
            false,
        )
        .await?
        else {
            return Err(format!("expected Completed for {selection:?}").into());
        };
        let streams = verify_mp4_streams(&summary.path)?;
        assert!(streams.iter().any(|(t, c)| t == "video" && c == "h264"));
        assert!(streams.iter().any(|(t, c)| t == "audio" && c == "aac"));
    }
    Ok(())
}

#[tokio::test]
async fn downloads_single_file_segment_base_video_and_audio() -> TestResult {
    let fixtures = media_fixtures()?;
    let mut routes = HashMap::new();
    routes.insert(
        "/sb/video-single.mp4".to_owned(),
        HttpRoute::ok("video/mp4", fixtures.single_video_mp4.clone()),
    );
    routes.insert(
        "/sb/audio-single.mp4".to_owned(),
        HttpRoute::ok("audio/mp4", fixtures.single_audio_mp4.clone()),
    );
    let (upstream, state) = spawn_http_server(routes).await?;

    let mpd_xml = r#"<?xml version="1.0" encoding="utf-8"?>
<MPD type="static" mediaPresentationDuration="PT2S">
  <Period id="0">
    <AdaptationSet contentType="video" mimeType="video/mp4">
      <Representation id="v-single" bandwidth="500000" width="160" height="90" codecs="avc1.64000c">
        <BaseURL>video-single.mp4</BaseURL>
        <SegmentBase indexRange="700-799">
          <Initialization range="0-699" />
        </SegmentBase>
      </Representation>
    </AdaptationSet>
    <AdaptationSet contentType="audio" mimeType="audio/mp4">
      <Representation id="a-single" bandwidth="64000" codecs="mp4a.40.2">
        <BaseURL>audio-single.mp4</BaseURL>
        <SegmentBase indexRange="600-699">
          <Initialization range="0-599" />
        </SegmentBase>
      </Representation>
    </AdaptationSet>
  </Period>
</MPD>"#;

    let session = SessionId::next();
    let mpd = captured_http_mpd(
        session,
        &format!("http://{upstream}/sb/on-demand.mpd"),
        mpd_xml.as_bytes(),
    )?;
    let inspected = inspect_dash_session(&mpd, None)?;
    let plan = build_download_plan(&inspected, inspected.default_selection, &[mpd], None)?;
    assert_eq!(plan.primary.segments.len(), 1);
    assert_eq!(
        plan.primary.segments.first().map(|s| s.role),
        Some(DashSegmentRole::Whole)
    );
    assert_eq!(
        plan.audio
            .as_ref()
            .and_then(|a| a.segments.first())
            .map(|s| s.role),
        Some(DashSegmentRole::Whole)
    );

    let out_dir = TempDir::new()?;
    let DashDownloadOutcome::Completed(summary) = run_dash_job(
        DashDownloadConfig::new(plan, out_dir.path().to_path_buf(), None),
        None,
        false,
    )
    .await?
    else {
        return Err("expected single-file SegmentBase Completed".into());
    };
    assert_eq!(summary.total_segments, 2);
    assert_eq!(summary.downloaded_segments, 2);
    assert_eq!(dir_entry_count(out_dir.path())?, 1);

    let streams = verify_mp4_streams(&summary.path)?;
    assert!(streams.iter().any(|(t, c)| t == "video" && c == "h264"));
    assert!(streams.iter().any(|(t, c)| t == "audio" && c == "aac"));

    let guard = state
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    assert_eq!(guard.hits.get("/sb/video-single.mp4"), Some(&1));
    assert_eq!(guard.hits.get("/sb/audio-single.mp4"), Some(&1));
    Ok(())
}

struct GatedHttpsSetup {
    primary_origin: String,
    cdn_port: u16,
    video_chunk_count: usize,
    audio_chunk_count: usize,
    primary_hits: TlsHits,
    cdn_hits: TlsHits,
    plan: DashDownloadPlan,
}

fn build_gated_mpd(video_chunks: &[String], audio_chunks: &[String], cdn_port: u16) -> String {
    let video_urls = segment_url_tags(
        video_chunks
            .iter()
            .map(|n| format!("{n}?{SYNTHETIC_SIGNED_QUERY}")),
    );
    let audio_urls = segment_url_tags(
        audio_chunks
            .iter()
            .map(|n| format!("https://localhost:{cdn_port}/cdn/{n}")),
    );
    format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<MPD type="static" mediaPresentationDuration="PT2S">
  <Period id="0">
    <AdaptationSet contentType="video" mimeType="video/mp4">
      <Representation id="v" bandwidth="500000" width="160" height="90">
        <SegmentList duration="1">
          <Initialization sourceURL="init-stream0.m4s?{SYNTHETIC_SIGNED_QUERY}" />
          {video_urls}
        </SegmentList>
      </Representation>
    </AdaptationSet>
    <AdaptationSet contentType="audio" mimeType="audio/mp4">
      <Representation id="a" bandwidth="64000">
        <SegmentList duration="1">
          <Initialization sourceURL="https://localhost:{cdn_port}/cdn/init-stream1.m4s" />
          {audio_urls}
        </SegmentList>
      </Representation>
    </AdaptationSet>
  </Period>
</MPD>"#
    )
}

async fn setup_gated_https_fixture(acceptor: TlsAcceptor) -> TestResult<GatedHttpsSetup> {
    let fixtures = media_fixtures()?;
    let (mut primary_routes, mut cdn_routes) = (HashMap::new(), HashMap::new());
    let (mut video_chunks, mut audio_chunks) = (Vec::new(), Vec::new());
    let both_policy = TlsPolicy::RequireBoth {
        cookie: SYNTHETIC_COOKIE,
        authorization: SYNTHETIC_AUTHORIZATION,
    };
    for (name, bytes) in &fixtures.fmp4_files {
        if name.contains("stream0") {
            primary_routes.insert(
                format!("/vod/{name}"),
                TlsRoute::ok(both_policy.clone(), bytes.clone()),
            );
            if name.starts_with("chunk-") {
                video_chunks.push(name.clone());
            }
        } else if name.contains("stream1") {
            cdn_routes.insert(
                format!("/cdn/{name}"),
                TlsRoute::ok(TlsPolicy::ForbidCredentials, bytes.clone()),
            );
            if name.starts_with("chunk-") {
                audio_chunks.push(name.clone());
            }
        }
    }
    video_chunks.sort();
    audio_chunks.sort();
    let (primary_port, primary_hits) = spawn_tls_server(acceptor.clone(), primary_routes).await?;
    let (cdn_port, cdn_hits) = spawn_tls_server(acceptor, cdn_routes).await?;
    let mpd_xml = build_gated_mpd(&video_chunks, &audio_chunks, cdn_port);
    let primary_origin = format!("https://localhost:{primary_port}");
    let mpd = captured_https_mpd(
        SessionId::next(),
        &format!("{primary_origin}/vod/demo.mpd?{SYNTHETIC_SIGNED_QUERY}"),
        mpd_xml.as_bytes(),
    )?;
    let inspected = inspect_dash_session(&mpd, None)?;
    let plan = build_download_plan(&inspected, inspected.default_selection, &[mpd], None)?;
    assert_no_secrets("DashSessionPlan", &format!("{inspected:?}"))?;
    assert_no_secrets("DashDownloadPlan", &format!("{plan:?}"))?;
    Ok(GatedHttpsSetup {
        primary_origin,
        cdn_port,
        video_chunk_count: video_chunks.len(),
        audio_chunk_count: audio_chunks.len(),
        primary_hits,
        cdn_hits,
        plan,
    })
}

async fn assert_rejected_manual_attempts(
    setup: &GatedHttpsSetup,
    work: &Path,
    root_path: &Path,
) -> TestResult<()> {
    for (label, cookie, auth, use_manual) in [
        ("default", "", "", false),
        ("cookie-only", SYNTHETIC_COOKIE, "", true),
        ("auth-only", "", SYNTHETIC_AUTHORIZATION, true),
    ] {
        let creds = if use_manual {
            ManualCredentials::for_url_origin(
                Some(&setup.plan.manifest_url),
                &setup.primary_origin,
                cookie,
                auth,
            )?
        } else {
            None
        };
        let dir = work.join(label);
        std::fs::create_dir(&dir)?;
        let cfg = DashDownloadConfig::new(setup.plan.clone(), dir.clone(), None)
            .with_additional_upstream_root(Some(root_path.to_path_buf()));
        let outcome = run_dash_job(cfg, creds, use_manual).await?;
        assert!(matches!(
            outcome,
            DashDownloadOutcome::Failed(DashDownloadError::HttpStatus { status: 403, .. })
        ));
        assert_no_secrets(label, &format!("{outcome:?}"))?;
        assert_eq!(dir_entry_count(&dir)?, 0);
    }
    let cdn_origin = format!("https://localhost:{}", setup.cdn_port);
    let wrong_url = HlsUrl::parse_absolute(&format!("{cdn_origin}/vod/x.mpd"))?;
    let wrong_creds = ManualCredentials::for_url_origin(
        Some(&wrong_url),
        &cdn_origin,
        SYNTHETIC_COOKIE,
        SYNTHETIC_AUTHORIZATION,
    )?;
    let wrong_cfg = DashDownloadConfig::new(setup.plan.clone(), work.join("wrong"), None)
        .with_additional_upstream_root(Some(root_path.to_path_buf()));
    assert!(matches!(
        start_dash_download_with_manual(wrong_cfg, wrong_creds, || {}),
        Err(DashStartError::Credentials(
            ManualCredentialsError::OriginMismatch
        ))
    ));
    Ok(())
}

#[tokio::test]
async fn manual_credentials_unlock_https_mpd_origin_and_exclude_cross_origin_segments() -> TestResult
{
    let (acceptor, root_pem) = loopback_tls_acceptor()?;
    let work = TempDir::new()?;
    let root_path = work.path().join("upstream-root.pem");
    std::fs::write(&root_path, root_pem)?;

    let setup = setup_gated_https_fixture(acceptor).await?;
    assert_eq!(
        setup.plan.manual_credentials_origin().as_deref(),
        Some(setup.primary_origin.as_str())
    );
    assert_rejected_manual_attempts(&setup, work.path(), &root_path).await?;

    setup
        .primary_hits
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clear();
    setup
        .cdn_hits
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clear();
    let both = ManualCredentials::for_url_origin(
        Some(&setup.plan.manifest_url),
        &setup.primary_origin,
        SYNTHETIC_COOKIE,
        SYNTHETIC_AUTHORIZATION,
    )?;
    assert_no_secrets("ManualCredentials", &format!("{both:?}"))?;
    let dir = work.path().join("both");
    std::fs::create_dir(&dir)?;
    let cfg = DashDownloadConfig::new(setup.plan.clone(), dir.clone(), None)
        .with_additional_upstream_root(Some(root_path));
    assert_no_secrets("DashDownloadConfig", &format!("{cfg:?}"))?;
    let DashDownloadOutcome::Completed(summary) = run_dash_job(cfg, both, true).await? else {
        return Err("expected Completed with manual credentials".into());
    };
    assert_eq!(dir_entry_count(&dir)?, 1);
    let streams = verify_mp4_streams(&summary.path)?;
    assert!(streams.iter().any(|(t, c)| t == "video" && c == "h264"));
    assert!(streams.iter().any(|(t, c)| t == "audio" && c == "aac"));

    let p_hits = setup
        .primary_hits
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    assert_eq!(p_hits.len(), 1 + setup.video_chunk_count);
    assert!(p_hits.iter().all(|(_, c, a)| {
        c.as_deref() == Some(SYNTHETIC_COOKIE) && a.as_deref() == Some(SYNTHETIC_AUTHORIZATION)
    }));
    let c_hits = setup
        .cdn_hits
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    assert_eq!(c_hits.len(), 1 + setup.audio_chunk_count);
    assert!(c_hits.iter().all(|(_, c, a)| c.is_none() && a.is_none()));
    Ok(())
}

struct RedirectServers {
    origin_a: String,
    hits_a: TlsHits,
    hits_b: TlsHits,
    http_state: Arc<Mutex<HttpServerState>>,
}

fn redirect_routes_for_origin_a(
    port_b: u16,
    http_port: u16,
    ts0: Vec<u8>,
    ts3: Vec<u8>,
) -> HashMap<String, TlsRoute> {
    let cookie = TlsPolicy::RequireCookie(SYNTHETIC_COOKIE);
    HashMap::from([
        (
            "/same-origin.ts".to_owned(),
            TlsRoute::redirect(cookie.clone(), "/same-origin-final.ts".to_owned()),
        ),
        (
            "/same-origin-final.ts".to_owned(),
            TlsRoute::ok(cookie.clone(), ts0),
        ),
        (
            "/to-cross.ts".to_owned(),
            TlsRoute::redirect(
                cookie.clone(),
                format!("https://localhost:{port_b}/cross.ts"),
            ),
        ),
        (
            "/to-http.ts".to_owned(),
            TlsRoute::redirect(
                cookie.clone(),
                format!("http://127.0.0.1:{http_port}/downgraded.ts"),
            ),
        ),
        (
            "/to-bounce.ts".to_owned(),
            TlsRoute::redirect(cookie, format!("https://localhost:{port_b}/bounce")),
        ),
        (
            "/after-bounce.ts".to_owned(),
            TlsRoute::ok(TlsPolicy::ForbidCredentials, ts3),
        ),
    ])
}

async fn setup_redirect_servers(acceptor: TlsAcceptor) -> TestResult<RedirectServers> {
    let ts = &media_fixtures()?.muxed_ts;
    let [ts0, ts1, ts2, ts3, ..] = ts.as_slice() else {
        return Err("expected 4 muxed TS fixture segments".into());
    };
    let mut downgrade = HttpRoute::ok("video/mp2t", ts2.clone());
    downgrade.forbid_sensitive = true;
    let (http_addr, http_state) =
        spawn_http_server(HashMap::from([("/downgraded.ts".to_owned(), downgrade)])).await?;

    let listener_a = TcpListener::bind("127.0.0.1:0").await?;
    let port_a = listener_a.local_addr()?.port();
    let routes_b = HashMap::from([
        (
            "/cross.ts".to_owned(),
            TlsRoute::ok(TlsPolicy::ForbidCredentials, ts1.clone()),
        ),
        (
            "/bounce".to_owned(),
            TlsRoute::redirect(
                TlsPolicy::ForbidCredentials,
                format!("https://localhost:{port_a}/after-bounce.ts"),
            ),
        ),
    ]);
    let (port_b, hits_b) = spawn_tls_server(acceptor.clone(), routes_b).await?;
    let routes_a = redirect_routes_for_origin_a(port_b, http_addr.port(), ts0.clone(), ts3.clone());
    let hits_a = serve_tls_listener(listener_a, acceptor, routes_a);
    Ok(RedirectServers {
        origin_a: format!("https://localhost:{port_a}"),
        hits_a,
        hits_b,
        http_state,
    })
}

#[tokio::test]
async fn manual_credentials_redirect_policy_strips_on_cross_origin_downgrade_and_bounce()
-> TestResult {
    let (acceptor, root_pem) = loopback_tls_acceptor()?;
    let work = TempDir::new()?;
    let root_path = work.path().join("upstream-root.pem");
    std::fs::write(&root_path, root_pem)?;

    let servers = setup_redirect_servers(acceptor).await?;
    let mpd_xml = r#"<?xml version="1.0" encoding="utf-8"?>
<MPD type="static" mediaPresentationDuration="PT4S">
  <Period id="0">
    <AdaptationSet mimeType="video/mp2t">
      <Representation id="r" bandwidth="500000" codecs="avc1.64000c,mp4a.40.2">
        <SegmentList duration="1">
          <SegmentURL media="same-origin.ts" />
          <SegmentURL media="to-cross.ts" />
          <SegmentURL media="to-http.ts" />
          <SegmentURL media="to-bounce.ts" />
        </SegmentList>
      </Representation>
    </AdaptationSet>
  </Period>
</MPD>"#;

    let session = SessionId::next();
    let mpd = captured_https_mpd(
        session,
        &format!("{}/demo.mpd", servers.origin_a),
        mpd_xml.as_bytes(),
    )?;
    let inspected = inspect_dash_session(&mpd, None)?;
    let plan = build_download_plan(&inspected, inspected.default_selection, &[mpd], None)?;
    let creds = ManualCredentials::for_url_origin(
        Some(&plan.manifest_url),
        &servers.origin_a,
        SYNTHETIC_COOKIE,
        "",
    )?;

    let out_dir = work.path().join("out");
    std::fs::create_dir(&out_dir)?;
    let config =
        DashDownloadConfig::new(plan, out_dir, None).with_additional_upstream_root(Some(root_path));
    let DashDownloadOutcome::Completed(summary) = run_dash_job(config, creds, true).await? else {
        return Err("expected redirect policy download Completed".into());
    };
    let streams = verify_mp4_streams(&summary.path)?;
    assert!(streams.iter().any(|(t, _)| t == "video"));

    let a_hits = servers
        .hits_a
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    assert!(a_hits.iter().any(|(p, c, a)| {
        p == "/same-origin-final.ts" && c.as_deref() == Some(SYNTHETIC_COOKIE) && a.is_none()
    }));
    assert!(
        a_hits
            .iter()
            .any(|(p, c, a)| p == "/after-bounce.ts" && c.is_none() && a.is_none())
    );
    let b_hits = servers
        .hits_b
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    assert_eq!(b_hits.len(), 2);
    assert!(b_hits.iter().all(|(_, c, a)| c.is_none() && a.is_none()));
    assert_eq!(
        servers
            .http_state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .hits
            .get("/downgraded.ts"),
        Some(&1)
    );
    Ok(())
}

#[tokio::test]
async fn rejects_malicious_playlist_payload_without_fetching_embedded_urls() -> TestResult {
    let fixtures = media_fixtures()?;
    let (trap_addr, trap_state) = spawn_http_server(HashMap::from([(
        "/pwned".to_owned(),
        HttpRoute::ok("application/octet-stream", b"secret".to_vec()),
    )]))
    .await?;
    let malicious_m3u8 = format!(
        "#EXTM3U\n#EXT-X-TARGETDURATION:1\n#EXTINF:1,\nhttp://{trap_addr}/pwned\n#EXT-X-ENDLIST\n"
    )
    .into_bytes();

    let routes = fixtures
        .fmp4_files
        .iter()
        .map(|(name, bytes)| {
            let body = if name == "chunk-stream0-00001.m4s" {
                malicious_m3u8.clone()
            } else {
                bytes.clone()
            };
            (format!("/bad/{name}"), HttpRoute::ok("video/mp4", body))
        })
        .collect();
    let (upstream, _) = spawn_http_server(routes).await?;
    let mpd_bytes = fixtures
        .fmp4_files
        .get("demo.mpd")
        .ok_or("missing demo.mpd")?;
    let mpd = captured_http_mpd(
        SessionId::next(),
        &format!("http://{upstream}/bad/demo.mpd"),
        mpd_bytes,
    )?;
    let inspected = inspect_dash_session(&mpd, None)?;
    let plan = build_download_plan(&inspected, inspected.default_selection, &[mpd], None)?;

    let out_dir = TempDir::new()?;
    let outcome = run_dash_job(
        DashDownloadConfig::new(plan, out_dir.path().to_path_buf(), None),
        None,
        false,
    )
    .await?;
    assert!(matches!(
        outcome,
        DashDownloadOutcome::Failed(DashDownloadError::InvalidMedia {
            resource: DashResource {
                track: DashTrackKind::Video,
                role: DashSegmentRole::Media(0),
            }
        })
    ));
    assert_eq!(dir_entry_count(out_dir.path())?, 0);
    assert!(
        trap_state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .hits
            .is_empty(),
        "ffmpeg must never fetch URLs embedded in segment bytes"
    );
    Ok(())
}

#[tokio::test]
async fn rejects_truncated_cached_init_without_leaving_files() -> TestResult {
    let fixtures = media_fixtures()?;
    let routes = fixtures
        .fmp4_files
        .iter()
        .map(|(name, bytes)| {
            (
                format!("/trunc/{name}"),
                HttpRoute::ok("video/mp4", bytes.clone()),
            )
        })
        .collect();
    let (upstream, _) = spawn_http_server(routes).await?;
    let mpd_bytes = fixtures
        .fmp4_files
        .get("demo.mpd")
        .ok_or("missing demo.mpd")?;
    let session = SessionId::next();
    let mpd = captured_http_mpd(
        session,
        &format!("http://{upstream}/trunc/demo.mpd"),
        mpd_bytes,
    )?;
    let truncated_init = ExchangeBuilder::http(
        Method::GET,
        format!("http://{upstream}/trunc/init-stream0.m4s"),
    )?
    .session(session)
    .respond(
        ResponseFixture::new(StatusCode::OK)
            .body(b"\0\0\0\x20ftypiso5".to_vec(), BodyLifecycle::Complete),
    )?;
    let inspected = inspect_dash_session(&mpd, None)?;
    let plan = build_download_plan(
        &inspected,
        inspected.default_selection,
        &[mpd, truncated_init],
        None,
    )?;
    let out_dir = TempDir::new()?;
    let outcome = run_dash_job(
        DashDownloadConfig::new(plan, out_dir.path().to_path_buf(), None),
        None,
        false,
    )
    .await?;
    assert!(matches!(
        outcome,
        DashDownloadOutcome::Failed(DashDownloadError::InvalidMedia {
            resource: DashResource {
                track: DashTrackKind::Video,
                role: DashSegmentRole::Init,
            }
        })
    ));
    assert_eq!(dir_entry_count(out_dir.path())?, 0);
    Ok(())
}

#[tokio::test]
async fn fails_whole_job_on_audio_404_without_leaking_url_or_leaving_files() -> TestResult {
    let fixtures = media_fixtures()?;
    let mut routes = HashMap::new();
    for (name, bytes) in &fixtures.fmp4_files {
        let route = if name == "chunk-stream1-00001.m4s" {
            HttpRoute::status(404, "Not Found")
        } else {
            HttpRoute::ok("video/mp4", bytes.clone())
        };
        routes.insert(format!("/missing/{name}"), route);
    }
    let (upstream, _) = spawn_http_server(routes).await?;
    let mpd_bytes = fixtures
        .fmp4_files
        .get("demo.mpd")
        .ok_or("missing demo.mpd")?;
    let session = SessionId::next();
    let mpd = captured_http_mpd(
        session,
        &format!("http://{upstream}/missing/demo.mpd?{SYNTHETIC_SIGNED_QUERY}"),
        mpd_bytes,
    )?;
    let inspected = inspect_dash_session(&mpd, None)?;
    let plan = build_download_plan(&inspected, inspected.default_selection, &[mpd], None)?;
    let out_dir = TempDir::new()?;
    let outcome = run_dash_job(
        DashDownloadConfig::new(plan, out_dir.path().to_path_buf(), None),
        None,
        false,
    )
    .await?;
    assert!(matches!(
        outcome,
        DashDownloadOutcome::Failed(DashDownloadError::HttpStatus {
            resource: DashResource {
                track: DashTrackKind::Audio,
                role: DashSegmentRole::Media(0),
            },
            status: 404,
        })
    ));
    assert_no_secrets("404 outcome", &format!("{outcome:?}"))?;
    assert_eq!(dir_entry_count(out_dir.path())?, 0);
    Ok(())
}

#[tokio::test]
async fn cancellation_and_drop_clean_up_temp_files_without_publishing_output() -> TestResult {
    let fixtures = media_fixtures()?;
    let hit = Arc::new(Notify::new());
    let hold = Arc::new(Notify::new());

    let mut routes = HashMap::new();
    for (name, bytes) in &fixtures.fmp4_files {
        let mut route = HttpRoute::ok("video/mp4", bytes.clone());
        if name == "chunk-stream0-00001.m4s" {
            route.on_hit = Some(Arc::clone(&hit));
            route.hold_until = Some(Arc::clone(&hold));
        }
        routes.insert(format!("/slow/{name}"), route);
    }
    let (upstream, _) = spawn_http_server(routes).await?;
    let mpd_bytes = fixtures
        .fmp4_files
        .get("demo.mpd")
        .ok_or("missing demo.mpd")?;
    let session = SessionId::next();
    let mpd = captured_http_mpd(
        session,
        &format!("http://{upstream}/slow/demo.mpd"),
        mpd_bytes,
    )?;
    let inspected = inspect_dash_session(&mpd, None)?;
    let plan = build_download_plan(&inspected, inspected.default_selection, &[mpd], None)?;

    let out_cancel = TempDir::new()?;
    let handle = start_dash_download(
        DashDownloadConfig::new(plan.clone(), out_cancel.path().to_path_buf(), None),
        || {},
    )?;
    timeout(TEST_TIMEOUT, hit.notified()).await?;
    handle.cancel();
    hold.notify_waiters();
    let outcome = tokio::task::spawn_blocking(move || handle.wait()).await?;
    assert_eq!(outcome, DashDownloadOutcome::Cancelled);
    assert_eq!(dir_entry_count(out_cancel.path())?, 0);

    let out_drop = TempDir::new()?;
    let handle = start_dash_download(
        DashDownloadConfig::new(plan, out_drop.path().to_path_buf(), None),
        || {},
    )?;
    timeout(TEST_TIMEOUT, hit.notified()).await?;
    drop(handle);
    hold.notify_waiters();

    let clean = async {
        loop {
            if dir_entry_count(out_drop.path()).unwrap_or(1) == 0 {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    timeout(TEST_TIMEOUT, clean).await?;
    assert_eq!(dir_entry_count(out_drop.path())?, 0);
    Ok(())
}

#[tokio::test]
async fn cancelling_single_file_cached_download_during_assembling_skips_muxing() -> TestResult {
    let fixtures = media_fixtures()?;
    let mpd_xml = br#"<?xml version="1.0" encoding="utf-8"?>
<MPD type="static" mediaPresentationDuration="PT2S">
  <Period id="0">
    <AdaptationSet contentType="video" mimeType="video/mp4">
      <Representation id="v-single" bandwidth="500000" width="160" height="90" codecs="avc1.64000c">
        <BaseURL>video-single.mp4</BaseURL>
        <SegmentBase indexRange="700-799">
          <Initialization range="0-699" />
        </SegmentBase>
      </Representation>
    </AdaptationSet>
  </Period>
</MPD>"#;
    let store_dir = TempDir::new()?;
    let store = BodyStore::open(store_dir.path())?;
    let session = SessionId::next();
    let mpd = captured_http_mpd(session, "http://cdn.test/sb/demo.mpd", mpd_xml)?;
    let media = ExchangeBuilder::http(Method::GET, "http://cdn.test/sb/video-single.mp4")?
        .session(session)
        .respond(
            ResponseFixture::new(StatusCode::OK)
                .body(fixtures.single_video_mp4.clone(), BodyLifecycle::Complete),
        )?;
    let mut recorder = BodyRecorder::new(store.clone(), media.id().value(), BodySide::Response);
    recorder.observe(&fixtures.single_video_mp4);
    recorder.end(BodyLifecycle::Complete);
    wait_for_body_store(&store, &media).await?;

    let inspected = inspect_dash_session(&mpd, Some(&store))?;
    let plan = build_download_plan(
        &inspected,
        inspected.default_selection,
        &[mpd, media],
        Some(&store),
    )?;
    assert_eq!(plan.cached_count, 1);
    assert_eq!(plan.missing_count, 0);

    for poll in [true, false] {
        // Pause in Assembling to cancel, then hold Finished open for the UI poll.
        let (notify_tx, notify_rx) = std::sync::mpsc::channel();
        let (resume_tx, resume_rx) = std::sync::mpsc::channel();
        let resume_rx = Mutex::new(resume_rx);
        let out_dir = TempDir::new()?;
        let handle = start_dash_download(
            DashDownloadConfig::new(
                plan.clone(),
                out_dir.path().to_path_buf(),
                Some(store.clone()),
            ),
            move || {
                let _ = notify_tx.send(());
                let _ = resume_rx
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .recv_timeout(TEST_TIMEOUT);
            },
        )?;

        notify_rx.recv_timeout(TEST_TIMEOUT)?;
        assert_eq!(handle.progress().phase, DashDownloadPhase::Assembling);
        handle.cancel();
        resume_tx.send(())?;
        if poll {
            notify_rx.recv_timeout(TEST_TIMEOUT)?;
            assert_eq!(handle.progress().phase, DashDownloadPhase::Finished);
            assert_eq!(handle.try_finish(), Some(DashDownloadOutcome::Cancelled));
            resume_tx.send(())?;
        } else {
            // Let the final callback return immediately. The notification must
            // already be available when the blocking caller gets its result.
            resume_tx.send(())?;
            let outcome = tokio::task::spawn_blocking(move || handle.wait()).await?;
            assert_eq!(outcome, DashDownloadOutcome::Cancelled);
            notify_rx.try_recv()?;
        }
        drop(resume_tx);
        assert_eq!(
            notify_rx.recv_timeout(TEST_TIMEOUT),
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected)
        );
        assert_eq!(dir_entry_count(out_dir.path())?, 0);
    }
    Ok(())
}

#[test]
fn rejects_empty_track_missing_init_and_invalid_manifest_records() -> TestResult {
    let manifest_url = HlsUrl::parse_absolute("http://cdn.test/vod/demo.mpd")?;
    let empty_plan = DashDownloadPlan {
        source_record_id: RecordId::next(),
        manifest_url: manifest_url.clone(),
        primary: DashTrackPlan {
            kind: DashTrackKind::Video,
            representation: 0,
            representation_id: "v0".to_owned(),
            container: DashContainer::Fmp4,
            segments: Vec::new(),
            cached_count: 0,
            missing_count: 0,
        },
        audio: None,
        suggested_file_name: "demo.mp4".to_owned(),
        cached_count: 0,
        missing_count: 0,
    };
    let out = TempDir::new()?;
    assert!(matches!(
        start_dash_download(
            DashDownloadConfig::new(empty_plan, out.path().to_path_buf(), None),
            || {}
        ),
        Err(DashDownloadError::EmptyTrack(DashTrackKind::Video))
    ));

    let no_init_plan = DashDownloadPlan {
        source_record_id: RecordId::next(),
        manifest_url,
        primary: DashTrackPlan {
            kind: DashTrackKind::Video,
            representation: 0,
            representation_id: "v0".to_owned(),
            container: DashContainer::Fmp4,
            segments: vec![DashSegmentPlan {
                role: DashSegmentRole::Media(0),
                url: HlsUrl::parse_absolute("http://cdn.test/vod/seg1.m4s")?,
                duration_ms: Some(1000),
                source: DashSegmentSource::Fetch,
            }],
            cached_count: 0,
            missing_count: 1,
        },
        audio: None,
        suggested_file_name: "demo.mp4".to_owned(),
        cached_count: 0,
        missing_count: 1,
    };
    assert!(matches!(
        start_dash_download(
            DashDownloadConfig::new(no_init_plan, out.path().to_path_buf(), None),
            || {}
        ),
        Err(DashDownloadError::MissingInit(DashTrackKind::Video))
    ));

    let incomplete =
        ExchangeBuilder::http(Method::GET, "http://cdn.test/vod/demo.mpd")?.in_flight()?;
    assert!(!is_dash_manifest_record(&incomplete));
    assert!(matches!(
        inspect_dash_session(&incomplete, None),
        Err(DashInspectError::IncompleteManifest)
    ));
    let not_found = ExchangeBuilder::http(Method::GET, "http://cdn.test/vod/demo.mpd")?.respond(
        ResponseFixture::new(StatusCode::NOT_FOUND).body(Vec::new(), BodyLifecycle::Complete),
    )?;
    assert!(!is_dash_manifest_record(&not_found));
    assert!(matches!(
        inspect_dash_session(&not_found, None),
        Err(DashInspectError::IncompleteManifest)
    ));

    let _: Option<TestError> = None;
    Ok(())
}
