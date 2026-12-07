use super::*;
use http_inspector_app::exchange::RecordId;
use http_inspector_ui_model::timeline::TimelineSpan;
use std::time::{Duration, Instant};

fn frame(
    context: &egui::Context,
    widget: &mut OverviewTimelineWidget,
    timeline: &OverviewTimeline,
    selection: Option<TimeRange>,
    time: &mut f64,
    events: Vec<egui::Event>,
) -> (Option<SelectionChange>, egui::Rect) {
    *time += 0.05;
    let mut result = None;
    let mut rect = egui::Rect::NOTHING;
    let input = egui::RawInput {
        time: Some(*time),
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(620.0, 120.0),
        )),
        events,
        ..Default::default()
    };
    let mut output = context.run_ui(input, |ui| {
        rect = egui::Rect::from_min_size(
            ui.cursor().min,
            egui::vec2(ui.available_width(), Layout::TIMELINE_HEIGHT),
        );
        result = widget.show(ui, timeline, selection, Language::English);
    });
    output.textures_delta.clear();
    (result, rect)
}

#[expect(
    clippy::too_many_arguments,
    reason = "the widget, input clock, and two pointer positions form one drag fixture"
)]
fn drag(
    context: &egui::Context,
    widget: &mut OverviewTimelineWidget,
    timeline: &OverviewTimeline,
    selection: Option<TimeRange>,
    time: &mut f64,
    from: egui::Pos2,
    to: egui::Pos2,
) -> Option<TimeRange> {
    let _ = frame(
        context,
        widget,
        timeline,
        selection,
        time,
        vec![egui::Event::PointerMoved(from)],
    );
    let _ = frame(
        context,
        widget,
        timeline,
        selection,
        time,
        vec![egui::Event::PointerButton {
            pos: from,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        }],
    );
    let (moved, _) = frame(
        context,
        widget,
        timeline,
        selection,
        time,
        vec![egui::Event::PointerMoved(to)],
    );
    let selection = moved.map_or(selection, SelectionChange::value);
    let (released, _) = frame(
        context,
        widget,
        timeline,
        selection,
        time,
        vec![egui::Event::PointerButton {
            pos: to,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        }],
    );
    released.map_or(selection, SelectionChange::value)
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "one interaction scenario covers selection, movement, both handles, and reset"
)]
fn drag_selects_moves_resizes_and_clears_range() {
    let context = egui::Context::default();
    let mut widget = OverviewTimelineWidget::default();
    let origin = Instant::now();
    let timeline = OverviewTimeline::from_spans(
        origin,
        &[
            TimelineSpan {
                id: RecordId::new(1),
                start_offset: Duration::from_secs(1),
                duration: Duration::from_secs(2),
                tone: None,
                running: false,
            },
            TimelineSpan {
                id: RecordId::new(2),
                start_offset: Duration::from_secs(3),
                duration: Duration::from_secs(3),
                tone: None,
                running: false,
            },
        ],
    )
    .unwrap_or_else(|| unreachable!("fixture contains spans"));
    let mut time = 0.0;
    let (_, rect) = frame(
        &context,
        &mut widget,
        &timeline,
        None,
        &mut time,
        Vec::new(),
    );
    let point = |second: f32| {
        egui::pos2(
            rect.left() + rect.width() * second / 6.0,
            rect.top() + Layout::TIMELINE_RULER_HEIGHT + 15.0,
        )
    };
    let selected = drag(
        &context,
        &mut widget,
        &timeline,
        None,
        &mut time,
        point(2.0),
        point(4.0),
    )
    .unwrap_or_else(|| unreachable!("drag creates a range"));
    assert!(widget.drag.is_none(), "drag state did not finish");
    assert_eq!(
        selected,
        timeline.range_from_fractions(2.0 / 6.0, 4.0 / 6.0)
    );
    let moved = drag(
        &context,
        &mut widget,
        &timeline,
        Some(selected),
        &mut time,
        point(3.0),
        point(4.0),
    )
    .unwrap_or_else(|| unreachable!("body drag retains range"));
    assert_eq!(moved.duration(), selected.duration());
    assert!(
        (timeline.instant_to_fraction(moved.start()) - 0.5).abs() < 0.01,
        "moved start fraction: {}",
        timeline.instant_to_fraction(moved.start())
    );
    let resized = drag(
        &context,
        &mut widget,
        &timeline,
        Some(moved),
        &mut time,
        point(3.0),
        point(2.0),
    )
    .unwrap_or_else(|| unreachable!("handle drag retains range"));
    assert!((timeline.instant_to_fraction(resized.start()) - 2.0 / 6.0).abs() < 0.01);
    assert_eq!(resized.end(), moved.end());
    let right_resized = drag(
        &context,
        &mut widget,
        &timeline,
        Some(resized),
        &mut time,
        point(5.0),
        point(3.0),
    )
    .unwrap_or_else(|| unreachable!("right handle retains range"));
    assert_eq!(right_resized.start(), resized.start());
    assert!((timeline.instant_to_fraction(right_resized.end()) - 0.5).abs() < 0.01);
    let cleared = drag(
        &context,
        &mut widget,
        &timeline,
        Some(right_resized),
        &mut time,
        point(0.5),
        point(0.5),
    );
    assert!(cleared.is_none());
}
