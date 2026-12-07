use super::support::{render_settled, test_app};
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
