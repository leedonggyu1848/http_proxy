//! Real proxy traffic for selected file types, with and without stream assembly.

use std::collections::HashMap;
use std::fs;

use http_inspector_app::settings::DownloadFormat as Format;

use super::super::gzip_bytes;
use super::*;

const HTML: &[u8] = b"<!doctype html><img src='/unselected.png'>";
const JPEG: &[u8] = &[0x5a; 160 * 1024];
const ASSETS: [&str; 5] = [
    "photo?signature=secret",
    "page.html",
    "unselected.png",
    "actually-png.jpg",
    "manual.epub",
];

fn assets() -> TestResult<HashMap<String, HttpRoute>> {
    let mut page = HttpRoute::ok("text/html; charset=UTF-8", gzip_bytes(HTML)?);
    page.content_encoding = Some("gzip");
    Ok(HashMap::from([
        ("/page.html".into(), page),
        (
            "/photo".into(),
            HttpRoute::ok("image/jpeg", JPEG.to_owned()),
        ),
        (
            "/unselected.png".into(),
            HttpRoute::ok("image/png", vec![1]),
        ),
        (
            "/actually-png.jpg".into(),
            HttpRoute::ok("image/png", vec![2]),
        ),
        (
            "/manual.epub".into(),
            HttpRoute::ok("application/epub+zip", vec![3]),
        ),
    ]))
}

#[expect(
    clippy::future_not_send,
    reason = "the GUI session lives on the test thread"
)]
async fn wait_for_downloads(player: &mut Player, count: usize) -> TestResult {
    timeout(TEST_TIMEOUT, async {
        loop {
            player.frame();
            let jobs = player.manager.jobs();
            if jobs.len() >= count && jobs.iter().all(|job| !job.status.active()) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await?;
    player.session.stop_proxy();
    player.frame();
    player.manager.shutdown();
    assert_eq!(player.manager.jobs().len(), count);
    for job in player.manager.jobs() {
        assert_eq!(
            job.status,
            Status::Completed,
            "failed {} {:?}",
            job.name,
            job.file_error
        );
        assert!(job.automatic);
        assert!(!job.name.contains("secret"));
    }
    Ok(())
}

fn assert_file(manager: &MediaManager, label: &str, expected: &[u8]) -> TestResult {
    let job = manager
        .jobs()
        .iter()
        .find(|job| job.file_format.as_deref() == Some(label))
        .ok_or("missing file")?;
    let contents = fs::read(job.path.as_ref().ok_or("missing path")?)?;
    assert_eq!(job.bytes, u64::try_from(expected.len())?);
    assert!(contents == expected, "wrong decoded bytes for {label}");
    Ok(())
}

#[tokio::test]
async fn files_only_save_selected_decoded_responses_without_refetching() -> TestResult {
    let (upstream, server) = spawn_http_server(assets()?).await?;
    let root = tempfile::tempdir()?;
    let mut player = Player::start(upstream, root.path(), DownloadMode::Playback);
    let policy = MediaSettings {
        formats: [Format::Jpeg, Format::Html].into(),
        extra_extensions: vec![".EPUB".into()],
        min_duration_secs: 600,
        min_segments: 20,
        ..player.manager.settings().clone()
    };
    player.manager.configure(policy);
    for asset in ASSETS {
        player.play(asset).await?;
    }
    wait_for_downloads(&mut player, 3).await?;
    assert_file(&player.manager, "JPEG", JPEG)?;
    assert_file(&player.manager, "HTML", HTML)?;
    assert_file(&player.manager, "EPUB", &[3])?;
    assert_eq!(fs::read_dir(root.path().join("output"))?.count(), 3);
    let guard = server
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    assert_eq!(guard.hits.len(), ASSETS.len());
    assert!(guard.hits.values().all(|hits| *hits == 1));
    drop(guard);
    Ok(())
}

#[tokio::test]
async fn dash_and_raw_segments_and_checked_page_assets_are_saved_together() -> TestResult {
    let fixtures = media_fixtures()?;
    let (mut routes, mpd) = build_ts_and_hybrid_mpd(fixtures);
    routes.extend(assets()?);
    routes.insert(
        "/ts/show.mpd".into(),
        HttpRoute::ok("application/dash+xml", mpd.into_bytes()),
    );
    let (upstream, server) = spawn_http_server(routes).await?;
    let root = tempfile::tempdir()?;
    let mut player = Player::start(upstream, root.path(), DownloadMode::Full);
    player.manager.configure(MediaSettings {
        formats: [Format::Dash, Format::Jpeg, Format::Html, Format::Ts].into(),
        ..player.manager.settings().clone()
    });
    for path in [
        "ts/show.mpd",
        "ts/muxed-0.ts",
        "page.html",
        "photo",
        "ts/muxed-1.ts",
    ] {
        player.play(path).await?;
    }
    wait_for_downloads(&mut player, 5).await?;
    assert_file(&player.manager, "JPEG", JPEG)?;
    assert_file(&player.manager, "HTML", HTML)?;
    let mut raw = player
        .manager
        .jobs()
        .iter()
        .filter(|job| job.file_format.as_deref() == Some("TS"));
    for expected in fixtures.muxed_ts.iter().take(2) {
        let job = raw.next().ok_or("missing segment")?;
        assert!(fs::read(job.path.as_ref().ok_or("missing segment file")?)? == *expected);
    }
    let movie = player
        .manager
        .jobs()
        .iter()
        .find(|job| job.file_format.is_none())
        .ok_or("no assembled movie")?;
    assert!(!movie.hls);
    assert_eq!(movie.reused, 2);
    let streams = verify_mp4_streams(movie.path.as_ref().ok_or("missing MP4")?)?;
    for kind in ["audio", "video"] {
        assert!(streams.iter().any(|(stream, _)| stream == kind));
    }
    let guard = server
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    assert_eq!(guard.hits.len(), 3 + fixtures.muxed_ts.len());
    assert!(guard.hits.values().all(|hits| *hits == 1));
    drop(guard);
    Ok(())
}
