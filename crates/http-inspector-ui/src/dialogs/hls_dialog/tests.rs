use http::{HeaderName, HeaderValue, Method, StatusCode};
use http_inspector_app::exchange::{BodyLifecycle, ExchangeBuilder, ResponseFixture, SessionId};
use http_inspector_app::hls::{
    HlsDownloadError, HlsDownloadSummary, MediaDownloadPlan, VariantMediaState,
};

use super::segments::segments_summary_text;
use super::*;

const CHROME_UA: &str = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

fn fixture_exchange(
    session: SessionId,
    url: &str,
    ua: &str,
    content_type: &str,
    body: &[u8],
) -> Result<Exchange, Box<dyn std::error::Error>> {
    let builder = if url.starts_with("https://") {
        ExchangeBuilder::inspected_https(Method::GET, url)?
    } else {
        ExchangeBuilder::http(Method::GET, url)?
    }
    .session(session)
    .header(
        HeaderName::from_static("user-agent"),
        HeaderValue::from_str(ua)?,
    );
    let resp = ResponseFixture::new(StatusCode::OK)
        .header(
            HeaderName::from_static("content-type"),
            HeaderValue::from_str(content_type)?,
        )
        .body(body.to_vec(), BodyLifecycle::Complete);
    Ok(builder.respond(resp)?)
}

fn make_dialog_with_plan(
    records: &[Exchange],
    playlist: &Exchange,
) -> Result<HlsDialog, Box<dyn std::error::Error>> {
    let plan = hls::inspect_captured(playlist, records, &Storage::unavailable())?;
    let default_variant = plan.default_variant;
    Ok(HlsDialog {
        source_record_id: Some(playlist.id()),
        inspecting: None,
        plan: Some(plan),
        inspect_error: None,
        selected_variant: default_variant,
        download: Download::Idle,
        manual: ManualInput::default(),
    })
}

fn run_frame(ctx: &egui::Context, dialog: &mut HlsDialog) {
    let save = SaveControls::new();
    for lang in [Language::English, Language::Korean] {
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            let _ = dialog.show(ui.ctx(), true, &save, lang, &MediaManager::default());
        });
        out.textures_delta.clear();
    }
}

#[test]
fn renders_blocked_ready_failed_and_cancelled_states_without_panicking()
-> Result<(), Box<dyn std::error::Error>> {
    let session = SessionId::next();
    let master = fixture_exchange(
        session,
        "http://cdn.test/live/master.m3u8",
        CHROME_UA,
        "application/vnd.apple.mpegurl",
        b"#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=2000000,RESOLUTION=1280x720\n720p/index.m3u8\n",
    )?;
    let media = fixture_exchange(
        session,
        "http://cdn.test/live/720p/index.m3u8",
        CHROME_UA,
        "application/vnd.apple.mpegurl",
        b"#EXTM3U\n#EXTINF:4.0,\nseg0.ts\n#EXTINF:4.0,\nseg1.ts\n#EXT-X-ENDLIST\n",
    )?;
    let seg0 = fixture_exchange(
        session,
        "http://cdn.test/live/720p/seg0.ts",
        CHROME_UA,
        "video/mp2t",
        b"TS0",
    )?;

    let ctx = egui::Context::default();

    let mut blocked = make_dialog_with_plan(&[master.clone(), media.clone()], &master)?;
    assert!(
        !blocked
            .selected_entry()
            .is_some_and(HlsVariantEntry::can_download)
    );
    run_frame(&ctx, &mut blocked);

    let mut ready = make_dialog_with_plan(&[master.clone(), media, seg0], &master)?;
    assert!(
        ready
            .selected_entry()
            .is_some_and(HlsVariantEntry::can_download)
    );
    run_frame(&ctx, &mut ready);

    ready.download = Download::Finished(FinishedDownload {
        selection: 0,
        outcome: Some(HlsDownloadOutcome::Failed(HlsDownloadError::HttpStatus {
            segment_index: 1,
            segment_number: 2,
            segment_name: "seg1.ts".to_owned(),
            segment_url: "http://cdn.test/live/720p/seg1.ts".to_owned(),
            status: 403,
            reason: "Forbidden".to_owned(),
        })),
        statuses: vec![
            SegmentStatus::Cached,
            SegmentStatus::Failed {
                status: Some(403),
                message: "HTTP 403 Forbidden".to_owned(),
            },
        ],
    });
    run_frame(&ctx, &mut ready);

    ready.download = Download::Finished(FinishedDownload {
        selection: 0,
        outcome: Some(HlsDownloadOutcome::Cancelled),
        statuses: vec![SegmentStatus::Cached, SegmentStatus::Cancelled],
    });
    run_frame(&ctx, &mut ready);

    ready.download = Download::Finished(FinishedDownload {
        selection: 0,
        outcome: Some(HlsDownloadOutcome::Completed(HlsDownloadSummary {
            path: PathBuf::from("/tmp/master-720p.mp4"),
            total_bytes: 12_345,
            total_segments: 2,
            reused_segments: 1,
            downloaded_segments: 1,
        })),
        statuses: vec![SegmentStatus::Cached, SegmentStatus::Done],
    });
    run_frame(&ctx, &mut ready);
    Ok(())
}

#[test]
fn escape_reports_close_action() -> Result<(), Box<dyn std::error::Error>> {
    let session = SessionId::next();
    let media = fixture_exchange(
        session,
        "http://cdn.test/index.m3u8",
        CHROME_UA,
        "application/vnd.apple.mpegurl",
        b"#EXTM3U\n#EXTINF:4.0,\nseg0.ts\n#EXT-X-ENDLIST\n",
    )?;
    let mut dialog = make_dialog_with_plan(std::slice::from_ref(&media), &media)?;
    let ctx = egui::Context::default();
    let input = egui::RawInput {
        events: vec![egui::Event::Key {
            key: Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::default(),
        }],
        ..egui::RawInput::default()
    };
    let mut action = Vec::new();
    let save = SaveControls::new();
    let mut out = ctx.run_ui(input, |ui| {
        action = dialog.show(
            ui.ctx(),
            true,
            &save,
            Language::English,
            &MediaManager::default(),
        );
    });
    out.textures_delta.clear();
    assert_eq!(action, [HlsAction::Close]);
    Ok(())
}

#[test]
fn refresh_clears_previous_download_result() -> Result<(), Box<dyn std::error::Error>> {
    let session = SessionId::next();
    let media = fixture_exchange(
        session,
        "http://cdn.test/live/index.m3u8",
        CHROME_UA,
        "application/vnd.apple.mpegurl",
        b"#EXTM3U\n#EXTINF:4.0,\nseg0.ts\n#EXTINF:4.0,\nseg1.ts\n#EXT-X-ENDLIST\n",
    )?;
    let seg0 = fixture_exchange(
        session,
        "http://cdn.test/live/seg0.ts",
        CHROME_UA,
        "video/mp2t",
        &[0x47; 188],
    )?;
    let seg1 = fixture_exchange(
        session,
        "http://cdn.test/live/seg1.ts",
        CHROME_UA,
        "video/mp2t",
        &[0x47; 188],
    )?;

    let mut dialog = make_dialog_with_plan(&[media.clone(), seg0.clone()], &media)?;
    dialog.download = Download::Finished(FinishedDownload {
        selection: 0,
        outcome: Some(HlsDownloadOutcome::Failed(HlsDownloadError::HttpStatus {
            segment_index: 1,
            segment_number: 2,
            segment_name: "seg1.ts".to_owned(),
            segment_url: "http://cdn.test/live/seg1.ts".to_owned(),
            status: 403,
            reason: "Forbidden".to_owned(),
        })),
        statuses: vec![
            SegmentStatus::Cached,
            SegmentStatus::Failed {
                status: Some(403),
                message: "HTTP 403 Forbidden".to_owned(),
            },
        ],
    });
    assert!(dialog.segment_statuses_for_selected(None).is_some());

    // Simulate pressing Refresh on the same playlist after capturing seg1.ts.
    let ctx = egui::Context::default();
    dialog.open(
        media.clone(),
        vec![media, seg0, seg1],
        Storage::unavailable(),
        &ctx,
    );
    assert!(
        !matches!(dialog.download, Download::Finished(_)),
        "Refresh must immediately clear stale download results"
    );
    assert!(dialog.segment_statuses_for_selected(None).is_none());

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while dialog.inspecting.is_some() {
        assert!(
            std::time::Instant::now() < deadline,
            "HLS refresh inspection timed out"
        );
        dialog.poll(&ctx, &MediaManager::default());
        std::thread::yield_now();
    }

    assert!(!matches!(dialog.download, Download::Finished(_)));
    assert!(dialog.segment_statuses_for_selected(None).is_none());
    dialog
        .selected_entry()
        .and_then(HlsVariantEntry::media)
        .ok_or("missing refreshed media plan")?;
    run_frame(&ctx, &mut dialog);
    Ok(())
}

fn sample_media_plan() -> Result<MediaDownloadPlan, Box<dyn std::error::Error>> {
    let session = SessionId::next();
    let media = fixture_exchange(
        session,
        "http://cdn.test/live/index.m3u8",
        CHROME_UA,
        "application/vnd.apple.mpegurl",
        b"#EXTM3U\n#EXTINF:4.0,\nseg0.ts\n#EXTINF:4.0,\nseg1.ts\n#EXTINF:4.0,\nseg2.ts\n#EXT-X-ENDLIST\n",
    )?;
    let seg0 = fixture_exchange(
        session,
        "http://cdn.test/live/seg0.ts",
        CHROME_UA,
        "video/mp2t",
        &[0x47; 188],
    )?;
    let plan = hls::inspect_captured(&media, &[media.clone(), seg0], &Storage::unavailable())?;
    plan.variants
        .into_iter()
        .next()
        .and_then(|entry| match entry.state {
            VariantMediaState::Ready(plan) => Some(*plan),
            VariantMediaState::NotCaptured | VariantMediaState::Failed(_) => None,
        })
        .ok_or_else(|| "missing media plan".into())
}

#[test]
fn segments_summary_reflects_live_and_final_states() -> Result<(), Box<dyn std::error::Error>> {
    let media_plan = sample_media_plan()?;

    assert_eq!(
        segments_summary_text(&media_plan, None, false, Language::English).as_deref(),
        Some("3 total · 1 cached · 2 missing")
    );
    assert_eq!(
        segments_summary_text(
            &media_plan,
            Some(&[
                SegmentStatus::Cached,
                SegmentStatus::Downloading,
                SegmentStatus::Downloading,
            ]),
            true,
            Language::English,
        ),
        None
    );
    assert_eq!(
        segments_summary_text(
            &media_plan,
            Some(&[
                SegmentStatus::Cached,
                SegmentStatus::Done,
                SegmentStatus::Done,
            ]),
            false,
            Language::English,
        )
        .as_deref(),
        Some("3 total · 1 cached · 2 fetched")
    );
    assert_eq!(
        segments_summary_text(
            &media_plan,
            Some(&[
                SegmentStatus::Cached,
                SegmentStatus::Failed {
                    status: Some(403),
                    message: "HTTP 403 Forbidden".to_owned(),
                },
                SegmentStatus::Done,
            ]),
            false,
            Language::English,
        )
        .as_deref(),
        Some("3 total · 1 cached · 1 fetched · 1 failed")
    );
    assert_eq!(
        segments_summary_text(
            &media_plan,
            Some(&[
                SegmentStatus::Cached,
                SegmentStatus::Cancelled,
                SegmentStatus::Cancelled,
            ]),
            false,
            Language::English,
        )
        .as_deref(),
        Some("3 total · 1 cached · 2 cancelled")
    );
    Ok(())
}

#[test]
fn segments_summary_localizes_in_korean() -> Result<(), Box<dyn std::error::Error>> {
    let media_plan = sample_media_plan()?;

    assert_eq!(
        segments_summary_text(&media_plan, None, false, Language::Korean).as_deref(),
        Some("전체 3 · 캐시 1 · 누락 2")
    );
    assert_eq!(
        segments_summary_text(
            &media_plan,
            Some(&[
                SegmentStatus::Cached,
                SegmentStatus::Failed {
                    status: Some(403),
                    message: "HTTP 403 Forbidden".to_owned(),
                },
                SegmentStatus::Done,
            ]),
            false,
            Language::Korean,
        )
        .as_deref(),
        Some("전체 3 · 캐시 1 · 수신 1 · 실패 1")
    );
    Ok(())
}

mod manual;
