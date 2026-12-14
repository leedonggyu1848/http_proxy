use super::super::*;
use crate::detail::body_cache::fixtures::source;
use std::time::Duration;

fn frame(
    ctx: &egui::Context,
    time: f64,
    events: Vec<egui::Event>,
    lines: &[LayoutJob],
) -> (f32, Duration) {
    frame_with_scroll_to(ctx, time, events, lines, None)
}

fn frame_with_scroll_to(
    ctx: &egui::Context,
    time: f64,
    events: Vec<egui::Event>,
    lines: &[LayoutJob],
    scroll_to: Option<usize>,
) -> (f32, Duration) {
    let mut offset = 0.0;
    let pane = Pane {
        side: BodySide::Response,
        record: 527,
        opened: false,
    };
    let mut output = ctx.run_ui(
        egui::RawInput {
            time: Some(time),
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(800.0, 900.0),
            )),
            events,
            ..Default::default()
        },
        |ui| {
            offset = render_numbered_lines(ui, lines, pane, scroll_to)
                .state
                .clamped_offset()
                .y;
        },
    );
    output.textures_delta.clear();
    let repaint_delay = output
        .viewport_output
        .get(&egui::ViewportId::ROOT)
        .map_or(Duration::MAX, |viewport| viewport.repaint_delay);
    (offset, repaint_delay)
}

#[test]
fn dragging_floating_scrollbar_does_not_start_body_autoscroll() {
    let ctx = egui::Context::default();
    let font = egui::TextStyle::Monospace.resolve(&egui::Style::default());
    let lines: Vec<_> = (0..200)
        .map(|number| {
            LayoutJob::simple(
                format!("line {number} {}", "x".repeat(500)),
                font.clone(),
                egui::Color32::WHITE,
                f32::INFINITY,
            )
        })
        .collect();
    let thumb = egui::pos2(100.0, 475.0);
    let below = egui::pos2(100.0, 520.0);
    let _ = frame(&ctx, 0.0, vec![egui::Event::PointerMoved(thumb)], &lines);
    let _ = frame(&ctx, 0.05, vec![button(thumb, true)], &lines);
    let initial = frame(&ctx, 0.10, vec![egui::Event::PointerMoved(below)], &lines).0;
    let later = frame(&ctx, 0.15, Vec::new(), &lines).0;
    assert_eq!(initial, 0.0, "horizontal scrollbar changed vertical offset");
    assert_eq!(later, initial, "scrollbar drag started body autoscroll");
}

#[test]
fn many_numbered_rows_stop_repainting_at_end() {
    let ctx = egui::Context::default();
    let viewport = egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(800.0, 480.0));
    let total_rows = 10_000.0_f32;
    let row_stride = 21.0_f32;
    let content_bottom = viewport.bottom() + 0.25;
    let content_top = total_rows.mul_add(-row_stride, content_bottom);
    let rounded_bottom = total_rows.mul_add(row_stride, content_top);
    assert!(rounded_bottom > viewport.bottom());
    assert!(rounded_bottom - viewport.bottom() <= 0.5);
    let content = egui::Rect::from_min_max(
        egui::pos2(0.0, content_top),
        egui::pos2(800.0, rounded_bottom),
    );
    let below = egui::pos2(100.0, 700.0);
    let mut delay = Duration::ZERO;
    for step in 0..12 {
        let mut output = ctx.run_ui(
            egui::RawInput {
                time: Some(f64::from(step) * 0.05),
                events: if step == 0 {
                    vec![egui::Event::PointerMoved(below)]
                } else {
                    Vec::new()
                },
                ..Default::default()
            },
            |ui| {
                autoscroll::follow_drag(ui, viewport, true, egui::Vec2b::new(false, true), content);
            },
        );
        delay = output
            .viewport_output
            .get(&egui::ViewportId::ROOT)
            .map_or(Duration::MAX, |viewport| viewport.repaint_delay);
        output.textures_delta.clear();
    }
    assert!(
        delay > Duration::ZERO,
        "continued requesting repaint at end"
    );
}

fn button(pos: egui::Pos2, pressed: bool) -> egui::Event {
    egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    }
}

#[test]
fn selecting_numbered_body_beyond_bottom_scrolls_until_release() {
    let ctx = egui::Context::default();
    let font = egui::TextStyle::Monospace.resolve(&egui::Style::default());
    let lines: Vec<_> = (0..200)
        .map(|number| {
            LayoutJob::simple(
                format!("line {number}"),
                font.clone(),
                egui::Color32::WHITE,
                f32::INFINITY,
            )
        })
        .collect();
    let inside = egui::pos2(100.0, 200.0);
    let below = egui::pos2(100.0, 700.0);
    let _ = frame(&ctx, 0.0, vec![egui::Event::PointerMoved(inside)], &lines);
    let _ = frame(&ctx, 0.05, vec![button(inside, true)], &lines);
    let initial = frame(&ctx, 0.10, vec![egui::Event::PointerMoved(below)], &lines).0;
    let mut later = initial;
    for step in 3..12 {
        later = frame(&ctx, f64::from(step) * 0.05, Vec::new(), &lines).0;
    }
    assert!(later > initial, "scroll offset stayed at {initial}");
    let released = frame(&ctx, 0.60, vec![button(below, false)], &lines).0;
    let after_release = frame(&ctx, 0.65, Vec::new(), &lines).0;
    assert_eq!(released, after_release);
}

#[test]
fn numbered_body_stops_repainting_at_the_end() {
    let ctx = egui::Context::default();
    let font = egui::TextStyle::Monospace.resolve(&egui::Style::default());
    let lines: Vec<_> = (0..100)
        .map(|number| {
            LayoutJob::simple(
                format!("line {number}"),
                font.clone(),
                egui::Color32::WHITE,
                f32::INFINITY,
            )
        })
        .collect();
    let inside = egui::pos2(100.0, 200.0);
    let below = egui::pos2(100.0, 700.0);
    let _ = frame(&ctx, 0.0, vec![egui::Event::PointerMoved(inside)], &lines);
    let _ = frame(&ctx, 0.05, vec![button(inside, true)], &lines);
    let _ = frame(&ctx, 0.10, vec![egui::Event::PointerMoved(below)], &lines);
    let mut at_end = 0.0;
    let mut delay = Duration::ZERO;
    for step in 3..100 {
        (at_end, delay) = frame(&ctx, f64::from(step) * 0.05, Vec::new(), &lines);
    }
    let (still_at_end, later_delay) = frame(&ctx, 5.0, Vec::new(), &lines);
    assert_eq!(still_at_end, at_end);
    assert!(
        delay > Duration::ZERO,
        "continued requesting repaint at end"
    );
    assert!(later_delay > Duration::ZERO);
}

#[test]
fn selecting_inline_body_beyond_bottom_scrolls_outer_area() {
    let ctx = egui::Context::default();
    let font = egui::TextStyle::Monospace.resolve(&egui::Style::default());
    let text = "short body line\n".repeat(200);
    let job = LayoutJob::simple(text, font, egui::Color32::WHITE, f32::INFINITY);
    let mut galley = None;
    let mut draw = |time, events| {
        let mut offset = 0.0;
        let mut output = ctx.run_ui(
            egui::RawInput {
                time: Some(time),
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(800.0, 900.0),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                offset = egui::ScrollArea::vertical()
                    .max_height(300.0)
                    .show(ui, |ui| {
                        render_inline(
                            ui,
                            &job,
                            &mut galley,
                            BodySide::Request,
                            Language::English,
                            None,
                        );
                    })
                    .state
                    .clamped_offset()
                    .y;
            },
        );
        output.textures_delta.clear();
        offset
    };
    let inside = egui::pos2(100.0, 100.0);
    let below = egui::pos2(100.0, 500.0);
    let _ = draw(0.0, vec![egui::Event::PointerMoved(inside)]);
    let _ = draw(0.05, vec![button(inside, true)]);
    let initial = draw(0.10, vec![egui::Event::PointerMoved(below)]);
    let mut later = initial;
    for step in 3..12 {
        later = draw(f64::from(step) * 0.05, Vec::new());
    }
    assert!(later > initial, "scroll offset stayed at {initial}");
}

#[test]
fn selecting_virtualized_body_beyond_bottom_advances_visible_rows() -> Result<(), String> {
    let ctx = egui::Context::default();
    let mut cache = BodyViewCache::default();
    let body = "plain row of text 0123456789\n".repeat(2_000);
    let source = source(528, body.as_bytes());
    let mut draw = |time, events| {
        let mut output = ctx.run_ui(
            egui::RawInput {
                time: Some(time),
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(800.0, 900.0),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                let _ = cache.show(ui, &source, ViewMode::Raw, Language::English);
            },
        );
        output.textures_delta.clear();
        match &cache.response.shown {
            Some(Content::Rows(rows)) => Ok(rows.laid_out_rows.start),
            _ => Err("expected virtualized body rows".to_owned()),
        }
    };
    let inside = egui::pos2(100.0, 200.0);
    let below = egui::pos2(100.0, 700.0);
    let _ = draw(0.0, vec![egui::Event::PointerMoved(inside)])?;
    let _ = draw(0.05, vec![button(inside, true)])?;
    let initial = draw(0.10, vec![egui::Event::PointerMoved(below)])?;
    let mut later = initial;
    for step in 3..12 {
        later = draw(f64::from(step) * 0.05, Vec::new())?;
    }
    assert!(later > initial, "visible row stayed at {initial}");
    Ok(())
}
