use std::io::Write as _;

use http::header::{CONTENT_ENCODING, CONTENT_TYPE};
use http::{HeaderValue, Method, StatusCode};
use http_inspector_app::analysis::search::{MatchOptions, SearchScope};
use http_inspector_app::exchange::BodyLifecycle;
use http_inspector_app::exchange::{ExchangeBuilder, ResponseFixture};

use super::*;

#[test]
fn endpoint_evictions_are_marked_as_estimates_even_at_zero() {
    assert_eq!(
        map_retention_label(5, 0, true, Language::English),
        "(5 retained · ≈0 older removed)"
    );
    assert_eq!(
        map_retention_label(5, 2, true, Language::English),
        "(5 retained · ≈2 older removed)"
    );
    assert_eq!(
        map_retention_label(5, 2, false, Language::English),
        "(5 retained · 2 older removed)"
    );
    assert_eq!(
        map_retention_label(5, 0, false, Language::English),
        "(5 matching)"
    );
    assert_eq!(
        map_retention_label(5, 0, false, Language::Korean),
        "(5건 일치)"
    );
}

#[test]
fn empty_list_explains_the_next_step() {
    let address = std::net::SocketAddr::from(([127, 0, 0, 1], 18080));
    assert!(
        empty_list_text(0, Some(address), Language::English).contains("http://127.0.0.1:18080")
    );
    assert!(empty_list_text(0, None, Language::English).contains("stopped"));
    assert!(empty_list_text(3, Some(address), Language::English).contains("match the filter"));
    assert!(empty_list_text(0, Some(address), Language::Korean).contains("http://127.0.0.1:18080"));
    assert!(empty_list_text(0, None, Language::Korean).contains("중지됨"));
}

#[test]
fn request_search_filters_decoded_bodies() -> Result<(), Box<dyn std::error::Error>> {
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(br#"{"error":"Quota Exceeded"}"#)?;
    let gzip = encoder.finish()?;

    let record = ExchangeBuilder::http(Method::POST, "http://api.example.test/submit")?
        .header(
            CONTENT_TYPE,
            HeaderValue::from_static("application/x-www-form-urlencoded"),
        )
        .request_body("orderId=REQ-123", BodyLifecycle::Complete)
        .respond(
            ResponseFixture::new(StatusCode::TOO_MANY_REQUESTS)
                .header(CONTENT_TYPE, HeaderValue::from_static("application/json"))
                .header(CONTENT_ENCODING, HeaderValue::from_static("gzip"))
                .body(gzip, BodyLifecycle::Complete),
        )?;

    let mut records = RecordList::new(4);
    let id = record.id();
    let _evicted = records.push(record);
    let context = egui::Context::default();
    let mut search = RequestSearch::new(&context);
    let options = MatchOptions::default();
    search.search_now(("quota", SearchScope::All, options), &records, &context);
    assert!(search.shows(id));
    search.search_now(
        ("quota exceeded!", SearchScope::All, options),
        &records,
        &context,
    );
    assert!(!search.shows(id));
    search.search_now(("", SearchScope::All, options), &records, &context);
    assert!(search.shows(id));
    Ok(())
}

#[test]
fn request_search_counts_partially_searched_previews() -> Result<(), Box<dyn std::error::Error>> {
    let body = format!(
        "{}tail-word",
        "a".repeat(http_inspector_app::exchange::capture::BODY_PREVIEW_BYTES + 100)
    );
    let record = ExchangeBuilder::http(Method::GET, "http://api.example.test/large")?.respond(
        ResponseFixture::new(StatusCode::OK)
            .header(CONTENT_TYPE, HeaderValue::from_static("text/plain"))
            .body(body, BodyLifecycle::Complete),
    )?;

    let mut records = RecordList::new(4);
    let id = record.id();
    let _evicted = records.push(record);
    let context = egui::Context::default();
    let mut search = RequestSearch::new(&context);
    search.search_now(
        ("tail-word", SearchScope::All, MatchOptions::default()),
        &records,
        &context,
    );
    assert!(!search.shows(id));
    assert_eq!(search.partially_searched(), 1);
    Ok(())
}

#[test]
fn empty_list_copy_requires_running_proxy_and_no_captured_records() {
    let address = SocketAddr::from(([127, 0, 0, 1], 18080));
    assert_eq!(empty_list_copy_address(0, Some(address)), Some(address));
    assert_eq!(empty_list_copy_address(1, Some(address)), None);
    assert_eq!(empty_list_copy_address(0, None), None);
    assert_eq!(empty_list_copy_address(3, Some(address)), None);
}

#[test]
fn empty_list_coverage_notice_requires_captured_records_and_coverage() {
    let coverage = SearchCoverage {
        partial: 2,
        binary: 1,
        undecodable: 0,
    };
    assert_eq!(
        empty_list_coverage_notice(0, Some(coverage), Language::English),
        None
    );
    assert_eq!(empty_list_coverage_notice(3, None, Language::English), None);
    assert_eq!(
        empty_list_coverage_notice(3, Some(SearchCoverage::default()), Language::English),
        None
    );
    assert_eq!(
        empty_list_coverage_notice(3, Some(coverage), Language::English).as_deref(),
        Some("2 bodies were searched only in their first 8 KiB, 1 binary body was skipped.")
    );
    assert_eq!(
        empty_list_coverage_notice(3, Some(coverage), Language::Korean).as_deref(),
        Some("본문 2건은 앞 8 KiB만, 바이너리 1건은 건너뛰고 검색했습니다.")
    );
}

#[test]
fn full_body_action_is_drawn_once_and_clicks_in_empty_and_populated_lists()
-> Result<(), Box<dyn std::error::Error>> {
    use http_inspector_app::storage::Storage;

    let directory = tempfile::tempdir()?;
    let storage = Storage::at(directory.path(), 1, 0);
    for lang in [Language::English, Language::Korean] {
        for has_rows in [false, true] {
            for (running, storage_available) in [(false, false), (false, true), (true, true)] {
                let context = egui::Context::default();
                let (mut requests, records) = deep_search_fixture(&context, has_rows)?;
                if running {
                    assert!(
                        requests
                            .search
                            .start_deep_search(&records, &storage, &context)
                    );
                }
                let analysis = AnalysisPipeline::disabled();
                let view = ListView {
                    requests: &requests,
                    records: &records,
                    analysis: &analysis,
                    proxy: None,
                    saving_body: false,
                    body_storage_available: storage_available,
                    save_directory: "",
                    lang,
                };
                let mut table = RequestTable::new();
                let mut actions = Vec::new();
                let label = if running {
                    lang.shared().cancel
                } else {
                    lang.requests().search_full_bodies
                };
                let mut draw =
                    |events| draw_search_list(&context, &view, &mut table, &mut actions, events);
                let _ = draw(Vec::new());
                let output = draw(Vec::new());
                let buttons: Vec<_> = output
                    .shapes
                    .iter()
                    .filter_map(|clipped| {
                        if let egui::Shape::Text(text) = &clipped.shape {
                            (text.galley.text() == label).then(|| text.visual_bounding_rect())
                        } else {
                            None
                        }
                    })
                    .collect();
                assert_eq!(
                    buttons.len(),
                    1,
                    "{lang:?} rows={has_rows} running={running}"
                );
                let pos = buttons.first().ok_or("missing full-body button")?.center();
                let _ = draw(vec![egui::Event::PointerMoved(pos)]);
                for pressed in [true, false] {
                    let _ = draw(vec![egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    }]);
                }
                if !storage_available {
                    assert!(actions.is_empty());
                    continue;
                }
                assert_eq!(actions.len(), 1);
                assert_eq!(
                    matches!(actions.first(), Some(AppAction::CancelDeepSearch)),
                    running
                );
                assert_ne!(
                    matches!(actions.first(), Some(AppAction::StartDeepSearch)),
                    running
                );
            }
        }
    }
    Ok(())
}

#[test]
fn completed_full_body_search_hides_the_button_until_candidates_change()
-> Result<(), Box<dyn std::error::Error>> {
    use http_inspector_app::storage::Storage;
    use std::time::{Duration, Instant};

    let context = egui::Context::default();
    let (mut requests, mut records) = deep_search_fixture(&context, true)?;
    let directory = tempfile::tempdir()?;
    let storage = Storage::at(directory.path(), 1, 0);
    assert!(
        requests
            .search
            .start_deep_search(&records, &storage, &context)
    );

    let lang = Language::English;
    let summary = i18n::toolbar::deep_search_summary(lang, 0, 0);
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        requests.search.update(&records, &context);
        if requests
            .search
            .status_items(lang)
            .iter()
            .any(|item| item.text == summary)
        {
            break;
        }
        assert!(Instant::now() < deadline, "full-body search did not finish");
        std::thread::yield_now();
    }
    let button_is_drawn = |requests: &RequestsState, records: &RecordList<Exchange>| {
        let analysis = AnalysisPipeline::disabled();
        let view = ListView {
            requests,
            records,
            analysis: &analysis,
            proxy: None,
            saving_body: false,
            body_storage_available: true,
            save_directory: "",
            lang,
        };
        let output = draw_search_list(
            &context,
            &view,
            &mut RequestTable::new(),
            &mut Vec::new(),
            Vec::new(),
        );
        output.shapes.iter().any(|clipped| {
            matches!(&clipped.shape, egui::Shape::Text(text)
                if text.galley.text() == lang.requests().search_full_bodies)
        })
    };
    assert!(!button_is_drawn(&requests, &records));
    assert!(
        !requests
            .search
            .start_deep_search(&records, &storage, &context)
    );

    let _ = records.push(deep_search_miss()?);
    let deadline = Instant::now() + Duration::from_secs(5);
    while !button_is_drawn(&requests, &records) {
        requests.search.update(&records, &context);
        assert!(
            Instant::now() < deadline,
            "new candidate did not restore the button"
        );
        std::thread::yield_now();
    }
    Ok(())
}

fn deep_search_miss() -> Result<Exchange, Box<dyn std::error::Error>> {
    Ok(
        ExchangeBuilder::http(Method::GET, "http://localhost/miss")?.respond(
            ResponseFixture::new(StatusCode::OK).body(
                format!("{}needle", "x".repeat(20 * 1024)),
                BodyLifecycle::Complete,
            ),
        )?,
    )
}

fn deep_search_fixture(
    context: &egui::Context,
    has_rows: bool,
) -> Result<(RequestsState, RecordList<Exchange>), Box<dyn std::error::Error>> {
    let mut records = RecordList::new(3);
    let _ = records.push(deep_search_miss()?);
    if has_rows {
        let _ = records.push(
            ExchangeBuilder::http(Method::GET, "http://localhost/needle")?
                .respond(ResponseFixture::new(StatusCode::OK))?,
        );
    }
    let mut search = RequestSearch::new(context);
    search.search_now(
        ("needle", SearchScope::All, MatchOptions::default()),
        &records,
        context,
    );
    let requests = RequestsState {
        search,
        record_filter: RecordFilter::All,
        selected: None,
        map_path_filter: None,
        process_filter: None,
        map_filter_cache: RecordMatchCache::default(),
        time_range: None,
    };
    Ok((requests, records))
}

fn draw_search_list(
    context: &egui::Context,
    view: &ListView<'_>,
    table: &mut RequestTable,
    actions: &mut Vec<AppAction>,
    events: Vec<egui::Event>,
) -> egui::FullOutput {
    let mut output = context.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1000.0, 500.0),
            )),
            events,
            ..Default::default()
        },
        |ui| {
            let rows = visible_records(
                view.records,
                RecordFilter::All,
                &view.requests.search,
                None,
                None,
            );
            view.header(ui, table, !rows.is_empty(), actions);
            view.table(
                ui,
                table,
                rows,
                super::super::request_table::TableKeys::Disabled,
                actions,
            );
        },
    );
    output.textures_delta.clear();
    output
}
