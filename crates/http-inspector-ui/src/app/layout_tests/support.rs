//! Shared fixtures for the layout tests: the test app, frame rendering,
//! and painted-text collection.

use crate::app::{
    DetailState, Dialogs, InspectorApp, LayoutState, MapState, RequestsState, SessionState, fonts,
};
use crate::dialogs::body_saving::BodySaving;
use eframe::egui;
use http_inspector_app::analysis::pipeline::AnalysisPipeline;
use http_inspector_app::analysis::url::{OriginKey, PathSegmentPattern};
use http_inspector_app::analysis::url_map::ViewNodeKey;
use http_inspector_app::exchange::Exchange;
use http_inspector_app::storage::Storage;
use http_inspector_app::test_support::{FIXTURE_HOST, FIXTURE_PORT};
pub(super) use http_inspector_app::test_support::{json_body_exchanges, sample_exchanges};
use std::time::Duration;
use tokio::time::timeout;

pub(super) fn click(app: &mut InspectorApp, size: [f32; 2], pos: egui::Pos2) {
    let mut time = app.context.input(|input| input.time);
    for events in [
        vec![egui::Event::PointerMoved(pos)],
        vec![egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        }],
        vec![egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        }],
        Vec::new(),
    ] {
        time += 0.05;
        let _ = run_app_frame(app, size, time, events);
    }
}

pub(super) fn fixture_origin() -> OriginKey {
    OriginKey::new("http", FIXTURE_HOST, Some(FIXTURE_PORT))
}

pub(super) fn literal_key(segments: &[&str]) -> ViewNodeKey {
    ViewNodeKey {
        origin: fixture_origin(),
        path: segments
            .iter()
            .map(|seg| PathSegmentPattern::Literal((*seg).to_owned()))
            .collect(),
    }
}

#[expect(
    clippy::future_not_send,
    reason = "test helper runs on the current tokio::test task without spawning"
)]
#[expect(
    clippy::disallowed_methods,
    reason = "layout tests wait for endpoint analysis with a bounded timeout"
)]
pub(super) async fn analyzed_app(
    exchanges: Vec<Exchange>,
    language: crate::i18n::Language,
) -> Result<InspectorApp, Box<dyn std::error::Error>> {
    let expected = u64::try_from(exchanges.len())?;
    let context = egui::Context::default();
    let mut app = test_app(context.clone());
    let wake_context = context.clone();
    app.session.service.set_analysis(AnalysisPipeline::start(
        Storage::unavailable().body_source(),
        move || {
            wake_context.request_repaint();
        },
    ));
    for exchange in exchanges {
        let _events = app.session.service.push_record(exchange);
    }
    timeout(Duration::from_secs(5), async {
        while app.session.analysis().endpoint_schemas().version() < expected {
            let _events = app.session.service.poll();
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await?;
    app.layout.main_view = crate::app::MainView::Map;
    app.layout.language = crate::i18n::LanguageSettings::fixed(language);
    app.map.panel.sub_view = super::MapSubView::Tree;
    Ok(app)
}

pub(super) fn detail_items(drawn: &[DrawnText], window_width: f32) -> Vec<&DrawnText> {
    drawn
        .iter()
        .filter(|item| item.rect.left() > window_width * 0.45)
        .collect()
}

pub(super) fn test_app(context: egui::Context) -> InspectorApp {
    test_app_with_storage(context, http_inspector_app::storage::Storage::unavailable())
}

pub(super) fn test_app_with_storage(
    context: egui::Context,
    storage: http_inspector_app::storage::Storage,
) -> InspectorApp {
    fonts::configure_fonts(&context);
    let mut layout = LayoutState::new(&context);
    layout.language = crate::i18n::LanguageSettings::fixed(crate::i18n::Language::English);
    InspectorApp {
        session: SessionState {
            service: http_inspector_app::session::Session::detached(crate::app::MAX_RECORDS),
            body_saving: BodySaving::with_storage(storage),
            error: None,
        },
        requests: RequestsState::new(&context),
        request_table: super::RequestTable::new(),
        timeline: crate::requests::timeline::OverviewTimelineWidget::default(),
        timeline_cache: crate::requests::timeline::TimelineCache::default(),
        detail: DetailState::default(),
        map: MapState::new(),
        dialogs: Dialogs::with_settings(http_inspector_app::settings::Settings::unavailable()),
        layout,
        terminal: crate::terminal::TerminalPanel::default(),
        context,
    }
}

pub(super) struct DrawnText {
    pub(super) text: String,
    pub(super) rect: egui::Rect,
}

pub(super) fn collect_text_shapes(shapes: &[egui::epaint::ClippedShape]) -> Vec<DrawnText> {
    let mut drawn = Vec::new();
    for clipped in shapes {
        let clip = clipped.clip_rect;
        if !clip.is_positive() {
            continue;
        }
        push_shape_text(&clipped.shape, clip, &mut drawn);
    }
    drawn
}

pub(super) fn push_shape_text(shape: &egui::Shape, clip: egui::Rect, out: &mut Vec<DrawnText>) {
    match shape {
        egui::Shape::Text(text) => {
            let raw = text.galley.text().trim();
            if raw.is_empty() {
                return;
            }
            let rect = text.visual_bounding_rect().intersect(clip);
            if rect.width() > 1.0 && rect.height() > 1.0 {
                out.push(DrawnText {
                    text: raw.to_owned(),
                    rect,
                });
            }
        }
        egui::Shape::Vec(items) => {
            for item in items {
                push_shape_text(item, clip, out);
            }
        }
        _ => {}
    }
}

pub(super) fn assert_no_text_overlap(drawn: &[DrawnText], viewport: egui::Rect, label: &str) {
    const TOLERANCE: f32 = 1.5;
    for item in drawn {
        assert!(
            item.rect.left() >= viewport.left() - TOLERANCE
                && item.rect.right() <= viewport.right() + TOLERANCE
                && item.rect.top() >= viewport.top() - TOLERANCE
                && item.rect.bottom() <= viewport.bottom() + TOLERANCE,
            "{label}: text {:?} ({:?}) overflowed viewport {:?}",
            item.text,
            item.rect,
            viewport,
        );
    }
    for (i, first) in drawn.iter().enumerate() {
        for second in drawn.iter().skip(i + 1) {
            let overlap = first.rect.intersect(second.rect);
            assert!(
                overlap.width() <= TOLERANCE || overlap.height() <= TOLERANCE,
                "{label}: overlapping text {:?} ({:?}) and {:?} ({:?}), overlap={:?}",
                first.text,
                first.rect,
                second.text,
                second.rect,
                overlap,
            );
        }
    }
}

// Route test input and shape inspection to the active OS window. The
// default headless backend would paint both windows on top of one another.
fn render_window(app: &mut InspectorApp, mut input: egui::RawInput) -> egui::FullOutput {
    use std::cell::RefCell;
    use std::rc::Rc;

    let ctx = app.context.clone();
    let child = Rc::new(RefCell::new(None));
    if app.dialogs.downloads.visible() {
        ctx.set_embed_viewports(false);
        let target = child.clone();
        let mut child_input = input.clone();
        input.events.clear();
        input.focused = false;
        child_input.focused = true;
        egui::Context::set_immediate_viewport_renderer(move |ctx, viewport| {
            let mut input = child_input.clone();
            input.viewport_id = viewport.ids.this;
            input.viewports.entry(viewport.ids.this).or_default().parent =
                Some(viewport.ids.parent);
            let mut draw = viewport.viewport_ui_cb;
            target.replace(Some(ctx.run_ui(input, |ui| {
                draw(ui);
                let focus = ctx.memory(egui::Memory::focused);
                ctx.data_mut(|data| data.insert_temp(egui::Id::unique("child-focus"), focus));
            })));
        });
    }
    let parent = ctx.run_ui(input, |ui| {
        egui::CentralPanel::default()
            .show(ui, |ui| app.render_ui(ui, &eframe::Frame::_new_kittest()));
    });
    let mut output = child.take().unwrap_or(parent);
    output.textures_delta.clear();
    output
}

pub(super) fn render_frame(
    app: &mut InspectorApp,
    size: [f32; 2],
    events: Vec<egui::Event>,
) -> (Vec<DrawnText>, Duration) {
    let viewport = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(size[0], size[1]));
    let input = egui::RawInput {
        screen_rect: Some(viewport),
        events,
        ..Default::default()
    };
    let output = render_window(app, input);
    let repaint_delay = output
        .viewport_output
        .get(&egui::ViewportId::ROOT)
        .map_or(Duration::MAX, |viewport_out| viewport_out.repaint_delay);
    (collect_text_shapes(&output.shapes), repaint_delay)
}

pub(super) fn hover_text(
    app: &mut InspectorApp,
    size: [f32; 2],
    pos: egui::Pos2,
) -> Vec<DrawnText> {
    let mut time = app.context.input(|input| input.time);
    time += 0.05;
    let _ = run_app_frame(app, size, time, vec![egui::Event::PointerMoved(pos)]);
    time += 1.0;
    let _ = run_app_frame(app, size, time, Vec::new());
    time += 0.05;
    let output = run_app_frame(app, size, time, Vec::new());
    collect_text_shapes(&output.shapes)
}

pub(super) fn render_settled(app: &mut InspectorApp, size: [f32; 2]) -> Vec<DrawnText> {
    let mut drawn = Vec::new();
    for _ in 0..4 {
        let (frame_drawn, _) = render_frame(app, size, Vec::new());
        drawn = frame_drawn;
    }
    drawn
}

pub(super) fn text_left(drawn: &[DrawnText], label: &str) -> Result<f32, String> {
    drawn
        .iter()
        .find(|item| item.text == label)
        .map(|item| item.rect.left())
        .ok_or_else(|| format!("missing {label:?} text"))
}

pub(super) fn run_app_frame(
    app: &mut InspectorApp,
    size: [f32; 2],
    time: f64,
    events: Vec<egui::Event>,
) -> egui::FullOutput {
    let viewport = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(size[0], size[1]));
    let input = egui::RawInput {
        time: Some(time),
        screen_rect: Some(viewport),
        events,
        ..Default::default()
    };
    render_window(app, input)
}

pub(super) fn press_key(app: &mut InspectorApp, size: [f32; 2], time: &mut f64, key: egui::Key) {
    *time += 0.05;
    let _ = run_app_frame(
        app,
        size,
        *time,
        vec![egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }],
    );
}

/// Vertical center of the first drawn text equal to `label`.
pub(super) fn text_center_y(drawn: &[DrawnText], label: &str) -> Result<f32, String> {
    drawn
        .iter()
        .find(|item| item.text == label)
        .map(|item| item.rect.center().y)
        .ok_or_else(|| format!("missing {label:?} text"))
}

/// Top of the first painted text equal to `label`.
pub(super) fn text_top(drawn: &[DrawnText], label: &str) -> Result<f32, String> {
    drawn
        .iter()
        .find(|item| item.text == label)
        .map(|item| item.rect.top())
        .ok_or_else(|| format!("missing {label:?}"))
}

/// Short sleep between polls so waiting tests do not spin a core under load.
#[allow(
    clippy::disallowed_methods,
    reason = "synchronous test polling outside any async runtime"
)]
fn poll_pause() {
    std::thread::sleep(Duration::from_millis(5));
}

/// Starts a loopback proxy backed by a temporary `BodyStore` with `limit_mib`.
pub(super) fn start_proxy_with_store(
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

/// Sends one HTTP/1.1 GET through `proxy_addr` to `origin_addr` and drains the response.
#[allow(
    clippy::disallowed_types,
    reason = "synchronous loopback test client outside any async runtime"
)]
pub(super) fn fetch_via_proxy(
    proxy_addr: std::net::SocketAddr,
    origin_addr: std::net::SocketAddr,
    path: &str,
) -> std::io::Result<usize> {
    use std::io::{Read, Write};
    let mut stream = std::net::TcpStream::connect(proxy_addr)?;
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

/// Serves one HTTP/1.1 200 response with the given content type, optional encoding, and body.
#[allow(
    clippy::disallowed_types,
    reason = "synchronous loopback test origin outside any async runtime"
)]
pub(super) fn serve_response(
    conn: &mut std::net::TcpStream,
    content_type: &str,
    content_encoding: Option<&str>,
    body: &[u8],
) -> std::io::Result<()> {
    use std::io::{Read, Write};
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

/// Waits for the record whose request target ends with `path` to satisfy `ready`.
pub(super) fn wait_for_record(
    app: &mut InspectorApp,
    path: &str,
    stage: &str,
    ready: impl Fn(&http_inspector_app::exchange::Exchange) -> bool,
) -> Result<http_inspector_app::exchange::RecordId, Box<dyn std::error::Error>> {
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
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
        if std::time::Instant::now() >= deadline {
            return Err(format!("{path}: stuck at stage {stage:?}; last state: {last}").into());
        }
        poll_pause();
    }
}

pub(super) fn response_complete(record: &http_inspector_app::exchange::Exchange) -> bool {
    matches!(
        record.outcome(),
        http_inspector_app::exchange::Outcome::Response(resp)
            if resp.body().lifecycle() == http_inspector_app::exchange::BodyLifecycle::Complete
    )
}

/// Renders frames until `label` is drawn, letting background work finish.
pub(super) fn render_until(app: &mut InspectorApp, label: &str) -> Result<Vec<DrawnText>, String> {
    render_until_matching(
        app,
        |drawn| drawn.iter().any(|item| item.text == label),
        label,
    )
}

pub(super) fn render_until_matching(
    app: &mut InspectorApp,
    predicate: impl Fn(&[DrawnText]) -> bool,
    description: &str,
) -> Result<Vec<DrawnText>, String> {
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    while std::time::Instant::now() < deadline {
        let (drawn, _) = render_frame(app, crate::app::Layout::WINDOW, Vec::new());
        if predicate(&drawn) {
            return Ok(drawn);
        }
        poll_pause();
    }
    Err(format!("{description} was never satisfied"))
}
