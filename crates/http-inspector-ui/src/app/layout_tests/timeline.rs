use super::support::{collect_text_shapes, render_settled, run_app_frame, test_app, text_top};
use crate::app::Layout;
use crate::detail::detail_tabs::DetailTab;
use eframe::egui;
use http::{Method, StatusCode};
use http_inspector_app::analysis::filter::RecordFilter;
use http_inspector_app::analysis::search::{MatchOptions, SearchScope};
use http_inspector_app::exchange::{ExchangeBuilder, ResponseFixture};
use http_inspector_ui_model::timeline::{OverviewTimeline, TimeRange};
use std::time::{Duration, Instant};

#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "ten milliseconds separates two deterministic request start times"
)]
fn timeline_stays_visible_when_time_and_other_filters_hide_all_rows()
-> Result<(), Box<dyn std::error::Error>> {
    let mut app = test_app(egui::Context::default());
    let empty = render_settled(&mut app, Layout::WINDOW);
    assert!(!empty.iter().any(|item| item.text == "0 ms"));

    let first = ExchangeBuilder::http(Method::GET, "http://fixture.test/first")?
        .respond(ResponseFixture::new(StatusCode::OK))?;
    let first_start = first.started();
    let first_id = first.id();
    let _ = app.session.service.records_mut().push(first);
    std::thread::sleep(Duration::from_millis(10));
    let second = ExchangeBuilder::http(Method::GET, "http://fixture.test/second")?
        .respond(ResponseFixture::new(StatusCode::NOT_FOUND))?;
    let second_start = second.started();
    let second_id = second.id();
    let _ = app.session.service.records_mut().push(second);
    assert!(first_start < second_start);

    let timeline = OverviewTimeline::from_exchanges(app.session.records().iter(), Instant::now())
        .ok_or("capture timeline missing")?;
    assert_eq!(timeline.bars().len(), 2);
    app.requests.time_range = Some(TimeRange::new(first_start, first_start));
    assert_eq!(
        app.filtered_records()
            .iter()
            .map(|record| record.id())
            .collect::<Vec<_>>(),
        vec![first_id]
    );

    app.requests.record_filter = RecordFilter::Failures;
    assert!(app.filtered_records().is_empty());
    let drawn = render_settled(&mut app, Layout::WINDOW);
    assert!(drawn.iter().any(|item| item.text == "0 ms"));
    assert!(drawn.iter().any(|item| item.text == "0 of 2 requests"));
    app.requests.record_filter = RecordFilter::All;
    let context = app.context.clone();
    app.requests.search.search_now(
        ("second", SearchScope::All, MatchOptions::default()),
        app.session.records(),
        &context,
    );
    assert!(app.filtered_records().is_empty());
    app.requests.time_range = Some(TimeRange::new(second_start, second_start));
    assert_eq!(
        app.filtered_records()
            .iter()
            .map(|record| record.id())
            .collect::<Vec<_>>(),
        vec![second_id]
    );
    app.requests.clear();
    assert!(app.requests.time_range.is_none());
    Ok(())
}

#[test]
fn timeline_uses_full_width_above_panes_and_hides_on_stacked_detail()
-> Result<(), Box<dyn std::error::Error>> {
    use super::support::text_top;
    let mut app = test_app(egui::Context::default());
    let record = ExchangeBuilder::http(Method::GET, "http://fixture.test/a")?
        .connect_time(Duration::from_millis(20))
        .respond(ResponseFixture::new(StatusCode::OK))?;
    app.requests.selected = Some(record.id());
    app.requests.time_range = Some(TimeRange::new(record.started(), record.started()));
    app.detail.tab = DetailTab::Timing;
    let _ = app.session.service.records_mut().push(record);
    let wide = render_settled(&mut app, Layout::WINDOW);
    let ruler_top = text_top(&wide, "0 ms")?;
    let header_top = text_top(&wide, "Method")?;
    assert!(ruler_top < header_top);
    assert!(wide.iter().any(|item| item.text == "Timing"));
    assert!(wide.iter().any(|item| item.text == "Total"));

    let narrow = render_settled(&mut app, Layout::MIN_WINDOW);
    assert!(narrow.iter().any(|item| item.text == "0 ms"));
    app.layout.stacked.open(app.requests.selected, 0.0);
    let detail = render_settled(&mut app, Layout::MIN_WINDOW);
    assert!(!detail.iter().any(|item| item.text == "0 ms"));
    assert!(detail.iter().any(|item| item.text == "Timing"));
    assert!(detail.iter().any(|item| item.text == "Total"));
    Ok(())
}

fn pointer_frame(
    app: &mut crate::app::InspectorApp,
    time: &mut f64,
    events: Vec<egui::Event>,
) -> egui::FullOutput {
    *time += 0.05;
    run_app_frame(app, Layout::WINDOW, *time, events)
}

fn drag_range(
    app: &mut crate::app::InspectorApp,
    time: &mut f64,
    from: egui::Pos2,
    to: egui::Pos2,
) -> egui::FullOutput {
    pointer_frame(app, time, vec![egui::Event::PointerMoved(from)]);
    pointer_frame(
        app,
        time,
        vec![egui::Event::PointerButton {
            pos: from,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        }],
    );
    pointer_frame(app, time, vec![egui::Event::PointerMoved(to)]);
    pointer_frame(
        app,
        time,
        vec![egui::Event::PointerButton {
            pos: to,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        }],
    )
}

fn click_at(app: &mut crate::app::InspectorApp, time: &mut f64, pos: egui::Pos2) {
    pointer_frame(app, time, vec![egui::Event::PointerMoved(pos)]);
    for pressed in [true, false] {
        pointer_frame(
            app,
            time,
            vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            }],
        );
    }
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "one pointer scenario covers gap selection, reselection, and every reset control"
)]
#[expect(
    clippy::disallowed_methods,
    reason = "short bounded sleeps make two empty time gaps in the captured fixture"
)]
fn empty_gap_can_be_reselected_and_each_reset_preserves_other_filters()
-> Result<(), Box<dyn std::error::Error>> {
    let mut app = test_app(egui::Context::default());
    let first = ExchangeBuilder::http(Method::GET, "http://fixture.test/group/first")?
        .connect_time(Duration::from_millis(2))
        .respond(ResponseFixture::new(StatusCode::BAD_GATEWAY))?;
    let first_start = first.started();
    let _ = app.session.service.records_mut().push(first);
    std::thread::sleep(Duration::from_millis(25));
    let middle = ExchangeBuilder::http(Method::GET, "http://fixture.test/other/middle")?
        .connect_time(Duration::from_millis(2))
        .respond(ResponseFixture::new(StatusCode::OK))?;
    let middle_start = middle.started();
    let _ = app.session.service.records_mut().push(middle);
    std::thread::sleep(Duration::from_millis(25));
    let last = ExchangeBuilder::http(Method::GET, "http://fixture.test/group/last")?
        .connect_time(Duration::from_millis(2))
        .respond(ResponseFixture::new(StatusCode::BAD_GATEWAY))?;
    let last_start = last.started();
    let last_id = last.id();
    let _ = app.session.service.records_mut().push(last);
    app.requests.record_filter = RecordFilter::Responses;
    let context = app.context.clone();
    app.requests.search.search_now(
        ("group", SearchScope::All, MatchOptions::default()),
        app.session.records(),
        &context,
    );
    assert_eq!(app.filtered_records().len(), 2);
    let _ = render_settled(&mut app, Layout::WINDOW);
    let rect = app.timeline.last_rect.ok_or("timeline rectangle missing")?;
    let timeline = OverviewTimeline::from_exchanges(app.session.records().iter(), Instant::now())
        .ok_or("timeline model missing")?;
    let point = |instant: Instant| {
        egui::pos2(
            timeline
                .instant_to_fraction(instant)
                .mul_add(rect.width(), rect.left()),
            rect.top() + Layout::TIMELINE_RULER_HEIGHT + 15.0,
        )
    };
    let gap_start = first_start + Duration::from_millis(6);
    let gap_end = middle_start
        .checked_sub(Duration::from_millis(6))
        .ok_or("middle request started too early")?;
    assert!(gap_start < gap_end);
    let gap_from = point(gap_start);
    let gap_to = point(gap_end);
    let last_from = point(
        last_start
            .checked_sub(Duration::from_millis(1))
            .ok_or("last request started too early")?,
    );
    let last_to = point(last_start + Duration::from_millis(1));
    let mut time = 1.0;

    let gap_frame = drag_range(&mut app, &mut time, gap_from, gap_to);
    assert!(
        app.filtered_records().is_empty(),
        "empty time gap must filter every row"
    );
    let empty = collect_text_shapes(&gap_frame.shapes);
    assert!(
        text_top(&empty, "Tunnels")? >= rect.bottom(),
        "the request pane overlaps the timeline after selecting an empty range"
    );

    let request_frame = drag_range(&mut app, &mut time, last_from, last_to);
    assert_eq!(
        app.filtered_records()
            .iter()
            .map(|record| record.id())
            .collect::<Vec<_>>(),
        vec![last_id]
    );
    let filtered = collect_text_shapes(&request_frame.shapes);
    assert!(
        text_top(&filtered, "Tunnels")? >= rect.bottom(),
        "the request pane overlaps the timeline after selecting a range containing a request"
    );

    click_at(
        &mut app,
        &mut time,
        egui::pos2(rect.left() + 10.0, gap_from.y),
    );
    assert!(app.requests.time_range.is_none());
    assert_eq!(app.filtered_records().len(), 2);
    drag_range(&mut app, &mut time, gap_from, gap_to);
    assert!(app.filtered_records().is_empty());
    let gap_middle = egui::pos2(f32::midpoint(gap_from.x, gap_to.x), gap_from.y);
    click_at(&mut app, &mut time, gap_middle);
    assert!(app.requests.time_range.is_some());
    click_at(&mut app, &mut time, gap_middle);
    assert!(app.requests.time_range.is_none());
    assert_eq!(app.filtered_records().len(), 2);

    drag_range(&mut app, &mut time, gap_from, gap_to);
    assert!(app.filtered_records().is_empty());
    click_at(
        &mut app,
        &mut time,
        egui::pos2(
            rect.right() - Layout::TIMELINE_RESET_WIDTH / 2.0,
            rect.top() + Layout::TIMELINE_RULER_HEIGHT / 2.0,
        ),
    );
    assert!(app.requests.time_range.is_none());
    assert_eq!(app.filtered_records().len(), 2);
    assert_eq!(app.requests.record_filter, RecordFilter::Responses);
    Ok(())
}
