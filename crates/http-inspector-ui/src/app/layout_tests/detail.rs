//! Detail panel tests: inspector rows and the audio player.

use super::support::{
    DrawnText, render_frame, render_settled, run_app_frame, sample_exchanges, test_app,
    test_app_with_storage, text_left, text_top,
};
use crate::app::{InspectorApp, Layout};
use crate::detail::detail_tabs::DetailTab;
use eframe::egui;
use std::time::Duration;

#[test]
fn inspector_rows_follow_the_tree_grid_in_every_tab() -> Result<(), Box<dyn std::error::Error>> {
    let exchanges = sample_exchanges()?;
    let mut app = test_app(egui::Context::default());
    for exchange in exchanges {
        app.requests.selected = Some(exchange.id());
        let _evicted = app.session.service.records_mut().push(exchange);
    }

    app.detail.tab = DetailTab::Headers;
    let drawn = render_settled(&mut app, Layout::WINDOW);
    for group in ["Query", "Request", "Response"] {
        text_top(&drawn, group)?;
    }
    // The result line names the status and HTTP version the server sent.
    text_top(&drawn, "200 OK · HTTP/1.1")?;
    // Query parameters are one-line key-value rows, one tree row apart.
    // One-line key-value rows are one tree row apart, and their colons
    // line up in one column after the keys.
    let colons: Vec<egui::Rect> = drawn
        .iter()
        .filter(|item| item.text == ":")
        .map(|item| item.rect)
        .take(4)
        .collect();
    assert_eq!(colons.len(), 4, "query parameter rows");
    for pair in colons.windows(2) {
        if let [a, b] = pair {
            assert!(
                (b.top() - a.top() - Layout::TREE_ROW_HEIGHT).abs() < 0.5,
                "rows {a:?} and {b:?} are not {} apart",
                Layout::TREE_ROW_HEIGHT
            );
            assert!((a.left() - b.left()).abs() < 0.5);
        }
    }

    app.detail.tab = DetailTab::Timing;
    let drawn = render_settled(&mut app, Layout::WINDOW);
    let connect = text_top(&drawn, "Connect")?;
    let total = text_top(&drawn, "Total")?;
    assert!(
        5.0f32
            .mul_add(-Layout::TREE_ROW_HEIGHT, total - connect)
            .abs()
            < 1.5,
        "six timing rows: {connect} to {total}"
    );
    // Times are right-aligned in one column of the inspector (the request
    // list left of it has its own Duration column).
    let connect_left = text_left(&drawn, "Connect")?;
    let rights: Vec<f32> = drawn
        .iter()
        .filter(|item| item.text.ends_with(" ms") && item.rect.left() > connect_left)
        .map(|item| item.rect.right())
        .collect();
    assert_eq!(rights.len(), 6, "times: {rights:?}");
    assert!(
        rights.windows(2).all(|pair| match pair {
            [a, b] => (a - b).abs() < 0.5,
            _ => true,
        }),
        "times are not right-aligned: {rights:?}"
    );

    app.detail.tab = DetailTab::Body;
    let drawn = render_settled(&mut app, Layout::WINDOW);
    for label in ["Request body", "Response body", "Pretty", "Raw", "Tree"] {
        text_top(&drawn, label)?;
    }
    // The raw viewer numbers its lines.
    assert!(drawn.iter().any(|item| item.text == "1"));
    Ok(())
}

/// Renders frames until `label` is drawn, letting background work finish.
fn render_until(app: &mut InspectorApp, label: &str) -> Result<Vec<DrawnText>, String> {
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while std::time::Instant::now() < deadline {
        let (drawn, _) = render_frame(app, Layout::WINDOW, Vec::new());
        if drawn.iter().any(|item| item.text == label) {
            return Ok(drawn);
        }
        std::thread::yield_now();
    }
    Err(format!("{label:?} was never drawn"))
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

/// Sends one HTTP/1.1 GET through `proxy_addr` to `origin_addr` and drains the response.
fn fetch_via_proxy(
    proxy_addr: std::net::SocketAddr,
    origin_addr: std::net::SocketAddr,
    path: &str,
) -> std::io::Result<Vec<u8>> {
    use std::io::{Read, Write};
    let mut stream = std::net::TcpStream::connect(proxy_addr)?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    let request = format!(
        "GET http://{origin_addr}{path} HTTP/1.1\r\nHost: {origin_addr}\r\nConnection: close\r\n\r\n"
    );
    stream.write_all(request.as_bytes())?;
    let mut response = Vec::new();
    let _ = stream.read_to_end(&mut response);
    Ok(response)
}

fn start_proxy_with_store(
    limit_mib: u64,
) -> Result<(tempfile::TempDir, InspectorApp, std::net::SocketAddr), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let storage = http_inspector_app::storage::Storage::at(dir.path(), limit_mib, 0);
    let mut app = test_app_with_storage(egui::Context::default(), storage);
    app.session
        .service
        .capture_mut()
        .set_port_text("0".to_owned());
    app.start_proxy();
    let proxy_addr = app
        .session
        .capture()
        .proxy_addr()
        .ok_or("proxy did not start")?;
    Ok((dir, app, proxy_addr))
}

fn wait_for_record(
    app: &mut InspectorApp,
    index: usize,
    ready: impl Fn(&http_inspector_app::exchange::Exchange) -> bool,
) -> Result<http_inspector_app::exchange::RecordId, Box<dyn std::error::Error>> {
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        app.session.service.poll();
        if let Some(record) = app.session.service.records().iter().nth(index)
            && ready(record)
        {
            return Ok(record.id());
        }
        if std::time::Instant::now() >= deadline {
            return Err(format!("record #{index} never reached expected state").into());
        }
        std::thread::yield_now();
    }
}

fn response_complete(record: &http_inspector_app::exchange::Exchange) -> bool {
    matches!(
        record.outcome(),
        http_inspector_app::exchange::Outcome::Response(resp)
            if resp.body().lifecycle() == http_inspector_app::exchange::BodyLifecycle::Complete
    )
}

fn serve_text_response(conn: &mut std::net::TcpStream, body: &str) -> std::io::Result<()> {
    use std::io::{Read, Write};
    let mut req_buf = [0_u8; 1024];
    let _ = conn.read(&mut req_buf);
    let header = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    conn.write_all(header.as_bytes())?;
    conn.write_all(body.as_bytes())?;
    conn.flush()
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
        serve_text_response(&mut conn, &body)
    });

    let (_dir, mut app, proxy_addr) = start_proxy_with_store(16)?;
    let _ = fetch_via_proxy(proxy_addr, origin_addr, "/full")?;
    let first_id = wait_for_record(&mut app, 0, response_complete)?;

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
    let stream_id = wait_for_record(&mut app, 0, |record| {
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
    let _ = wait_for_record(&mut app, 0, response_complete)?;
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
        serve_text_response(&mut conn, &big)
    });

    let (_dir, mut app, proxy_addr) = start_proxy_with_store(0)?;
    let _ = fetch_via_proxy(proxy_addr, origin_addr, "/gap")?;
    let gap_id = wait_for_record(&mut app, 0, response_complete)?;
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
        serve_text_response(&mut conn, &huge)
    });

    let (_dir, mut app, proxy_addr) = start_proxy_with_store(16)?;
    app.context.enable_accesskit();
    let _ = fetch_via_proxy(proxy_addr, origin_addr, "/huge")?;
    let huge_id = wait_for_record(&mut app, 0, response_complete)?;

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
