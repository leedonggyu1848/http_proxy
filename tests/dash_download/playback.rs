//! Playback through a real session and its body store. Use the DASH suite's
//! generated muxed TS fixture for both protocols so the saved streams can be
//! fully decoded, including after the manifest has left the request table.

#[path = "playback/files.rs"]
mod files;

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use http_inspector_app::media::{Job, MediaManager, Status};
use http_inspector_app::session::Session;
use http_inspector_app::settings::{DownloadMode, MediaSettings};
use http_inspector_app::storage::Storage;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;
use tokio::time::timeout;

use super::{
    HttpRoute, TEST_TIMEOUT, TestResult, build_ts_and_hybrid_mpd, media_fixtures,
    spawn_http_server, verify_mp4_streams,
};

struct Player {
    session: Session,
    storage: Storage,
    manager: MediaManager,
    upstream: SocketAddr,
}

#[expect(
    clippy::future_not_send,
    reason = "the desktop session stays on the current tokio::test thread"
)]
impl Player {
    fn start(upstream: SocketAddr, root: &std::path::Path, mode: DownloadMode) -> Self {
        let storage = Storage::at(root, 32, 0);
        let mut session = Session::detached(2);
        session.start_proxy(&storage);
        let policy = MediaSettings {
            directory: root.join("output"),
            min_duration_secs: 0,
            mode,
            ..MediaSettings::default()
        };
        let mut player = Self {
            session,
            storage,
            manager: MediaManager::new(policy),
            upstream,
        };
        player.frame();
        player
    }

    fn frame(&mut self) {
        let events = self.session.poll();
        self.manager.capture(
            &self.session,
            events.arrived,
            &self.storage,
            Arc::new(|| {}),
        );
        self.manager.poll();
    }

    async fn play(&mut self, resource: &str) -> TestResult {
        let proxy = self
            .session
            .capture()
            .proxy_addr()
            .ok_or("proxy not started")?;
        let mut client = TcpStream::connect(proxy).await?;
        let origin = self.upstream;
        let request = format!(
            "GET http://{origin}/{resource} HTTP/1.1\r\nHost: {origin}\r\nConnection: close\r\nUser-Agent: Chrome/131.0\r\nCookie: session=synthetic\r\nAuthorization: Bearer synthetic\r\n\r\n"
        );
        client.write_all(request.as_bytes()).await?;
        let mut response = Vec::new();
        timeout(TEST_TIMEOUT, client.read_to_end(&mut response)).await??;
        assert!(response.starts_with(b"HTTP/1.1 200"));
        self.frame();
        Ok(())
    }

    async fn wait(&mut self, ready: impl Fn(&Job) -> bool) -> TestResult {
        timeout(TEST_TIMEOUT, async {
            loop {
                self.frame();
                if self
                    .manager
                    .jobs()
                    .iter()
                    .any(|job| ready(job) || !job.status().active())
                {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await?;
        Ok(())
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Scenario {
    Full,
    Playback,
    Live,
}

#[expect(
    clippy::future_not_send,
    reason = "the desktop session stays on the current tokio::test thread"
)]
async fn save_playback(hls: bool, scenario: Scenario) -> TestResult {
    let fixtures = media_fixtures()?;
    let (mut routes, mpd) = build_ts_and_hybrid_mpd(fixtures);
    let live = scenario == Scenario::Live;
    let full = scenario == Scenario::Full;
    let (name, mime, body) = if hls {
        let mut playlist = String::from("#EXTM3U\n#EXT-X-TARGETDURATION:1\n");
        for i in 0..fixtures.muxed_ts.len() {
            use std::fmt::Write as _;
            writeln!(playlist, "#EXTINF:1,\nmuxed-{i}.ts")?;
        }
        if !live {
            playlist.push_str("#EXT-X-ENDLIST\n");
        }
        ("show.m3u8", "application/vnd.apple.mpegurl", playlist)
    } else {
        let xml = if live {
            mpd.replace("type=\"static\"", "type=\"dynamic\"")
        } else {
            mpd
        };
        ("show.mpd", "application/dash+xml", xml)
    };
    routes.insert(
        format!("/ts/{name}"),
        HttpRoute::ok(mime, body.into_bytes()),
    );
    let (upstream, server) = spawn_http_server(routes).await?;
    let root = tempfile::tempdir()?;
    let mode = if scenario == Scenario::Playback {
        DownloadMode::Playback
    } else {
        DownloadMode::Full
    };
    let mut player = Player::start(upstream, root.path(), mode);
    player.play(&format!("ts/{name}?sig=hidden")).await?;
    player.play("ts/muxed-0.ts").await?;
    player.play("ts/muxed-1.ts").await?;
    if !full {
        player.wait(|job| job.status() == Status::Recording).await?;
        let job = player.manager.jobs().first().ok_or("no recording")?;
        assert_eq!(job.status(), Status::Recording);
        assert_eq!(job.live, live);
        player.manager.stop(job.id);
    }
    player.wait(|job| !job.status().active()).await?;
    player.session.stop_proxy();
    check_saved(&player.manager, hls, full)?;
    let expected = if full { fixtures.muxed_ts.len() } else { 2 };
    let guard = server
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    check_requests(&guard, expected)
}

fn check_saved(manager: &MediaManager, hls: bool, full: bool) -> TestResult {
    assert_eq!(manager.jobs().len(), 1);
    let job = manager.jobs().first().ok_or("no automatic job")?;
    assert_eq!(
        job.status(),
        if full {
            Status::Completed
        } else {
            Status::Partial
        }
    );
    assert!(job.automatic);
    assert_eq!(job.is_hls(), hls);
    assert_eq!(job.reused(), 2);
    let path = job.path().ok_or("missing output file")?;
    assert!(!path.to_string_lossy().contains("hidden"));
    let streams = verify_mp4_streams(path)?;
    for kind in ["audio", "video"] {
        assert!(streams.iter().any(|(stream, _)| stream == kind));
    }
    Ok(())
}

fn check_requests(server: &super::HttpServerState, expected: usize) -> TestResult {
    assert_eq!(server.hits.len(), 1 + expected);
    for i in 0..expected {
        let url = format!("/ts/muxed-{i}.ts");
        assert_eq!(server.hits.get(&url), Some(&1));
        if i >= 2 {
            let headers = server.headers.get(&url).ok_or("no headers")?;
            assert!(
                !headers
                    .iter()
                    .flatten()
                    .any(|(key, _)| matches!(key.as_str(), "authorization" | "cookie"))
            );
        }
    }
    Ok(())
}

#[tokio::test]
async fn full_vod_reuses_the_played_prefix_and_fetches_only_the_remainder() -> TestResult {
    save_playback(true, Scenario::Full).await?;
    save_playback(false, Scenario::Full).await
}

#[tokio::test]
async fn stopping_playback_saves_a_decodable_partial_file_without_requests() -> TestResult {
    save_playback(true, Scenario::Playback).await?;
    save_playback(false, Scenario::Playback).await
}

#[tokio::test]
async fn live_never_fetches_even_in_full_mode() -> TestResult {
    save_playback(true, Scenario::Live).await?;
    save_playback(false, Scenario::Live).await
}

#[tokio::test]
async fn playback_waits_for_separate_audio_even_when_video_finishes_first() -> TestResult {
    let fixtures = media_fixtures()?;
    let mut routes = super::fmp4_routes_for_capture(fixtures)?;
    for route in routes.values_mut() {
        route.forbid_sensitive = false;
    }
    let mut chunks: Vec<_> = fixtures
        .fmp4_files
        .keys()
        .filter(|name| name.starts_with("chunk-"))
        .collect();
    chunks.sort();
    let (upstream, server) = spawn_http_server(routes).await?;
    let root = tempfile::tempdir()?;
    let mut player = Player::start(upstream, root.path(), DownloadMode::Playback);
    for name in ["demo.mpd", "init-stream0.m4s", "init-stream1.m4s"]
        .into_iter()
        .chain(chunks.iter().map(|s| s.as_str()))
    {
        player.play(&format!("vod/{name}")).await?;
    }
    player.wait(|job| !job.status().active()).await?;
    player.session.stop_proxy();
    let job = player.manager.jobs().first().ok_or("no automatic job")?;
    assert_eq!(job.status(), Status::Completed);
    assert_eq!(job.reused(), chunks.len() + 2);
    let streams = verify_mp4_streams(job.path().ok_or("missing output")?)?;
    assert!(streams.iter().any(|(stream, _)| stream == "audio"));
    assert!(streams.iter().any(|(stream, _)| stream == "video"));
    let server = server
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    assert_eq!(server.hits.values().sum::<usize>(), chunks.len() + 3);
    Ok(())
}

#[tokio::test]
async fn proxy_stop_flushes_a_rolling_hls_recording_with_its_init_section() -> TestResult {
    let fixtures = media_fixtures()?;
    let mut routes = super::fmp4_routes_for_capture(fixtures)?;
    for route in routes.values_mut() {
        route.forbid_sensitive = false;
    }
    let header = "#EXTM3U\n#EXT-X-TARGETDURATION:1\n#EXT-X-MAP:URI=\"init-stream0.m4s\"";
    for sequence in 1..=2 {
        let playlist = format!(
            "{header}\n#EXT-X-MEDIA-SEQUENCE:{sequence}\n#EXTINF:1,\nchunk-stream0-{sequence:05}.m4s\n"
        );
        routes.insert(
            format!("/vod/news.m3u8?sig={sequence}"),
            HttpRoute::ok("application/vnd.apple.mpegurl", playlist.into_bytes()),
        );
    }
    let (upstream, server) = spawn_http_server(routes).await?;
    let root = tempfile::tempdir()?;
    let mut player = Player::start(upstream, root.path(), DownloadMode::Full);
    let output = root.path().join("output");
    std::fs::create_dir_all(&output)?;
    let old = output.join("news.mp4");
    std::fs::write(&old, b"previous")?;
    for path in [
        "vod/news.m3u8?sig=1",
        "vod/init-stream0.m4s",
        "vod/chunk-stream0-00001.m4s",
        "vod/news.m3u8?sig=2",
        "vod/chunk-stream0-00002.m4s",
    ] {
        player.play(path).await?;
    }
    player.wait(|job| job.status() == Status::Recording).await?;
    player.session.stop_proxy();
    player.wait(|job| !job.status().active()).await?;
    let job = player.manager.jobs().first().ok_or("no live job")?;
    assert!(job.live);
    assert_eq!(job.status(), Status::Partial);
    assert_eq!(job.reused(), 3);
    let path = job.path().ok_or("missing recording")?;
    assert_eq!(std::fs::read(&old)?, b"previous");
    assert_ne!(*path, old);
    let streams = verify_mp4_streams(path)?;
    assert!(streams.iter().any(|(kind, _)| kind == "video"));
    let server = server
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    assert_eq!(server.hits.values().sum::<usize>(), 5);
    Ok(())
}

fn video_digest(path: &std::path::Path) -> TestResult<Vec<u8>> {
    let hash = std::process::Command::new("ffmpeg")
        .args(["-nostdin", "-v", "error", "-i"])
        .arg(path)
        .args(["-map", "0:v:0", "-threads", "1", "-f", "hash", "-"])
        .output()?;
    if !hash.status.success() || hash.stdout.is_empty() {
        return Err(format!(
            "could not hash frames: {}",
            String::from_utf8_lossy(&hash.stderr)
        )
        .into());
    }
    Ok(hash.stdout)
}

#[tokio::test]
async fn unbounded_dash_live_preserves_frame_order_without_fetching_missing_history() -> TestResult
{
    let mpd = r#"<MPD type="dynamic">
      <Period>
        <AdaptationSet mimeType="video/mp2t">
          <Representation id="muxed" bandwidth="500000" codecs="avc1.64000c,mp4a.40.2">
            <SegmentTemplate duration="1" startNumber="1" media="muxed-$Number%05d$.ts"/>
          </Representation>
        </AdaptationSet>
      </Period>
    </MPD>"#;
    let mut routes = std::collections::HashMap::from([(
        "/ts/live.mpd".to_owned(),
        HttpRoute::ok("application/dash+xml", mpd.as_bytes().to_vec()),
    )]);
    let mut reference = Vec::new();
    for (index, bytes) in media_fixtures()?.muxed_ts.iter().take(2).enumerate() {
        reference.extend_from_slice(bytes);
        routes.insert(
            format!("/ts/muxed-{:05}.ts", 9001 + index),
            HttpRoute::ok("video/mp2t", bytes.clone()),
        );
    }
    let (upstream, server) = spawn_http_server(routes).await?;
    let root = tempfile::tempdir()?;
    let mut player = Player::start(upstream, root.path(), DownloadMode::Full);
    for path in ["ts/live.mpd", "ts/muxed-09002.ts", "ts/muxed-09001.ts"] {
        player.play(path).await?;
    }
    player
        .wait(|job| job.status() == Status::Recording && job.completed() >= 2)
        .await?;
    let job = player.manager.jobs().first().ok_or("no live job")?;
    assert!(job.live);
    player.manager.stop(job.id);
    player.wait(|job| !job.status().active()).await?;
    player.session.stop_proxy();
    check_saved(&player.manager, false, false)?;
    let original = root.path().join("original.ts");
    std::fs::write(&original, reference)?;
    let saved = player
        .manager
        .jobs()
        .first()
        .and_then(Job::path)
        .ok_or("missing recording")?;
    assert_eq!(video_digest(saved)?, video_digest(&original)?);
    let server = server
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    assert_eq!(server.hits.values().sum::<usize>(), 3);
    Ok(())
}

#[tokio::test]
async fn live_flushes_retained_segments_when_the_body_store_fills() -> TestResult {
    let (mut routes, mpd) = build_ts_and_hybrid_mpd(media_fixtures()?);
    routes.insert(
        "/ts/live.mpd".into(),
        HttpRoute::ok(
            "application/dash+xml",
            mpd.replace("type=\"static\"", "type=\"dynamic\"")
                .into_bytes(),
        ),
    );
    let (upstream, server) = spawn_http_server(routes).await?;
    let root = tempfile::tempdir()?;
    let mut player = Player::start(upstream, root.path(), DownloadMode::Full);
    for path in ["ts/live.mpd", "ts/muxed-0.ts", "ts/muxed-1.ts"] {
        player.play(path).await?;
    }
    player.wait(|job| job.status() == Status::Recording).await?;
    player.storage.set_limit_mib(0);
    player.play("ts/muxed-2.ts").await?;
    player.wait(|job| !job.status().active()).await?;
    assert!(player.storage.status().is_some_and(|s| s.limit_reached));
    player.session.stop_proxy();
    check_saved(&player.manager, false, false)?;
    let server = server
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    assert_eq!(server.hits.values().sum::<usize>(), 4);
    Ok(())
}
