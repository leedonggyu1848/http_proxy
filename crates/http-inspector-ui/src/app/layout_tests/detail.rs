//! Detail panel tests: audio player, full-body store loading, and row view.

use super::support::{
    DrawnText, click, detail_items, fetch_via_proxy, render_frame, render_until,
    render_until_matching, response_complete, run_app_frame, serve_response,
    start_proxy_with_store, test_app, text_top, wait_for_record,
};
use crate::app::{InspectorApp, Layout};
use crate::detail::detail_tabs::DetailTab;
use eframe::egui;
use std::time::Duration;

#[test]
fn detail_renders_client_version_only_when_it_differs() -> Result<(), Box<dyn std::error::Error>> {
    use http::{Method, StatusCode, Version};
    use http_inspector_app::exchange::{ExchangeBuilder, ResponseFixture};

    let inspected = || ExchangeBuilder::inspected_https(Method::GET, "https://fixture.test/h2");
    let same = inspected()?
        .request_version(Version::HTTP_2)
        .respond(ResponseFixture::new(StatusCode::OK).version(Version::HTTP_2))?;
    let different = inspected()?
        .request_version(Version::HTTP_2)
        .respond(ResponseFixture::new(StatusCode::OK))?;
    let mut app = test_app(egui::Context::default());
    app.requests.selected = Some(same.id());
    let _evicted = app.session.service.records_mut().push(same);
    let _evicted = app.session.service.records_mut().push(different.clone());
    let drawn = render_until(&mut app, "200 OK · HTTP/2.0")?;
    assert!(text_top(&drawn, "200 OK · HTTP/2.0").is_ok());
    assert!(
        drawn
            .iter()
            .all(|item| !item.text.contains("Client HTTP/2.0"))
    );

    app.requests.selected = Some(different.id());
    let drawn = render_until(&mut app, "200 OK · HTTP/1.1 · Client HTTP/2.0")?;
    assert!(text_top(&drawn, "200 OK · HTTP/1.1 · Client HTTP/2.0").is_ok());

    app.layout.language = crate::i18n::LanguageSettings::fixed(crate::i18n::Language::Korean);
    let drawn = render_until(&mut app, "200 OK · HTTP/1.1 · 클라이언트 HTTP/2.0")?;
    assert!(text_top(&drawn, "200 OK · HTTP/1.1 · 클라이언트 HTTP/2.0").is_ok());
    Ok(())
}

#[test]
fn audio_responses_show_a_player_or_why_they_cannot_play() -> Result<(), Box<dyn std::error::Error>>
{
    use http::header::CONTENT_TYPE;
    use http::{HeaderValue, Method, StatusCode};
    use http_inspector_app::exchange::{BodyLifecycle, ExchangeBuilder, ResponseFixture};

    const MP3: &[u8] = include_bytes!("../../../../../tests/fixtures/audio/tone.mp3");
    const OGG: &[u8] = include_bytes!("../../../../../tests/fixtures/audio/tone.ogg");
    let respond = |path: &str, media: &'static str, body: &[u8], end: BodyLifecycle| {
        ExchangeBuilder::http(Method::GET, format!("http://fixture.test/{path}"))?.respond(
            ResponseFixture::new(StatusCode::OK)
                .header(CONTENT_TYPE, HeaderValue::from_static(media))
                .body(body, end),
        )
    };
    let (head, _) = MP3.split_at(40);
    let mut damaged = head.to_vec();
    damaged.extend(std::iter::repeat_n(0x5a, 2048));
    let (partial, _) = MP3.split_at(MP3.len() / 2);
    // Without a body store only the 8 KiB preview is kept.
    let mut long = MP3.to_vec();
    long.resize(16 * 1024, 0);
    let cases = [
        (
            respond("tone.mp3", "audio/mpeg", MP3, BodyLifecycle::Complete)?,
            "0:00 / 0:01",
        ),
        (
            respond("tone.ogg", "audio/ogg", OGG, BodyLifecycle::Complete)?,
            "This audio format cannot be played; only MP3 and WAV can.",
        ),
        (
            respond(
                "broken.mp3",
                "audio/mpeg",
                &damaged,
                BodyLifecycle::Complete,
            )?,
            "The MP3 data is damaged and cannot be played.",
        ),
        (
            respond("live.mp3", "audio/mpeg", partial, BodyLifecycle::Streaming)?,
            "Playable when the body finishes (1180 bytes so far).",
        ),
        (
            respond("cut.mp3", "audio/mpeg", partial, BodyLifecycle::Interrupted)?,
            "The audio body ended early, so it is not a complete file.",
        ),
        (
            respond("long.mp3", "audio/mpeg", &long, BodyLifecycle::Complete)?,
            "Only part of the audio body was kept, so it cannot be played.",
        ),
    ];
    let text = respond("notes.txt", "text/plain", b"plain", BodyLifecycle::Complete)?;
    let text_id = text.id();

    let mut app = test_app(egui::Context::default());
    app.detail.tab = DetailTab::Body;
    for (record, _) in &cases {
        let _evicted = app.session.service.records_mut().push(record.clone());
    }
    let _evicted = app.session.service.records_mut().push(text);
    for (record, expected) in &cases {
        app.requests.selected = Some(record.id());
        let drawn = render_until(&mut app, expected)?;
        text_top(&drawn, "Audio")?;
        text_top(&drawn, "Hex")?;
        assert!(
            text_top(&drawn, "Pretty").is_err(),
            "audio has no text view modes"
        );
        let playable = *expected == "0:00 / 0:01";
        assert_eq!(text_top(&drawn, "Play").is_ok(), playable, "{expected}");
        assert!(
            text_top(&drawn, "Show bytes as hex").is_err(),
            "Hex is the one raw view"
        );
        assert!(app.detail.widgets.holds_audio());
    }

    // Another request releases the player and the decoded file.
    app.requests.selected = Some(text_id);
    render_until(&mut app, "Pretty")?;
    assert!(!app.detail.widgets.holds_audio());
    Ok(())
}

/// Renders frames, turning the mouse wheel over the drawn row `anchor` so a
/// row view scrolls down, until `predicate` holds.
fn scroll_body_until(
    app: &mut InspectorApp,
    anchor: &str,
    predicate: impl Fn(&[DrawnText]) -> bool,
    description: &str,
) -> Result<Vec<DrawnText>, String> {
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    let mut events = Vec::new();
    while std::time::Instant::now() < deadline {
        let (drawn, _) = render_frame(app, Layout::WINDOW, std::mem::take(&mut events));
        if predicate(&drawn) {
            return Ok(drawn);
        }
        if let Some(row) = drawn.iter().find(|item| item.text.contains(anchor)) {
            events = vec![
                egui::Event::PointerMoved(row.rect.center()),
                egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Page,
                    delta: egui::vec2(0.0, -1_000.0),
                    phase: egui::TouchPhase::Move,
                    source: egui::MouseWheelSource::Unknown,
                    modifiers: egui::Modifiers::NONE,
                },
            ];
        }
        std::thread::yield_now();
    }
    Err(format!("{description} was never satisfied"))
}

#[test]
fn body_tab_loads_full_body_past_8kib_from_store_and_shows_loading_indicator()
-> Result<(), Box<dyn std::error::Error>> {
    use std::net::TcpListener;

    let tail = "TAIL_TOKEN_PAST_8KIB_END";
    let body = format!("{}{tail}\n", "line-padding-0123456789\n".repeat(450));
    assert!(body.len() > 10 * 1024);

    let listener = TcpListener::bind("127.0.0.1:0")?;
    let origin_addr = listener.local_addr()?;
    let server = std::thread::spawn(move || -> std::io::Result<()> {
        let (mut conn, _) = listener.accept()?;
        serve_response(&mut conn, "text/plain", None, body.as_bytes())
    });

    let (_dir, mut app, proxy_addr) = start_proxy_with_store(16)?;
    let _ = fetch_via_proxy(proxy_addr, origin_addr, "/full")?;
    let first_id = wait_for_record(&mut app, "/full", "response complete", response_complete)?;

    app.requests.selected = Some(first_id);
    app.detail.tab = DetailTab::Body;

    // Frame 1 starts the background read and renders the loading indicator.
    let (frame1, _) = render_frame(&mut app, Layout::WINDOW, Vec::new());
    text_top(&frame1, "Loading full body…")?;

    // Subsequent frames settle with the full text past 8 KiB and no truncation notice.
    let loaded = scroll_body_until(
        &mut app,
        "line-padding-0123456789",
        |drawn| {
            !drawn.iter().any(|item| item.text == "Loading full body…")
                && drawn.iter().any(|item| item.text.contains(tail))
        },
        "full body tail past 8 KiB",
    )?;
    assert!(
        text_top(&loaded, "Showing the first 8 KiB captured").is_err(),
        "complete body from store must not show preview truncation warning"
    );

    app.session.service.stop_proxy();
    let _ = server.join();
    Ok(())
}

#[test]
fn streaming_body_reloads_full_text_once_transfer_completes()
-> Result<(), Box<dyn std::error::Error>> {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::mpsc;

    let listener = TcpListener::bind("127.0.0.1:0")?;
    let origin_addr = listener.local_addr()?;
    let (gate_tx, gate_rx) = mpsc::channel::<()>();
    let server = std::thread::spawn(move || -> std::io::Result<()> {
        let (mut conn, _) = listener.accept()?;
        let mut req_buf = [0_u8; 1024];
        let _ = conn.read(&mut req_buf);
        let part1 = "streaming-head-chunk\n";
        let part2 = format!(
            "{}STREAM_COMPLETE_TAIL_MARKER\n",
            "stream-pad-0123456789\n".repeat(450)
        );
        let header = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            part1.len() + part2.len()
        );
        conn.write_all(header.as_bytes())?;
        conn.write_all(part1.as_bytes())?;
        conn.flush()?;
        let _ = gate_rx.recv_timeout(Duration::from_secs(5));
        conn.write_all(part2.as_bytes())?;
        conn.flush()
    });

    let (_dir, mut app, proxy_addr) = start_proxy_with_store(16)?;
    let client = std::thread::spawn(move || fetch_via_proxy(proxy_addr, origin_addr, "/stream"));
    let stream_id = wait_for_record(&mut app, "/stream", "first streamed snapshot", |record| {
        matches!(
            record.outcome(),
            http_inspector_app::exchange::Outcome::Response(resp)
                if resp.body().snapshot().is_some_and(|snap| !snap.bytes().is_empty())
        )
    })?;

    app.requests.selected = Some(stream_id);
    app.detail.tab = DetailTab::Body;
    let streaming_drawn = render_until(&mut app, "Still receiving; showing what arrived")?;
    assert!(
        streaming_drawn
            .iter()
            .any(|item| item.text.contains("streaming-head-chunk"))
    );

    let _ = gate_tx.send(());
    let _ = client.join();
    let _ = wait_for_record(
        &mut app,
        "/stream",
        "streamed response complete",
        response_complete,
    )?;
    let after_stream = scroll_body_until(
        &mut app,
        "stream-pad-0123456789",
        |drawn| {
            drawn
                .iter()
                .any(|item| item.text.contains("STREAM_COMPLETE_TAIL_MARKER"))
        },
        "streamed body reloaded after completion",
    )?;
    assert!(text_top(&after_stream, "Still receiving; showing what arrived").is_err());

    app.session.service.stop_proxy();
    let _ = server.join();
    Ok(())
}

#[test]
fn body_tab_renders_store_gap_preview_only_and_interrupted_notices()
-> Result<(), Box<dyn std::error::Error>> {
    use http::header::CONTENT_TYPE;
    use http::{HeaderValue, Method, StatusCode};
    use http_inspector_app::exchange::{BodyLifecycle, ExchangeBuilder, ResponseFixture};
    use std::net::TcpListener;

    // 1. Store gap (0 MiB session limit -> StoreGap::SessionLimit) rendered in EN and KO.
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let origin_addr = listener.local_addr()?;
    let big = "gap-body-0123456789\n".repeat(600);
    let server = std::thread::spawn(move || -> std::io::Result<()> {
        let (mut conn, _) = listener.accept()?;
        serve_response(&mut conn, "text/plain", None, big.as_bytes())
    });

    let (_dir, mut app, proxy_addr) = start_proxy_with_store(0)?;
    let _ = fetch_via_proxy(proxy_addr, origin_addr, "/gap")?;
    let gap_id = wait_for_record(&mut app, "/gap", "gap response complete", response_complete)?;
    app.requests.selected = Some(gap_id);
    app.detail.tab = DetailTab::Body;
    render_until(
        &mut app,
        "Showing what the body store kept: the body store reached its session limit",
    )?;
    app.layout.language = crate::i18n::LanguageSettings::fixed(crate::i18n::Language::Korean);
    render_until(
        &mut app,
        "본문 저장소에 보관된 부분만 표시: 본문 저장소가 세션 한도에 도달했습니다",
    )?;
    app.session.service.stop_proxy();
    let _ = server.join();

    // 2. Without a body store: > 8 KiB shows PreviewOnly, Interrupted shows Ended.
    let mut no_store = test_app(egui::Context::default());
    no_store.detail.tab = DetailTab::Body;
    let preview_only = ExchangeBuilder::http(Method::GET, "http://fixture.test/preview-only")?
        .respond(
            ResponseFixture::new(StatusCode::OK)
                .header(CONTENT_TYPE, HeaderValue::from_static("text/plain"))
                .body(vec![b'x'; 12 * 1024], BodyLifecycle::Complete),
        )?;
    let interrupted = ExchangeBuilder::http(Method::GET, "http://fixture.test/ended")?.respond(
        ResponseFixture::new(StatusCode::OK)
            .header(CONTENT_TYPE, HeaderValue::from_static("text/plain"))
            .body(b"partial-before-drop".to_vec(), BodyLifecycle::Interrupted),
    )?;
    let preview_id = preview_only.id();
    let interrupted_id = interrupted.id();
    let _evicted = no_store.session.service.records_mut().push(preview_only);
    let _evicted = no_store.session.service.records_mut().push(interrupted);

    no_store.requests.selected = Some(preview_id);
    render_until(&mut no_store, "Showing the first 8 KiB captured")?;

    no_store.requests.selected = Some(interrupted_id);
    render_until(&mut no_store, "Ended early; showing what arrived")?;

    for lifecycle in [BodyLifecycle::Interrupted, BodyLifecycle::Cancelled] {
        let mut cut_app = test_app(egui::Context::default());
        cut_app.detail.tab = DetailTab::Body;
        let truncated = ExchangeBuilder::http(Method::GET, "http://fixture.test/cut-text")?
            .respond(
                ResponseFixture::new(StatusCode::OK)
                    .header(CONTENT_TYPE, HeaderValue::from_static("text/plain"))
                    .body(vec![b'x'; 12 * 1024], lifecycle),
            )?;
        cut_app.requests.selected = Some(truncated.id());
        let _evicted = cut_app.session.service.records_mut().push(truncated);
        let drawn = render_until(&mut cut_app, "Showing the first 8 KiB captured")?;
        assert!(text_top(&drawn, "Ended early; showing what arrived").is_err());
        assert!(drawn.iter().any(|item| item.text.starts_with("xxxxxxxx")));
    }

    Ok(())
}

#[test]
fn megabyte_body_scrolls_to_its_last_line_with_a_clipped_gutter()
-> Result<(), Box<dyn std::error::Error>> {
    use std::net::TcpListener;

    // 1 MiB text body: 32,000 lines and a last line only seen after scrolling.
    let tail = "HUGE_BODY_LAST_LINE";
    let huge = format!(
        "{}{tail}\n",
        "huge line sample data 0123456789\n".repeat(32_000)
    );
    assert!(huge.len() > 1024 * 1024);

    let listener = TcpListener::bind("127.0.0.1:0")?;
    let origin_addr = listener.local_addr()?;
    let server = std::thread::spawn(move || -> std::io::Result<()> {
        let (mut conn, _) = listener.accept()?;
        serve_response(&mut conn, "text/plain", None, huge.as_bytes())
    });

    let (_dir, mut app, proxy_addr) = start_proxy_with_store(16)?;
    app.context.enable_accesskit();
    let _ = fetch_via_proxy(proxy_addr, origin_addr, "/huge")?;
    let huge_id = wait_for_record(&mut app, "/huge", "response complete", response_complete)?;

    app.requests.selected = Some(huge_id);
    app.detail.tab = DetailTab::Body;

    let drawn = scroll_body_until(
        &mut app,
        "huge line sample data",
        |drawn| drawn.iter().any(|item| item.text == tail),
        "last line of the 1 MiB body",
    )?;
    text_top(&drawn, "32001")?;
    assert!(
        !drawn
            .iter()
            .any(|item| item.text.contains("the body is larger")),
        "a body under the display limit is shown whole"
    );
    // The gutter paints only the visible rows' numbers, not all 32,001.
    let gutter_numbers = drawn
        .iter()
        .filter(|item| item.text.bytes().all(|b| b.is_ascii_digit()))
        .count();
    assert!(
        gutter_numbers < 100,
        "gutter painted {gutter_numbers} unclipped line numbers"
    );

    app.session.service.stop_proxy();
    let _ = server.join();
    Ok(())
}

#[test]
fn idle_row_view_requests_no_repaint_and_keeps_its_accessible_name()
-> Result<(), Box<dyn std::error::Error>> {
    use http::header::{CONTENT_ENCODING, CONTENT_TYPE};
    use http::{HeaderValue, Method, StatusCode};
    use http_inspector_app::exchange::{BodyLifecycle, ExchangeBuilder, ResponseFixture};
    use std::io::Write;

    // A 2.6 MiB minified JSON line, small enough gzipped to stay in memory.
    let text = format!(
        "{{\"pad\":[{}0]}}",
        "{\"id\":12345,\"name\":\"abc\"},".repeat(100_000)
    );
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(text.as_bytes())?;
    let exchange = ExchangeBuilder::http(Method::GET, "http://fixture.test/one-line")?.respond(
        ResponseFixture::new(StatusCode::OK)
            .header(CONTENT_TYPE, HeaderValue::from_static("application/json"))
            .header(CONTENT_ENCODING, HeaderValue::from_static("gzip"))
            .body(encoder.finish()?, BodyLifecycle::Complete),
    )?;
    let mut app = test_app(egui::Context::default());
    app.context.enable_accesskit();
    app.requests.selected = Some(exchange.id());
    let _evicted = app.session.service.records_mut().push(exchange);
    app.detail.tab = DetailTab::Body;
    render_until(&mut app, "Showing raw text: body is larger than 1024 KiB.")?;

    // The first timed frame lets the scroll area settle after the body
    // appeared; later idle frames ask for no repaint.
    let _ = run_app_frame(&mut app, Layout::WINDOW, 1.0, Vec::new());
    for second in 2..7 {
        let output = run_app_frame(&mut app, Layout::WINDOW, f64::from(second), Vec::new());
        let repaint = output
            .viewport_output
            .get(&egui::ViewportId::ROOT)
            .map_or(Duration::MAX, |viewport| viewport.repaint_delay);
        assert_eq!(
            repaint,
            Duration::MAX,
            "an idle row view asks for no repaint"
        );
    }
    let output = run_app_frame(&mut app, Layout::WINDOW, 7.0, Vec::new());
    let tree = output
        .platform_output
        .accesskit_update
        .ok_or("missing accessibility tree")?;
    let (id, body) = tree
        .nodes
        .iter()
        .find(|(_, node)| node.label() == Some("Response body"))
        .ok_or("no node named Response body")?;
    assert_eq!(body.role(), egui::accesskit::Role::Document);
    // The visible rows are reachable below the named node.
    let mut stack = vec![*id];
    let mut found = false;
    while let Some(next) = stack.pop() {
        let Some((_, node)) = tree.nodes.iter().find(|(node_id, _)| *node_id == next) else {
            continue;
        };
        // A label carries its text as the node value.
        if node
            .value()
            .is_some_and(|text| text.starts_with("{\"pad\":["))
        {
            found = true;
            break;
        }
        stack.extend(node.children().iter().copied());
    }
    assert!(found, "the first row is a descendant of the named body");
    Ok(())
}

fn click_detail_label(
    app: &mut InspectorApp,
    drawn: &[DrawnText],
    label: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let item = detail_items(drawn, Layout::WINDOW[0])
        .into_iter()
        .find(|item| item.text == label)
        .ok_or_else(|| format!("missing detail label {label:?}"))?;
    click(app, Layout::WINDOW, item.rect.center());
    Ok(())
}

fn has_hex_prefix(drawn: &[DrawnText], prefix: &str) -> bool {
    drawn
        .iter()
        .any(|item| item.text.starts_with("00000000") && item.text.contains(prefix))
}

struct FileHexFixture {
    app: InspectorApp,
    image_a: http_inspector_app::exchange::RecordId,
    image_b: http_inspector_app::exchange::RecordId,
    audio_c: http_inspector_app::exchange::RecordId,
    svg_d: http_inspector_app::exchange::RecordId,
    text_t: http_inspector_app::exchange::RecordId,
}

fn file_hex_fixture() -> Result<FileHexFixture, Box<dyn std::error::Error>> {
    use http::header::CONTENT_TYPE;
    use http::{HeaderValue, Method, StatusCode};
    use http_inspector_app::exchange::{BodyLifecycle, ExchangeBuilder, ResponseFixture};

    const BMP: &[u8] = include_bytes!("../../../../../tests/fixtures/images/rgb24.bmp");
    const GIF: &[u8] = include_bytes!("../../../../../tests/fixtures/images/animated.gif");
    const MP3: &[u8] = include_bytes!("../../../../../tests/fixtures/audio/tone.mp3");
    const SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"><rect width="4" height="4" fill="red"/></svg>"#;

    let respond = |path: &str, media: &'static str, body: &[u8]| {
        ExchangeBuilder::http(Method::GET, format!("http://fixture.test/{path}"))?.respond(
            ResponseFixture::new(StatusCode::OK)
                .header(CONTENT_TYPE, HeaderValue::from_static(media))
                .body(body, BodyLifecycle::Complete),
        )
    };
    let image_a = respond("a.bmp", "image/bmp", BMP)?;
    let image_b = respond("b.gif", "image/gif", GIF)?;
    let audio_c = respond("tone.mp3", "audio/mpeg", MP3)?;
    let svg_d = respond("icon.svg", "image/svg+xml", SVG)?;
    let text_t = respond("notes.txt", "text/plain", b"plain text")?;
    let ids = (
        image_a.id(),
        image_b.id(),
        audio_c.id(),
        svg_d.id(),
        text_t.id(),
    );

    let mut app = test_app(egui::Context::default());
    app.detail.tab = DetailTab::Body;
    for record in [image_a, image_b, audio_c, svg_d, text_t] {
        let _evicted = app.session.service.records_mut().push(record);
    }
    Ok(FileHexFixture {
        app,
        image_a: ids.0,
        image_b: ids.1,
        audio_c: ids.2,
        svg_d: ids.3,
        text_t: ids.4,
    })
}

fn has_mp3_hex(drawn: &[DrawnText]) -> bool {
    has_hex_prefix(drawn, "49 44 33") || has_hex_prefix(drawn, "ff fb")
}

#[test]
fn file_hex_view_persists_across_image_audio_and_text_packets()
-> Result<(), Box<dyn std::error::Error>> {
    use http_inspector_app::content::format::ViewMode;

    let mut fx = file_hex_fixture()?;
    let initial_body_mode = fx.app.detail.body_mode;
    assert_eq!(initial_body_mode, ViewMode::Pretty);

    fx.app.requests.selected = Some(fx.image_a);
    let drawn = render_until_matching(
        &mut fx.app,
        |drawn| drawn.iter().any(|item| item.text.starts_with("BMP")),
        "image A default view",
    )?;
    assert!(!has_hex_prefix(&drawn, "42 4d"));

    click_detail_label(&mut fx.app, &drawn, "Hex")?;
    let drawn = render_until_matching(
        &mut fx.app,
        |drawn| has_hex_prefix(drawn, "42 4d"),
        "image A hex view",
    )?;
    assert!(!drawn.iter().any(|item| item.text.starts_with("BMP")));
    assert_eq!(fx.app.detail.body_mode, initial_body_mode);

    fx.app.requests.selected = Some(fx.image_b);
    let drawn = render_until_matching(
        &mut fx.app,
        |drawn| has_hex_prefix(drawn, "47 49 46 38"),
        "image B kept in hex view",
    )?;
    assert!(!drawn.iter().any(|item| item.text.starts_with("GIF")));

    fx.app.requests.selected = Some(fx.audio_c);
    let drawn = render_until_matching(&mut fx.app, has_mp3_hex, "audio C kept in hex view")?;
    assert!(text_top(&drawn, "Play").is_err());

    fx.app.requests.selected = Some(fx.text_t);
    render_until(&mut fx.app, "Pretty")?;
    assert!(!fx.app.detail.widgets.holds_audio());

    fx.app.requests.selected = Some(fx.image_a);
    let drawn = render_until_matching(
        &mut fx.app,
        |drawn| has_hex_prefix(drawn, "42 4d"),
        "image A still in hex after text",
    )?;

    click_detail_label(&mut fx.app, &drawn, "Image")?;
    render_until_matching(
        &mut fx.app,
        |drawn| drawn.iter().any(|item| item.text.starts_with("BMP")),
        "image A back to image view",
    )?;

    fx.app.requests.selected = Some(fx.image_b);
    let drawn = render_until_matching(
        &mut fx.app,
        |drawn| drawn.iter().any(|item| item.text.starts_with("GIF")),
        "image B back to default image view",
    )?;
    assert!(!has_hex_prefix(&drawn, "47 49 46 38"));

    fx.app.requests.selected = Some(fx.audio_c);
    let drawn = render_until(&mut fx.app, "Play")?;
    assert!(!has_mp3_hex(&drawn));
    assert_eq!(fx.app.detail.body_mode, initial_body_mode);
    Ok(())
}

#[test]
fn file_hex_view_starts_from_audio_and_clears_on_svg_source_or_audio()
-> Result<(), Box<dyn std::error::Error>> {
    let mut fx = file_hex_fixture()?;
    let initial_body_mode = fx.app.detail.body_mode;

    fx.app.requests.selected = Some(fx.audio_c);
    let drawn = render_until(&mut fx.app, "Play")?;
    click_detail_label(&mut fx.app, &drawn, "Hex")?;
    render_until_matching(&mut fx.app, has_mp3_hex, "audio C switched to hex")?;

    fx.app.requests.selected = Some(fx.image_a);
    render_until_matching(
        &mut fx.app,
        |drawn| has_hex_prefix(drawn, "42 4d"),
        "image A kept in hex after audio hex",
    )?;

    fx.app.requests.selected = Some(fx.svg_d);
    let drawn = render_until_matching(
        &mut fx.app,
        |drawn| has_hex_prefix(drawn, "3c 73 76 67"),
        "svg D kept in hex view",
    )?;
    click_detail_label(&mut fx.app, &drawn, "Source")?;
    render_until_matching(
        &mut fx.app,
        |drawn| drawn.iter().any(|item| item.text.contains("<svg")),
        "svg D source view",
    )?;

    fx.app.requests.selected = Some(fx.image_a);
    let drawn = render_until_matching(
        &mut fx.app,
        |drawn| drawn.iter().any(|item| item.text.starts_with("BMP")),
        "non-svg image A falls back to image after svg source",
    )?;
    assert!(text_top(&drawn, "Source").is_err());
    assert!(!has_hex_prefix(&drawn, "42 4d"));

    fx.app.requests.selected = Some(fx.audio_c);
    let drawn = render_until(&mut fx.app, "Play")?;
    click_detail_label(&mut fx.app, &drawn, "Hex")?;
    let drawn = render_until_matching(&mut fx.app, has_mp3_hex, "audio C hex before Audio click")?;
    click_detail_label(&mut fx.app, &drawn, "Audio")?;
    render_until(&mut fx.app, "Play")?;

    fx.app.requests.selected = Some(fx.image_a);
    render_until_matching(
        &mut fx.app,
        |drawn| drawn.iter().any(|item| item.text.starts_with("BMP")),
        "image A default after clearing via Audio",
    )?;
    assert_eq!(fx.app.detail.body_mode, initial_body_mode);
    Ok(())
}

#[test]
fn replay_shows_each_response_without_opening_compare() -> Result<(), Box<dyn std::error::Error>> {
    use super::support::render_settled;
    use http_inspector_app::exchange::{BodyLifecycle, ExchangeBuilder, ResponseFixture};
    use std::net::TcpListener;

    let listener = TcpListener::bind("127.0.0.1:0")?;
    let url = format!("http://{}/replay", listener.local_addr()?);
    let server = std::thread::spawn(move || -> std::io::Result<()> {
        for body in [b"first-result".as_slice(), b"second-result"] {
            let (mut stream, _) = listener.accept()?;
            serve_response(&mut stream, "text/plain", None, body)?;
        }
        Ok(())
    });
    let (_dir, mut app, _) = start_proxy_with_store(16)?;
    let original = ExchangeBuilder::http(http::Method::GET, url)?
        .request_body(Vec::new(), BodyLifecycle::Complete)
        .respond(ResponseFixture::new(http::StatusCode::NO_CONTENT))?;
    app.detail.open_replay(original)?;
    for (size, expected, previous) in [
        (Layout::MIN_WINDOW, "first-result", "second-result"),
        (Layout::WINDOW, "second-result", "first-result"),
    ] {
        let drawn = render_settled(&mut app, size);
        let send = drawn
            .iter()
            .find(|item| item.text == "Send")
            .ok_or("missing Send")?;
        click(&mut app, size, send.rect.center());
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            let (frame, _) = render_frame(&mut app, size, Vec::new());
            if frame.iter().any(|item| item.text.contains(expected)) {
                assert!(
                    frame
                        .iter()
                        .any(|item| item.text.starts_with("200 OK · HTTP/"))
                );
                assert!(!frame.iter().any(|item| item.text.contains(previous)));
                assert!(frame.iter().any(|item| item.text == "Timing"));
                break;
            }
            if std::time::Instant::now() >= deadline {
                return Err(format!(
                    "missing {expected}: {:?}",
                    frame.iter().map(|item| &item.text).collect::<Vec<_>>()
                )
                .into());
            }
            std::thread::yield_now();
        }
    }
    server.join().map_err(|_| "replay origin failed")??;
    app.stop_proxy();
    Ok(())
}

#[test]
fn replay_error_response_has_its_own_body_and_redacted_headers()
-> Result<(), Box<dyn std::error::Error>> {
    use super::support::render_settled;
    use http::header::{CONTENT_TYPE, SET_COOKIE};
    use http::{HeaderValue, Method, StatusCode};
    use http_inspector_app::exchange::{BodyLifecycle, ExchangeBuilder, ResponseFixture};

    let original = ExchangeBuilder::http(Method::GET, "http://example.test/original")?
        .respond(ResponseFixture::new(StatusCode::OK))?;
    let replay = ExchangeBuilder::http(Method::GET, "http://example.test/missing")?
        .replay_of(original.id())
        .respond(
            ResponseFixture::new(StatusCode::NOT_FOUND)
                .header(CONTENT_TYPE, HeaderValue::from_static("application/json"))
                .header(
                    SET_COOKIE,
                    HeaderValue::from_static("private-fixture=value"),
                )
                .body(
                    br#"{"message":"missing-order"}"#.to_vec(),
                    BodyLifecycle::Complete,
                ),
        )?;
    let mut app = test_app(egui::Context::default());
    let _events = app.session.service.push_record(replay);
    app.detail.open_replay(original)?;
    let size = Layout::WINDOW;
    let drawn = render_settled(&mut app, size);
    assert!(drawn.iter().any(|item| item.text.contains("missing-order")));
    let status = drawn
        .iter()
        .find(|item| item.text.starts_with("404 Not Found · HTTP/"))
        .ok_or("missing replay status")?;
    let response_header = drawn
        .iter()
        .find(|item| {
            item.text == "Headers"
                && item.rect.left() >= status.rect.left()
                && item.rect.top() > status.rect.bottom()
        })
        .ok_or("missing response headers tab")?;
    click(&mut app, size, response_header.rect.center());
    let headers = render_settled(&mut app, size);
    assert!(
        headers.iter().any(|item| item.text.contains("set-cookie")),
        "{:?}",
        headers.iter().map(|item| &item.text).collect::<Vec<_>>()
    );
    assert!(headers.iter().any(|item| item.text.contains("[REDACTED]")));
    assert!(
        !headers
            .iter()
            .any(|item| item.text.contains("private-fixture"))
    );
    assert!(
        !headers
            .iter()
            .any(|item| item.text.contains("missing-order"))
    );
    let timing = headers
        .iter()
        .find(|item| {
            item.text == "Timing"
                && item.rect.left() > response_header.rect.right()
                && response_header
                    .rect
                    .y_range()
                    .contains(item.rect.center().y)
        })
        .ok_or("missing response timing tab")?;
    click(&mut app, size, timing.rect.center());
    let times = render_settled(&mut app, size);
    assert!(times.iter().any(|item| item.text == "Total"));
    let beside_status = |item: &DrawnText| {
        item.text.ends_with(" ms")
            && item.rect.left() >= status.rect.right()
            && status.rect.y_range().contains(item.rect.center().y)
    };
    assert!(drawn.iter().any(beside_status));
    assert!(!times.iter().any(beside_status));
    assert_eq!(app.detail.tab, DetailTab::Headers);
    Ok(())
}
