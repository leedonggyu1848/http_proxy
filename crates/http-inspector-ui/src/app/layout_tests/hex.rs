//! Rendered-layout and performance tests for the virtualized full-body Hex view.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use eframe::egui;
use flate2::{Compression, write::GzEncoder};
use http::header::CONTENT_TYPE;
use http::{HeaderValue, Method, StatusCode};
use http_inspector_app::content::view::VIEW_BODY_LIMIT_BYTES;
use http_inspector_app::exchange::{BodyLifecycle, Exchange, ExchangeBuilder, ResponseFixture};

use super::support::{
    DrawnText, render_frame, run_app_frame, test_app, test_app_with_storage, text_top,
};
use crate::app::{InspectorApp, Layout};
use crate::detail::detail_tabs::DetailTab;
use crate::i18n::{Language, LanguageSettings};

fn start_proxy_with_store(
    limit_mib: u64,
) -> Result<(tempfile::TempDir, InspectorApp, SocketAddr), Box<dyn std::error::Error>> {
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

fn fetch_via_proxy(
    proxy_addr: SocketAddr,
    origin_addr: SocketAddr,
    path: &str,
) -> std::io::Result<usize> {
    let mut stream = TcpStream::connect(proxy_addr)?;
    stream.set_read_timeout(Some(Duration::from_secs(30)))?;
    let request = format!(
        "GET http://{origin_addr}{path} HTTP/1.1\r\nHost: {origin_addr}\r\nConnection: close\r\n\r\n"
    );
    stream.write_all(request.as_bytes())?;
    let mut total = 0_usize;
    let mut buf = vec![0_u8; 64 * 1024];
    loop {
        match stream.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => total += n,
            Err(err) => return Err(err),
        }
    }
    Ok(total)
}

/// Short sleep between polls so waiting tests do not spin a core under load.
#[allow(
    clippy::disallowed_methods,
    reason = "synchronous test polling outside any async runtime"
)]
fn poll_pause() {
    std::thread::sleep(Duration::from_millis(5));
}

/// Waits for the record whose request target ends with `path` to satisfy
/// `ready`. `stage` names the step in the failure message, which also carries
/// the last body lifecycle seen.
fn wait_for_record(
    app: &mut InspectorApp,
    path: &str,
    stage: &str,
    ready: impl Fn(&Exchange) -> bool,
) -> Result<http_inspector_app::exchange::RecordId, Box<dyn std::error::Error>> {
    let deadline = Instant::now() + Duration::from_secs(60);
    let mut last = "record not seen".to_owned();
    loop {
        app.session.service.poll();
        if let Some(record) = app
            .session
            .service
            .records()
            .iter()
            .find(|record| record.request().target().ends_with(path))
        {
            if ready(record) {
                return Ok(record.id());
            }
            last = match record.outcome() {
                http_inspector_app::exchange::Outcome::Response(resp) => {
                    format!("response body lifecycle {:?}", resp.body().lifecycle())
                }
                _ => "no response yet".to_owned(),
            };
        }
        if Instant::now() >= deadline {
            return Err(format!("{path}: stuck at stage {stage:?}; last state: {last}").into());
        }
        poll_pause();
    }
}

fn response_complete(record: &Exchange) -> bool {
    matches!(
        record.outcome(),
        http_inspector_app::exchange::Outcome::Response(resp)
            if resp.body().lifecycle() == BodyLifecycle::Complete
    )
}

fn render_until(app: &mut InspectorApp, label: &str) -> Result<Vec<DrawnText>, String> {
    render_until_matching(
        app,
        |drawn| drawn.iter().any(|item| item.text == label),
        label,
    )
}

fn render_until_matching(
    app: &mut InspectorApp,
    predicate: impl Fn(&[DrawnText]) -> bool,
    description: &str,
) -> Result<Vec<DrawnText>, String> {
    let deadline = Instant::now() + Duration::from_secs(60);
    while Instant::now() < deadline {
        let (drawn, _) = render_frame(app, Layout::WINDOW, Vec::new());
        if predicate(&drawn) {
            return Ok(drawn);
        }
        poll_pause();
    }
    Err(format!("{description} was never satisfied"))
}

fn serve_binary_response(
    conn: &mut TcpStream,
    content_type: &str,
    content_encoding: Option<&str>,
    body: &[u8],
) -> std::io::Result<()> {
    let mut req_buf = [0_u8; 1024];
    let _ = conn.read(&mut req_buf);
    let encoding_line =
        content_encoding.map_or_else(String::new, |enc| format!("Content-Encoding: {enc}\r\n"));
    let header = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\n{encoding_line}Content-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    conn.write_all(header.as_bytes())?;
    conn.write_all(body)?;
    conn.flush()
}

fn hex_viewport_point(drawn: &[DrawnText]) -> Result<egui::Pos2, String> {
    drawn
        .iter()
        .find(|item| item.text.starts_with("00000000"))
        .map(|item| item.rect.center())
        .ok_or_else(|| "missing first hex row 00000000".to_owned())
}

#[test]
fn hex_body_loads_past_8kib_and_scrolls_to_last_row_offset()
-> Result<(), Box<dyn std::error::Error>> {
    let mut payload = vec![0x00_u8; 20 * 1024];
    for (idx, byte) in payload.iter_mut().enumerate() {
        *byte = u8::try_from(idx & 0xff).unwrap_or(0);
    }
    if let Some(tail) = payload.get_mut(20 * 1024 - 16..) {
        tail.copy_from_slice(b"HEX_END_MARKER!\0");
    }

    let listener = TcpListener::bind("127.0.0.1:0")?;
    let origin_addr = listener.local_addr()?;
    let server = std::thread::spawn(move || -> std::io::Result<()> {
        let (mut conn, _) = listener.accept()?;
        serve_binary_response(&mut conn, "application/octet-stream", None, &payload)
    });

    let (_dir, mut app, proxy_addr) = start_proxy_with_store(16)?;
    let _ = fetch_via_proxy(proxy_addr, origin_addr, "/binary-20k.bin")?;
    let record_id = wait_for_record(
        &mut app,
        "/binary-20k.bin",
        "response complete",
        response_complete,
    )?;

    app.requests.selected = Some(record_id);
    app.detail.tab = DetailTab::Body;

    // Frame 1 starts the background read and displays the loading line.
    let (frame1, _) = render_frame(&mut app, Layout::WINDOW, Vec::new());
    text_top(&frame1, "Loading full body…")?;

    // Settle without truncation warning, then scroll to the last row (00004ff0).
    let settled = render_until_matching(
        &mut app,
        |drawn| {
            !drawn.iter().any(|item| item.text == "Loading full body…")
                && drawn.iter().any(|item| item.text.starts_with("00000000"))
        },
        "settled hex view at top",
    )?;
    assert!(
        text_top(&settled, "Showing the first 8 KiB captured").is_err(),
        "complete binary body from store must not show 8 KiB truncation warning"
    );

    let pointer = hex_viewport_point(&settled)?;
    let wheel = egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, -100_000.0),
        modifiers: egui::Modifiers::NONE,
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Unknown,
    };
    let mut bottom = Vec::new();
    for _ in 0..4 {
        let (frame, _) = render_frame(
            &mut app,
            Layout::WINDOW,
            vec![egui::Event::PointerMoved(pointer), wheel.clone()],
        );
        bottom = frame;
    }
    assert!(
        bottom
            .iter()
            .any(|item| item.text.starts_with("00004ff0") && item.text.contains("HEX_END_MARKER!.")),
        "expected last row 00004ff0 with tail marker after scrolling, got: {:?}",
        bottom.iter().map(|item| &item.text).collect::<Vec<_>>()
    );

    app.session.service.stop_proxy();
    let _ = server.join();
    Ok(())
}

#[test]
fn hex_body_shows_as_received_gzip_bytes_without_decompressing()
-> Result<(), Box<dyn std::error::Error>> {
    // High-entropy binary payload so the gzipped wire representation also exceeds 8 KiB.
    let mut raw = vec![0_u8; 16 * 1024];
    let mut state: u32 = 0x1234_5678;
    for byte in &mut raw {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        *byte = u8::try_from((state >> 24) & 0xff).unwrap_or(0);
    }
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(&raw)?;
    let compressed = encoder.finish()?;
    assert!(compressed.len() > 8 * 1024);
    assert_eq!(compressed.get(..2), Some([0x1f_u8, 0x8b].as_slice()));

    let listener = TcpListener::bind("127.0.0.1:0")?;
    let origin_addr = listener.local_addr()?;
    let server = std::thread::spawn(move || -> std::io::Result<()> {
        let (mut conn, _) = listener.accept()?;
        serve_binary_response(
            &mut conn,
            "application/octet-stream",
            Some("gzip"),
            &compressed,
        )
    });

    let (_dir, mut app, proxy_addr) = start_proxy_with_store(16)?;
    let _ = fetch_via_proxy(proxy_addr, origin_addr, "/binary.bin.gz")?;
    let record_id = wait_for_record(
        &mut app,
        "/binary.bin.gz",
        "response complete",
        response_complete,
    )?;

    app.requests.selected = Some(record_id);
    app.detail.tab = DetailTab::Body;

    let drawn = render_until_matching(
        &mut app,
        |drawn| {
            !drawn.iter().any(|item| item.text == "Loading full body…")
                && drawn
                    .iter()
                    .any(|item| item.text == "As received (Content-Encoding not removed)")
                && drawn
                    .iter()
                    .any(|item| item.text.starts_with("00000000  1f 8b"))
        },
        "as-received gzip hex view",
    )?;
    assert!(text_top(&drawn, "Showing the first 8 KiB captured").is_err());

    app.layout.language = LanguageSettings::fixed(Language::Korean);
    render_until(&mut app, "수신 원본 그대로 (Content-Encoding 제거 전)")?;

    app.session.service.stop_proxy();
    let _ = server.join();
    Ok(())
}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "one end-to-end scenario per lifecycle"
)]
fn hex_body_distinguishes_streaming_store_gap_preview_only_and_interrupted()
-> Result<(), Box<dyn std::error::Error>> {
    // 1. Streaming binary body stays on preview and reloads full body after completion.
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let origin_addr = listener.local_addr()?;
    let (gate_tx, gate_rx) = mpsc::channel::<()>();
    let server = std::thread::spawn(move || -> std::io::Result<()> {
        let (mut conn, _) = listener.accept()?;
        let mut req_buf = [0_u8; 1024];
        let _ = conn.read(&mut req_buf);
        let head = b"\x00\x01\x02\x03STREAM_BIN_HEAD";
        let mut tail = vec![0x42_u8; 12 * 1024];
        if let Some(end) = tail.get_mut(12 * 1024 - 16..) {
            end.copy_from_slice(b"STREAM_BIN_END!\0");
        }
        let header = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            head.len() + tail.len()
        );
        conn.write_all(header.as_bytes())?;
        conn.write_all(head)?;
        conn.flush()?;
        // Held until the test opens the gate (or drops the sender on failure).
        let _ = gate_rx.recv();
        conn.write_all(&tail)?;
        conn.flush()
    });

    let (_dir, mut app, proxy_addr) = start_proxy_with_store(16)?;
    let client =
        std::thread::spawn(move || fetch_via_proxy(proxy_addr, origin_addr, "/stream.bin"));
    let stream_id = wait_for_record(
        &mut app,
        "/stream.bin",
        "first streamed snapshot",
        |record| {
            matches!(
                record.outcome(),
                http_inspector_app::exchange::Outcome::Response(resp)
                    if resp.body().snapshot().is_some_and(|snap| !snap.bytes().is_empty())
            )
        },
    )?;
    app.requests.selected = Some(stream_id);
    app.detail.tab = DetailTab::Body;
    render_until(&mut app, "Still receiving; showing what arrived")?;

    let _ = gate_tx.send(());
    let _ = client.join();
    wait_for_record(
        &mut app,
        "/stream.bin",
        "streamed response complete",
        response_complete,
    )?;
    let settled = render_until_matching(
        &mut app,
        |drawn| {
            !drawn
                .iter()
                .any(|item| item.text == "Still receiving; showing what arrived")
                && !drawn.iter().any(|item| item.text == "Loading full body…")
                && drawn.iter().any(|item| item.text.starts_with("00000000"))
        },
        "streamed hex reloaded after completion",
    )?;
    assert!(text_top(&settled, "Showing the first 8 KiB captured").is_err());
    app.session.service.stop_proxy();
    let _ = server.join();

    // 2. Store gap (0 MiB session limit -> StoreGap::SessionLimit) in EN & KO.
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let origin_addr = listener.local_addr()?;
    let gap_body = vec![0xfe_u8; 16 * 1024];
    let server = std::thread::spawn(move || -> std::io::Result<()> {
        let (mut conn, _) = listener.accept()?;
        serve_binary_response(&mut conn, "application/octet-stream", None, &gap_body)
    });
    let (_dir, mut gap_app, proxy_addr) = start_proxy_with_store(0)?;
    let _ = fetch_via_proxy(proxy_addr, origin_addr, "/gap.bin")?;
    let gap_id = wait_for_record(
        &mut gap_app,
        "/gap.bin",
        "gap response complete",
        response_complete,
    )?;
    gap_app.requests.selected = Some(gap_id);
    gap_app.detail.tab = DetailTab::Body;
    render_until(
        &mut gap_app,
        "Showing what the body store kept: the body store reached its session limit",
    )?;
    gap_app.layout.language = LanguageSettings::fixed(Language::Korean);
    render_until(
        &mut gap_app,
        "본문 저장소에 보관된 부분만 표시: 본문 저장소가 세션 한도에 도달했습니다",
    )?;
    gap_app.session.service.stop_proxy();
    let _ = server.join();

    // 3. Without a body store: > 8 KiB shows PreviewOnly, Interrupted shows Ended.
    let mut no_store = test_app(egui::Context::default());
    no_store.detail.tab = DetailTab::Body;
    let preview_only = ExchangeBuilder::http(Method::GET, "http://fixture.test/preview.bin")?
        .respond(
            ResponseFixture::new(StatusCode::OK)
                .header(
                    CONTENT_TYPE,
                    HeaderValue::from_static("application/octet-stream"),
                )
                .body(vec![0xab_u8; 12 * 1024], BodyLifecycle::Complete),
        )?;
    let interrupted = ExchangeBuilder::http(Method::GET, "http://fixture.test/ended.bin")?
        .respond(
            ResponseFixture::new(StatusCode::OK)
                .header(
                    CONTENT_TYPE,
                    HeaderValue::from_static("application/octet-stream"),
                )
                .body(vec![0x00_u8, 0x01, 0x02, 0x03], BodyLifecycle::Interrupted),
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

#[cfg(target_os = "linux")]
fn read_proc_status_kib(field: &str) -> Option<u64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix(field) {
            return rest.split_whitespace().next()?.parse::<u64>().ok();
        }
    }
    None
}

#[test]
#[ignore = "manual performance measurement; run in release mode with --ignored --nocapture"]
#[allow(
    clippy::print_stderr,
    clippy::too_many_lines,
    clippy::cast_precision_loss,
    reason = "manual performance measurement output"
)]
fn measure_hex_64mib_scroll_frame_time_and_rss() -> Result<(), Box<dyn std::error::Error>> {
    let payload_len = VIEW_BODY_LIMIT_BYTES;
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let origin_addr = listener.local_addr()?;
    let server = std::thread::spawn(move || -> std::io::Result<()> {
        let (mut conn, _) = listener.accept()?;
        let mut req_buf = [0_u8; 1024];
        let _ = conn.read(&mut req_buf);
        let header = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {payload_len}\r\nConnection: close\r\n\r\n"
        );
        conn.write_all(header.as_bytes())?;
        let chunk = vec![0x5a_u8; 64 * 1024];
        let mut remaining = payload_len;
        while remaining > 16 {
            let to_send = (remaining - 16).min(chunk.len());
            conn.write_all(chunk.get(..to_send).unwrap_or(&chunk))?;
            remaining -= to_send;
        }
        conn.write_all(b"HEX_64MIB_TAIL!\0")?;
        conn.flush()
    });

    let (_dir, mut app, proxy_addr) = start_proxy_with_store(128)?;
    let _ = fetch_via_proxy(proxy_addr, origin_addr, "/binary-64m.bin")?;
    let record_id = wait_for_record(
        &mut app,
        "/binary-64m.bin",
        "response complete",
        response_complete,
    )?;

    app.requests.selected = Some(record_id);
    app.detail.tab = DetailTab::Body;

    let load_start = Instant::now();
    let settled = render_until_matching(
        &mut app,
        |drawn| {
            !drawn.iter().any(|item| item.text == "Loading full body…")
                && drawn.iter().any(|item| item.text.starts_with("00000000"))
        },
        "64 MiB hex loaded",
    )?;
    let load_elapsed = load_start.elapsed();
    let pointer = hex_viewport_point(&settled)?;

    let mut time = 0.0;
    let mut samples = Vec::with_capacity(60);
    for step in 0..60 {
        time += 0.016;
        let delta_y = match step % 3 {
            0 => -100_000_000.0,
            1 => 50_000_000.0,
            _ => -50_000_000.0,
        };
        let events = vec![
            egui::Event::PointerMoved(pointer),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, delta_y),
                modifiers: egui::Modifiers::NONE,
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Unknown,
            },
        ];
        let start = Instant::now();
        let _ = run_app_frame(&mut app, Layout::WINDOW, time, events);
        samples.push(start.elapsed());
    }

    // Verify last row offset is drawn when scrolled to the very bottom.
    let wheel_bottom = egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, -100_000_000.0),
        modifiers: egui::Modifiers::NONE,
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Unknown,
    };
    let mut bottom = Vec::new();
    for _ in 0..3 {
        let (drawn, _) = render_frame(
            &mut app,
            Layout::WINDOW,
            vec![egui::Event::PointerMoved(pointer), wheel_bottom.clone()],
        );
        bottom = drawn;
    }
    assert!(
        bottom
            .iter()
            .any(|item| item.text.starts_with("03fffff0") && item.text.contains("HEX_64MIB_TAIL!.")),
        "missing last row 03fffff0 in 64 MiB hex view"
    );

    samples.sort_unstable();
    let ms = |d: Option<&Duration>| d.map_or(0.0, |dur| dur.as_secs_f64() * 1_000.0);
    #[cfg(target_os = "linux")]
    let rss_note = format!(
        "VmHWM={:.1} MiB VmRSS={:.1} MiB",
        read_proc_status_kib("VmHWM:").unwrap_or(0) as f64 / 1024.0,
        read_proc_status_kib("VmRSS:").unwrap_or(0) as f64 / 1024.0,
    );
    #[cfg(not(target_os = "linux"))]
    let rss_note = "RSS unavailable on this OS".to_owned();

    eprintln!(
        "64 MiB Hex scroll measurement ({payload_len} bytes, {} rows):\n  \
         background_load={:.2} ms\n  \
         scroll_frame (60 samples): min={:.3} ms p50={:.3} ms p95={:.3} ms max={:.3} ms\n  \
         memory: {rss_note}",
        payload_len / 16,
        load_elapsed.as_secs_f64() * 1_000.0,
        ms(samples.first()),
        ms(samples.get(30)),
        ms(samples.get(57)),
        ms(samples.last()),
    );

    app.session.service.stop_proxy();
    let _ = server.join();
    Ok(())
}
