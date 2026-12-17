use super::*;
use crate::AppAction;
use crate::detail::detail_tabs::DetailTab;
use crate::detail::detail_view::{DetailView, DetailWidgets};
use crate::dialogs::body_saving::BodySaving;
use crate::workbench::table_rows::has_visible_text;
use http::{Method, StatusCode};
use http_inspector_app::content::format::ViewMode;
use http_inspector_app::exchange::{
    ExchangeBuilder, FrameDirection, FrameKind, MAX_FRAMES, ResponseFixture, WebSocketFrame,
    websocket_exchange_fixture,
};

fn sample_frames() -> Vec<WebSocketFrame> {
    let mut normal_close = 1000u16.to_be_bytes().to_vec();
    normal_close.extend_from_slice(b"bye");
    let mut abnormal_close = 1008u16.to_be_bytes().to_vec();
    abnormal_close.extend_from_slice(b"policy");
    vec![
        WebSocketFrame::new(
            FrameDirection::ClientToUpstream,
            FrameKind::Text,
            true,
            false,
            5,
            b"hello".to_vec(),
        ),
        WebSocketFrame::new(
            FrameDirection::UpstreamToClient,
            FrameKind::Binary,
            true,
            false,
            1024,
            vec![0xde, 0xad, 0xbe, 0xef],
        ),
        WebSocketFrame::new(
            FrameDirection::UpstreamToClient,
            FrameKind::Text,
            true,
            true,
            64,
            vec![0x01, 0x02],
        ),
        WebSocketFrame::new(
            FrameDirection::ClientToUpstream,
            FrameKind::Ping,
            true,
            false,
            0,
            Vec::new(),
        ),
        WebSocketFrame::new(
            FrameDirection::ClientToUpstream,
            FrameKind::Close,
            true,
            false,
            u64::try_from(normal_close.len()).unwrap_or(0),
            normal_close,
        ),
        WebSocketFrame::new(
            FrameDirection::UpstreamToClient,
            FrameKind::Close,
            true,
            false,
            u64::try_from(abnormal_close.len()).unwrap_or(0),
            abnormal_close,
        ),
    ]
}

fn viewport_input(events: Vec<egui::Event>) -> egui::RawInput {
    egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(520.0, 320.0),
        )),
        events,
        ..Default::default()
    }
}

fn render_panel(
    ctx: &egui::Context,
    panel: &mut WebSocketPanel,
    record: &Exchange,
    lang: Language,
    events: Vec<egui::Event>,
) -> egui::FullOutput {
    let mut output = ctx.run_ui(viewport_input(events), |ui| {
        egui::CentralPanel::default().show(ui, |ui| {
            let _ = panel.show(ui, record, true, lang);
        });
    });
    output.textures_delta.clear();
    output
}

fn option_labels(output: &egui::FullOutput) -> Result<Vec<(String, Option<bool>)>, &'static str> {
    let tree = output
        .platform_output
        .accesskit_update
        .as_ref()
        .ok_or("missing accessibility tree")?;
    Ok(tree
        .nodes
        .iter()
        .filter(|(_, node)| node.role() == egui::Role::ListBoxOption)
        .map(|(_, node)| {
            (
                node.label().unwrap_or_default().to_owned(),
                node.is_selected(),
            )
        })
        .collect())
}

fn label_values(output: &egui::FullOutput) -> Result<Vec<String>, &'static str> {
    let tree = output
        .platform_output
        .accesskit_update
        .as_ref()
        .ok_or("missing accessibility tree")?;
    Ok(tree
        .nodes
        .iter()
        .filter(|(_, node)| node.role() == egui::Role::Label)
        .filter_map(|(_, node)| node.value().map(str::to_owned))
        .collect())
}

fn key_press(key: Key) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    }
}

#[test]
fn renders_mixed_frames_in_english_and_korean() -> Result<(), Box<dyn std::error::Error>> {
    let record = websocket_exchange_fixture("http://example.test/ws", sample_frames(), None, true);
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut panel = WebSocketPanel::default();

    let en = render_panel(&ctx, &mut panel, &record, Language::English, Vec::new());
    let rows = option_labels(&en)?;
    assert_eq!(rows.len(), 6);
    for expected in [
        "Sent · Text · 5 B · hello",
        "Received · Binary · 1.0 KiB · Binary",
        "Received · Text · 64 B · Compressed",
        "Sent · Ping · 0 B · —",
        "Sent · Close · 5 B · 1000 bye",
        "Received · Close · 8 B · 1008 policy",
    ] {
        assert!(
            rows.iter().any(|(label, _)| label.contains(expected)),
            "missing english row containing {expected:?} in {rows:?}"
        );
    }

    let ko = render_panel(&ctx, &mut panel, &record, Language::Korean, Vec::new());
    let ko_rows = option_labels(&ko)?;
    for expected in ["보냄 · Text · 5 B · hello", "받음 · Text · 64 B · 압축됨"] {
        assert!(
            ko_rows.iter().any(|(label, _)| label.contains(expected)),
            "missing korean row containing {expected:?} in {ko_rows:?}"
        );
    }
    Ok(())
}

#[test]
fn renders_empty_state_in_both_languages() -> Result<(), Box<dyn std::error::Error>> {
    let record = websocket_exchange_fixture("http://example.test/ws", [], None, false);
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut panel = WebSocketPanel::default();

    let en = render_panel(&ctx, &mut panel, &record, Language::English, Vec::new());
    assert!(label_values(&en)?.contains(&"No frames yet".to_owned()));

    let ko = render_panel(&ctx, &mut panel, &record, Language::Korean, Vec::new());
    assert!(label_values(&ko)?.contains(&"아직 프레임 없음".to_owned()));
    Ok(())
}

#[test]
fn renders_omitted_and_parse_error_notices_and_virtualizes_rows()
-> Result<(), Box<dyn std::error::Error>> {
    let frames = (0..=(MAX_FRAMES + 1)).map(|_| {
        WebSocketFrame::new(
            FrameDirection::ClientToUpstream,
            FrameKind::Ping,
            true,
            false,
            0,
            Vec::new(),
        )
    });
    let record = websocket_exchange_fixture(
        "http://example.test/ws",
        frames,
        Some("unexpected opcode"),
        true,
    );
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut panel = WebSocketPanel::default();

    let en = render_panel(&ctx, &mut panel, &record, Language::English, Vec::new());
    let labels = label_values(&en)?;
    assert!(
        labels.contains(&"Frame parsing stopped: unexpected opcode".to_owned()),
        "labels: {labels:?}"
    );
    assert!(
        labels.contains(&"2 later frames not recorded".to_owned()),
        "labels: {labels:?}"
    );
    // Only rows inside the 320pt viewport are laid out, not all 10,000.
    let visible_options = option_labels(&en)?;
    assert!(
        !visible_options.is_empty() && visible_options.len() < 30,
        "expected virtualized rows, got {}",
        visible_options.len()
    );
    Ok(())
}

#[test]
fn keyboard_navigation_moves_and_clears_selection_when_focused()
-> Result<(), Box<dyn std::error::Error>> {
    let record = websocket_exchange_fixture("http://example.test/ws", sample_frames(), None, true);
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut panel = WebSocketPanel::default();

    // First frame establishes rows; then focus row 0 as if clicked.
    let _ = render_panel(&ctx, &mut panel, &record, Language::English, Vec::new());
    panel.selected_row = Some(0);
    let first_id = row_id(record.id(), 0);
    panel.focused_row = Some(first_id);
    ctx.memory_mut(|memory| memory.request_focus(first_id));
    assert!(panel.has_focus(&ctx));

    let down = render_panel(
        &ctx,
        &mut panel,
        &record,
        Language::English,
        vec![key_press(Key::ArrowDown)],
    );
    assert_eq!(panel.selected_row, Some(1));
    assert!(
        option_labels(&down)?.iter().any(|(label, selected)| {
            label.contains("Received · Binary · 1.0 KiB") && *selected == Some(true)
        }),
        "row 1 should be selected in accesskit tree"
    );

    let end = render_panel(
        &ctx,
        &mut panel,
        &record,
        Language::English,
        vec![key_press(Key::End)],
    );
    assert_eq!(panel.selected_row, Some(5));
    assert!(
        option_labels(&end)?
            .iter()
            .any(|(label, selected)| { label.contains("1008 policy") && *selected == Some(true) }),
        "row 5 should be selected in accesskit tree"
    );

    let up = render_panel(
        &ctx,
        &mut panel,
        &record,
        Language::English,
        vec![key_press(Key::ArrowUp)],
    );
    assert_eq!(panel.selected_row, Some(4));
    assert!(
        option_labels(&up)?
            .iter()
            .any(|(label, selected)| { label.contains("1000 bye") && *selected == Some(true) }),
        "row 4 should be selected in accesskit tree"
    );

    let _ = render_panel(
        &ctx,
        &mut panel,
        &record,
        Language::English,
        vec![key_press(Key::Escape)],
    );
    assert_eq!(panel.selected_row, None);
    assert!(!panel.has_focus(&ctx));
    Ok(())
}

#[test]
fn end_key_scrolls_offscreen_frame_into_view_and_selects_accesskit_row()
-> Result<(), Box<dyn std::error::Error>> {
    let frames = (0..30).map(|index| {
        let payload = format!("frame-{index:02}").into_bytes();
        WebSocketFrame::new(
            FrameDirection::ClientToUpstream,
            FrameKind::Text,
            true,
            false,
            u64::try_from(payload.len()).unwrap_or(0),
            payload,
        )
    });
    let record = websocket_exchange_fixture("http://example.test/ws", frames, None, false);
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut panel = WebSocketPanel::default();

    let first = render_panel(&ctx, &mut panel, &record, Language::English, Vec::new());
    assert!(!has_visible_text(&first, "frame-29"));
    panel.selected_row = Some(0);
    let first_id = row_id(record.id(), 0);
    panel.focused_row = Some(first_id);
    ctx.memory_mut(|memory| memory.request_focus(first_id));
    assert!(panel.has_focus(&ctx));

    let end = render_panel(
        &ctx,
        &mut panel,
        &record,
        Language::English,
        vec![key_press(Key::End)],
    );
    assert_eq!(panel.selected_row, Some(29));
    assert!(
        has_visible_text(&end, "frame-29"),
        "last frame was not painted after scrolling"
    );
    assert!(
        option_labels(&end)?
            .iter()
            .any(|(label, selected)| { label.contains("frame-29") && *selected == Some(true) }),
        "last frame was not selected in AccessKit after scrolling"
    );
    Ok(())
}

#[test]
fn detail_view_falls_back_to_headers_when_record_has_no_websocket()
-> Result<(), Box<dyn std::error::Error>> {
    let plain = ExchangeBuilder::http(Method::GET, "http://example.test/plain")?
        .respond(ResponseFixture::new(StatusCode::OK))?;
    let ctx = egui::Context::default();
    let mut widgets = DetailWidgets::default();
    let body_saving = BodySaving::without_store();
    let save = crate::dialogs::save::SaveControls::new();
    let mut actions = Vec::new();
    let view = DetailView {
        show_selection_hint: true,
        back_to_requests: None,
        record: Some(&plain),
        search: None,
        tab: DetailTab::WebSocket,
        body_mode: ViewMode::Pretty,
        field_menu_enabled: true,
        credentials: None,
        process_filter_active: false,
        body_saving: &body_saving,
        save: &save,
        lang: Language::English,
    };
    let mut output = ctx.run_ui(viewport_input(Vec::new()), |ui| {
        view.show(ui, &mut widgets, true, &mut actions);
    });
    output.textures_delta.clear();
    assert!(
        actions
            .iter()
            .any(|action| matches!(action, AppAction::DetailTab(DetailTab::Headers))),
        "expected fallback to Headers tab"
    );
    Ok(())
}
