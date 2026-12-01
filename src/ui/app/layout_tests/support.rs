//! Shared fixtures for the layout tests: the test app, frame rendering,
//! painted-text collection, and captured sample exchanges.

use crate::ui::app::{
    AnalysisPipeline, DetailState, Dialogs, InspectorApp, LayoutState, MapState, RequestsState,
    SessionState, fonts,
};
use crate::ui::dialogs::body_saving::BodySaving;
use eframe::egui;
use http_inspector_core::interception::{ProxyConfig, ProxyHandle};
use http_inspector_exchange::Exchange;
use std::time::Duration;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};

pub(super) fn test_app(context: egui::Context) -> InspectorApp {
    fonts::configure_fonts(&context);
    let mut layout = LayoutState::new(&context);
    layout.language = crate::ui::i18n::LanguageSettings::fixed(crate::ui::i18n::Language::English);
    InspectorApp {
        session: SessionState {
            capture: http_inspector_app::capture::Capture::detached(),
            body_saving: BodySaving::without_store(),
            error: None,
        },
        requests: RequestsState::new(&context),
        request_table: super::RequestTable::new(),
        detail: DetailState::default(),
        map: MapState::new(AnalysisPipeline::disabled()),
        dialogs: Dialogs::new(),
        layout,
        terminal: crate::ui::terminal::TerminalPanel::default(),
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
    let mut output = app.context.clone().run_ui(input, |ui| {
        egui::CentralPanel::default().show(ui, |ui| app.render_ui(ui));
    });
    output.textures_delta.clear();
    let repaint_delay = output
        .viewport_output
        .get(&egui::ViewportId::ROOT)
        .map_or(Duration::MAX, |viewport_out| viewport_out.repaint_delay);
    (collect_text_shapes(&output.shapes), repaint_delay)
}

pub(super) fn render_settled(app: &mut InspectorApp, size: [f32; 2]) -> Vec<DrawnText> {
    let mut drawn = Vec::new();
    for _ in 0..4 {
        let (frame_drawn, _) = render_frame(app, size, Vec::new());
        drawn = frame_drawn;
    }
    drawn
}

pub(super) async fn read_head(stream: &mut TcpStream) -> std::io::Result<()> {
    let mut head = Vec::new();
    let mut byte = [0; 1];
    while !head.ends_with(b"\r\n\r\n") {
        stream.read_exact(&mut byte).await?;
        head.extend_from_slice(&byte);
    }
    Ok(())
}

pub(super) async fn capture_sample_exchanges() -> Result<Vec<Exchange>, Box<dyn std::error::Error>>
{
    let upstream = TcpListener::bind("127.0.0.1:0").await?;
    let address = upstream.local_addr()?;
    let mut proxy = ProxyHandle::start(ProxyConfig::loopback(0))?;
    let mut captured = Vec::new();

    let cases: [(&str, &str, &str); 3] = [
        (
            "OPTIONS",
            "/api/v2/users",
            "HTTP/1.1 204 No Content\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        ),
        (
            "POST",
            "/api/v2/orders",
            "HTTP/1.1 201 Created\r\nContent-Type: application/json\r\nContent-Length: 18\r\nConnection: close\r\n\r\n{\"created\":true}\r\n",
        ),
        (
            "GET",
            "/api/v2/users?page=7&filter=active&sort=created_at_desc&token=abcdef0123456789",
            "HTTP/1.1 200 OK\r\nContent-Type: application/json; charset=utf-8\r\nX-Request-Id: req-20261123-abcdef0123456789-extra-long-value\r\nX-Custom-Very-Long-Response-Header-Name: value-spanning-more-than-narrow-detail-pane\r\nCache-Control: no-store, max-age=0\r\nContent-Length: 59\r\nConnection: close\r\n\r\n{\"users\":[{\"id\":1,\"name\":\"Alice\"},{\"id\":2,\"name\":\"Bob\"}]}\r\n",
        ),
    ];

    for (method, path, response) in cases {
        let mut client = TcpStream::connect(proxy.local_addr()).await?;
        let request = format!(
            "{method} http://{address}{path} HTTP/1.1\r\nHost: {address}\r\nX-Custom-Very-Long-Request-Header-Name: long-request-header-value-0123456789abcdef\r\nConnection: close\r\n\r\n"
        );
        client.write_all(request.as_bytes()).await?;
        let (mut server, _) = upstream.accept().await?;
        let record = proxy.receive().await.ok_or("missing captured exchange")?;
        read_head(&mut server).await?;
        server.write_all(response.as_bytes()).await?;
        drop(server);
        let mut sink = Vec::new();
        client.read_to_end(&mut sink).await?;
        while record.outcome().is_in_flight() {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        captured.push(record);
    }

    proxy.stop()?;
    Ok(captured)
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
    let mut output = app.context.clone().run_ui(input, |ui| {
        egui::CentralPanel::default().show(ui, |ui| app.render_ui(ui));
    });
    output.textures_delta.clear();
    output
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
