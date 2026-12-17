use super::*;
use http::{Method, StatusCode};
use http_inspector_app::analysis::filter::RecordList;
use http_inspector_app::exchange::RecordId;
use http_inspector_app::exchange::{ExchangeBuilder, ResponseFixture};
use http_inspector_ui_model::timeline::TimelineSpan;
use std::time::{Duration, Instant};

fn frame(
    context: &egui::Context,
    widget: &mut OverviewTimelineWidget,
    timeline: &OverviewTimeline,
    selection: Option<TimeRange>,
    time: &mut f64,
    events: Vec<egui::Event>,
) -> (Option<SelectionChange>, egui::Rect, egui::CursorIcon) {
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
        let bars = aggregate_bars(timeline, ui.available_width());
        result = widget.show(ui, timeline, &bars, selection, Language::English);
        rect = widget.last_rect.unwrap_or(egui::Rect::NOTHING);
    });
    output.textures_delta.clear();
    (result, rect, output.platform_output.cursor_icon)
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
    let (moved, _, cursor) = frame(
        context,
        widget,
        timeline,
        selection,
        time,
        vec![egui::Event::PointerMoved(to)],
    );
    let expected = if matches!(widget.drag.map(|drag| drag.hit), Some(SelectionHit::Body)) {
        egui::CursorIcon::Grabbing
    } else {
        egui::CursorIcon::ResizeHorizontal
    };
    assert_eq!(cursor, expected);
    let selection = moved.map_or(selection, SelectionChange::value);
    let (released, _, _) = frame(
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
    let (_, rect, _) = frame(
        &context,
        &mut widget,
        &timeline,
        None,
        &mut time,
        Vec::new(),
    );
    assert_eq!(rect.height(), Layout::TIMELINE_MIN_HEIGHT);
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

#[test]
fn cache_tracks_revision_width_and_live_time() -> Result<(), Box<dyn std::error::Error>> {
    let mut records = RecordList::new(2);
    let mut cache = TimelineCache::default();
    let first = ExchangeBuilder::http(Method::GET, "http://fixture.test/one")?
        .respond(ResponseFixture::new(StatusCode::OK))?;
    let _ = records.push(first);
    let now = Instant::now();
    assert!(cache.get(&records, now, 600.0).is_some());
    assert_eq!(cache.rebuilds, 1);
    assert!(
        cache
            .get(&records, now + Duration::from_secs(1), 600.0)
            .is_some()
    );
    assert_eq!(cache.rebuilds, 1);
    let _ = cache.get(&records, now, 640.0);
    assert_eq!(cache.rebuilds, 2);

    let second = ExchangeBuilder::http(Method::GET, "http://fixture.test/two")?
        .respond(ResponseFixture::new(StatusCode::OK))?;
    let _ = records.push(second);
    let _ = cache.get(&records, now, 640.0);
    assert_eq!(cache.rebuilds, 3);
    let third = ExchangeBuilder::http(Method::GET, "http://fixture.test/three")?
        .respond(ResponseFixture::new(StatusCode::OK))?;
    let _ = records.push(third);
    let _ = cache.get(&records, now, 640.0);
    assert_eq!(
        cache.rebuilds, 4,
        "eviction keeps the count but changes the revision"
    );

    records.clear(0);
    assert!(cache.get(&records, now, 640.0).is_none());
    assert_eq!(cache.rebuilds, 5);
    let live = ExchangeBuilder::http(Method::GET, "http://fixture.test/live")?.in_flight()?;
    let _ = records.push(live);
    let (initial, _) = cache
        .get(&records, now, 640.0)
        .ok_or("missing live timeline")?;
    let first_end = initial.total();
    let _ = cache.get(&records, now + Duration::from_millis(100), 640.0);
    assert_eq!(cache.rebuilds, 6);
    let (refreshed, _) = cache
        .get(&records, now + Duration::from_millis(250), 640.0)
        .ok_or("missing refreshed timeline")?;
    let refreshed_end = refreshed.total();
    assert_eq!(cache.rebuilds, 7);
    assert!(refreshed_end > first_end);
    Ok(())
}

#[test]
fn dense_capture_aggregates_to_visible_lanes() {
    let origin = Instant::now();
    let spans: Vec<_> = (0..2_000)
        .map(|id| TimelineSpan {
            id: RecordId::new(id),
            start_offset: Duration::ZERO,
            duration: Duration::from_secs(1),
            tone: None,
            running: false,
        })
        .collect();
    let timeline = OverviewTimeline::from_spans(origin, &spans)
        .unwrap_or_else(|| unreachable!("fixture has spans"));
    assert_eq!(timeline.lane_count(), 2_000);
    assert_eq!(
        OverviewTimelineWidget::height(&timeline),
        Layout::TIMELINE_MAX_HEIGHT
    );
    assert_eq!(timeline.bars().len(), 2_000);
    assert_eq!(aggregate_bars(&timeline, 1_280.0).len(), 16);
}
