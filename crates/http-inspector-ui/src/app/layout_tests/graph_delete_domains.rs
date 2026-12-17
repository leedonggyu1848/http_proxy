//! End-to-end graph delete-confirmation tests driven through real pointer and
//! keyboard events: single/multi domain scope, English/Korean copy, Cancel and
//! Escape safety, zero-eligible safety, live HTTP/WebSocket and new-arrival
//! survival, and dangling selection/cache/modal cleanup.

use super::graph_legend::{
    click_point, click_point_with_modifiers, clip_rect_for_text, settle_graph_frames,
};
use super::support::{
    DrawnText, assert_no_text_overlap, collect_text_shapes, run_app_frame, test_app,
};
use crate::app::{InspectorApp, Layout, MainView};
use crate::dialogs::delete_domains::DeleteDomainsDialog;
use crate::i18n::{
    Language, LanguageSettings,
    map::{GraphMenuItem, delete_domains_prompt, graph_menu_label},
};
use crate::map::MapSubView;
use eframe::egui;
use http::header::{ORIGIN, REFERER};
use http::{HeaderValue, Method, StatusCode};
use http_inspector_app::analysis::filter::RecordFilter;
use http_inspector_app::analysis::search::{MatchOptions, SearchScope};
use http_inspector_app::exchange::{
    BodyLifecycle, Exchange, ExchangeBuilder, RecordId, ResponseFixture, websocket_exchange_fixture,
};
use http_inspector_app::session::{DomainDeletePreview, GraphHost};
use http_inspector_ui_model::timeline::TimeRange;
use std::collections::{BTreeSet, HashSet};
use std::time::{Duration, Instant};

type TestResult = Result<(), Box<dyn std::error::Error>>;

const SIZE: [f32; 2] = Layout::WINDOW;

fn completed_request(
    method: Method,
    url: &str,
    referer: Option<&'static str>,
    origin: Option<&'static str>,
) -> Result<Exchange, Box<dyn std::error::Error>> {
    let mut builder = if url.starts_with("https://") {
        ExchangeBuilder::inspected_https(method, url)?
    } else {
        ExchangeBuilder::http(method, url)?
    };
    if let Some(referer) = referer {
        builder = builder.header(REFERER, HeaderValue::from_static(referer));
    }
    if let Some(origin) = origin {
        builder = builder.header(ORIGIN, HeaderValue::from_static(origin));
    }
    Ok(
        builder
            .respond(ResponseFixture::new(StatusCode::OK).body("ok", BodyLifecycle::Complete))?,
    )
}

struct SeededIds {
    app_dash: RecordId,
    api_items: RecordId,
    api_port: RecordId,
    cdn_sdk: RecordId,
    evil_probe: RecordId,
}

fn seeded_session_app(
    lang: Language,
) -> Result<(InspectorApp, SeededIds), Box<dyn std::error::Error>> {
    let mut app = test_app(egui::Context::default());
    app.layout.language = LanguageSettings::fixed(lang);
    app.layout.main_view = MainView::Map;
    app.map.panel.sub_view = MapSubView::Graph;

    let app_dash = completed_request(
        Method::GET,
        "https://app.example.test/dashboard",
        None,
        None,
    )?;
    let app_save = completed_request(
        Method::POST,
        "https://app.example.test/save",
        Some("https://app.example.test/dashboard"),
        None,
    )?;
    let api_items = completed_request(
        Method::GET,
        "https://api.example.test/v1/items",
        Some("https://app.example.test/dashboard"),
        None,
    )?;
    let api_port = completed_request(
        Method::GET,
        "http://api.example.test:8443/health",
        None,
        Some("https://app.example.test"),
    )?;
    let cdn_sdk = completed_request(
        Method::GET,
        "https://cdn.tracker.net/sdk.js",
        Some("https://app.example.test/dashboard"),
        None,
    )?;
    let evil_probe = completed_request(
        Method::GET,
        "https://api.example.test.evil/probe",
        Some("https://api.example.test.evil/index"),
        None,
    )?;

    let ids = SeededIds {
        app_dash: app_dash.id(),
        api_items: api_items.id(),
        api_port: api_port.id(),
        cdn_sdk: cdn_sdk.id(),
        evil_probe: evil_probe.id(),
    };
    for record in [app_dash, app_save, api_items, api_port, cdn_sdk, evil_probe] {
        let _events = app.session.service.push_record(record);
    }
    Ok((app, ids))
}

fn secondary_click(app: &mut InspectorApp, time: &mut f64, pos: egui::Pos2) -> Vec<DrawnText> {
    let button = |pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Secondary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    let mut drawn = Vec::new();
    for events in [
        vec![egui::Event::PointerMoved(pos)],
        vec![button(true)],
        vec![button(false)],
        vec![egui::Event::PointerMoved(pos)],
    ] {
        *time += 0.05;
        drawn = collect_text_shapes(&run_app_frame(app, SIZE, *time, events).shapes);
    }
    drawn
}

fn press_escape(app: &mut InspectorApp, time: &mut f64) -> Vec<DrawnText> {
    for pressed in [true, false] {
        *time += 0.05;
        let _ = run_app_frame(
            app,
            SIZE,
            *time,
            vec![egui::Event::Key {
                key: egui::Key::Escape,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );
    }
    *time += 0.05;
    collect_text_shapes(&run_app_frame(app, SIZE, *time, Vec::new()).shapes)
}

fn settle_text(app: &mut InspectorApp, time: &mut f64) -> Vec<DrawnText> {
    let mut drawn = Vec::new();
    for _ in 0..3 {
        *time += 0.05;
        drawn = collect_text_shapes(&run_app_frame(app, SIZE, *time, Vec::new()).shapes);
    }
    drawn
}

fn click_exact_label(
    app: &mut InspectorApp,
    time: &mut f64,
    drawn: &[DrawnText],
    label: &str,
) -> TestResult {
    let rect = drawn
        .iter()
        .filter(|item| item.text == label)
        .map(|item| item.rect)
        .max_by(|a, b| a.top().total_cmp(&b.top()))
        .ok_or_else(|| format!("missing label {label:?}"))?;
    click_point(app, SIZE, time, rect.center());
    Ok(())
}

fn node_pos(
    app: &mut InspectorApp,
    time: &mut f64,
    anchor: &str,
    host: &str,
) -> Result<egui::Pos2, Box<dyn std::error::Error>> {
    let out = settle_graph_frames(app, SIZE, time, 40);
    let rect = clip_rect_for_text(&out.shapes, anchor).ok_or("missing graph canvas")?;
    app.map
        .panel
        .graph_node_screen_pos(rect, host)
        .ok_or_else(|| format!("missing graph node {host}").into())
}

fn retained_ids(app: &InspectorApp) -> HashSet<RecordId> {
    app.session.records().iter().map(Exchange::id).collect()
}

fn graph_hosts(app: &InspectorApp) -> BTreeSet<String> {
    app.session
        .analysis()
        .url_map()
        .graph()
        .domains()
        .keys()
        .cloned()
        .collect()
}

fn open_delete_modal_for_host(
    app: &mut InspectorApp,
    time: &mut f64,
    lang: Language,
    anchor: &str,
    host: &str,
    count: usize,
) -> Result<Vec<DrawnText>, Box<dyn std::error::Error>> {
    let pos = node_pos(app, time, anchor, host)?;
    let menu = secondary_click(app, time, pos);
    let delete_label = graph_menu_label(lang, GraphMenuItem::DeleteFromSession, count);
    click_exact_label(app, time, &menu, &delete_label)?;
    Ok(settle_text(app, time))
}

fn confirm_single_domain(
    app: &mut InspectorApp,
    time: &mut f64,
    ids: &SeededIds,
    lang: Language,
) -> TestResult {
    app.map.panel.set_host_query("example".to_owned());
    app.map.panel.set_viewport(1.05, egui::vec2(0.02, -0.02));
    app.requests.record_filter = RecordFilter::Responses;
    app.map
        .panel
        .hide_graph_hosts(["api.example.test.evil".to_owned()]);

    let modal =
        open_delete_modal_for_host(app, time, lang, "app.example.test", "api.example.test", 1)?;
    click_exact_label(app, time, &modal, lang.map().delete_from_session_confirm)?;
    let _ = settle_text(app, time);

    assert!(!app.dialogs.delete_domains.is_open());
    let remaining = retained_ids(app);
    assert!(!remaining.contains(&ids.api_items));
    assert!(!remaining.contains(&ids.api_port));
    assert!(remaining.contains(&ids.evil_probe));
    assert!(remaining.contains(&ids.app_dash));
    assert!(!graph_hosts(app).contains("api.example.test"));
    assert!(graph_hosts(app).contains("api.example.test.evil"));
    assert!(app.map.panel.graph_selected_hosts().is_empty());
    assert_eq!(app.map.panel.host_query(), "example");
    assert_eq!(app.map.panel.viewport(), (1.05, egui::vec2(0.02, -0.02)));
    assert_eq!(app.requests.record_filter, RecordFilter::Responses);
    assert_eq!(
        app.map.panel.graph_hidden_hosts(),
        &BTreeSet::from(["api.example.test.evil".to_owned()])
    );
    Ok(())
}

fn confirm_multi_domains(
    app: &mut InspectorApp,
    time: &mut f64,
    ids: &SeededIds,
    lang: Language,
) -> TestResult {
    let app_pos = node_pos(app, time, "app.example.test", "app.example.test")?;
    let cdn_pos = node_pos(app, time, "app.example.test", "cdn.tracker.net")?;
    click_point(app, SIZE, time, app_pos);
    click_point_with_modifiers(app, SIZE, time, cdn_pos, egui::Modifiers::SHIFT);
    let menu = secondary_click(app, time, cdn_pos);
    click_exact_label(
        app,
        time,
        &menu,
        &graph_menu_label(lang, GraphMenuItem::DeleteFromSession, 2),
    )?;
    let modal = settle_text(app, time);
    let expected_prompt = delete_domains_prompt(lang, 2, 3, 0);
    assert!(
        modal
            .iter()
            .any(|item| item.text.contains(&expected_prompt)),
        "{lang:?}: missing {expected_prompt:?}"
    );
    click_exact_label(app, time, &modal, lang.map().delete_from_session_confirm)?;
    let _ = settle_text(app, time);

    assert_eq!(retained_ids(app), HashSet::from([ids.evil_probe]));
    assert_eq!(
        graph_hosts(app),
        BTreeSet::from(["api.example.test.evil".to_owned()])
    );
    assert!(
        app.session
            .analysis()
            .url_map()
            .origins()
            .keys()
            .all(|origin| origin.host() == "api.example.test.evil")
    );
    app.map.panel.sub_view = MapSubView::Tree;
    let tree_drawn = settle_text(app, time);
    assert!(
        !tree_drawn
            .iter()
            .any(|item| item.text.contains("api.example.test") && !item.text.contains(".evil"))
    );
    app.layout.main_view = MainView::Requests;
    let _ = settle_text(app, time);
    assert_eq!(app.filtered_records().len(), 1);
    assert_eq!(
        app.filtered_records().first().map(|record| record.id()),
        Some(ids.evil_probe)
    );
    Ok(())
}

fn confirm_single_and_multi_for_language(lang: Language) -> TestResult {
    let (mut app, ids) = seeded_session_app(lang)?;
    let mut time = 1.0;
    confirm_single_domain(&mut app, &mut time, &ids, lang)?;
    confirm_multi_domains(&mut app, &mut time, &ids, lang)?;
    Ok(())
}

#[test]
fn cancel_and_escape_keep_selection_and_records_in_both_languages() -> TestResult {
    for lang in [Language::English, Language::Korean] {
        let (mut app, ids) = seeded_session_app(lang)?;
        let mut time = 1.0;
        let initial_ids = retained_ids(&app);
        let modal = open_delete_modal_for_host(
            &mut app,
            &mut time,
            lang,
            "app.example.test",
            "api.example.test",
            1,
        )?;
        assert!(app.dialogs.delete_domains.is_open(), "{lang:?}");
        let expected_prompt = delete_domains_prompt(lang, 1, 2, 0);
        assert!(
            modal
                .iter()
                .any(|item| item.text.contains(&expected_prompt)),
            "{lang:?}: missing {expected_prompt:?}"
        );
        assert!(
            modal.iter().any(|item| item.text == "api.example.test"),
            "{lang:?}: missing exact host"
        );
        assert!(
            modal
                .iter()
                .any(|item| item.text == lang.map().delete_from_session_heading),
            "{lang:?}: missing modal heading"
        );

        let _ = press_escape(&mut app, &mut time);
        assert!(!app.dialogs.delete_domains.is_open(), "{lang:?}");
        assert_eq!(retained_ids(&app), initial_ids, "{lang:?}");
        assert_eq!(
            app.map.panel.graph_selected_hosts(),
            &BTreeSet::from(["api.example.test".to_owned()]),
            "{lang:?}: Escape must keep graph selection"
        );

        let modal = open_delete_modal_for_host(
            &mut app,
            &mut time,
            lang,
            "app.example.test",
            "api.example.test",
            1,
        )?;
        assert!(app.dialogs.delete_domains.is_open(), "{lang:?}");
        click_exact_label(&mut app, &mut time, &modal, lang.shared().cancel)?;
        let _ = settle_text(&mut app, &mut time);
        assert!(!app.dialogs.delete_domains.is_open(), "{lang:?}");
        assert_eq!(retained_ids(&app), initial_ids, "{lang:?}");
        assert!(retained_ids(&app).contains(&ids.api_items));
        assert!(retained_ids(&app).contains(&ids.api_port));
    }
    Ok(())
}

#[test]
fn confirm_single_and_multi_domains_updates_requests_map_and_graph() -> TestResult {
    for lang in [Language::English, Language::Korean] {
        confirm_single_and_multi_for_language(lang)?;
    }
    Ok(())
}

#[test]
fn live_http_websocket_and_new_arrivals_survive_frozen_snapshot_confirm() -> TestResult {
    let mut app = test_app(egui::Context::default());
    app.layout.language = LanguageSettings::fixed(Language::English);
    app.layout.main_view = MainView::Map;
    app.map.panel.sub_view = MapSubView::Graph;

    let root_done = completed_request(Method::GET, "https://app.example.test/", None, None)?;
    let api_done = completed_request(
        Method::GET,
        "https://api.example.test/completed",
        Some("https://app.example.test/"),
        None,
    )?;
    let api_live_http =
        ExchangeBuilder::inspected_https(Method::GET, "https://api.example.test/live")?
            .header(
                REFERER,
                HeaderValue::from_static("https://app.example.test/"),
            )
            .in_flight()?;
    let api_live_ws = websocket_exchange_fixture("http://api.example.test/ws", [], None, false);

    let done_id = api_done.id();
    let live_http_id = api_live_http.id();
    let live_ws_id = api_live_ws.id();
    let app_id = root_done.id();
    for record in [root_done, api_done, api_live_http, api_live_ws] {
        let _events = app.session.service.push_record(record);
    }

    let mut time = 1.0;
    let modal = open_delete_modal_for_host(
        &mut app,
        &mut time,
        Language::English,
        "app.example.test",
        "api.example.test",
        1,
    )?;
    let preview = app
        .dialogs
        .delete_domains
        .preview()
        .ok_or("missing preview snapshot")?;
    assert_eq!(preview.record_ids, vec![done_id]);
    assert_eq!(preview.skipped_live, 2);
    let expected = delete_domains_prompt(Language::English, 1, 1, 2);
    assert!(modal.iter().any(|item| item.text.contains(&expected)));

    let api_arrived = completed_request(
        Method::GET,
        "https://api.example.test/arrived-after-menu",
        Some("https://app.example.test/"),
        None,
    )?;
    let arrived_id = api_arrived.id();
    let _events = app.session.service.push_record(api_arrived);

    click_exact_label(
        &mut app,
        &mut time,
        &modal,
        Language::English.map().delete_from_session_confirm,
    )?;
    let _ = settle_text(&mut app, &mut time);

    let remaining = retained_ids(&app);
    assert!(!remaining.contains(&done_id));
    assert!(remaining.contains(&live_http_id));
    assert!(remaining.contains(&live_ws_id));
    assert!(remaining.contains(&arrived_id));
    assert!(remaining.contains(&app_id));
    assert!(graph_hosts(&app).contains("api.example.test"));
    assert_eq!(
        app.map.panel.graph_selected_hosts(),
        &BTreeSet::from(["api.example.test".to_owned()])
    );

    app.confirm_delete_domains(true);
    assert_eq!(retained_ids(&app), remaining);
    Ok(())
}

#[test]
fn zero_eligible_disables_delete_and_cancels_safely() -> TestResult {
    let mut app = test_app(egui::Context::default());
    app.layout.language = LanguageSettings::fixed(Language::English);
    app.layout.main_view = MainView::Map;
    app.map.panel.sub_view = MapSubView::Graph;

    let app_done = completed_request(Method::GET, "https://app.example.test/", None, None)?;
    let only_live =
        ExchangeBuilder::inspected_https(Method::GET, "https://live.example.test/stream")?
            .header(
                REFERER,
                HeaderValue::from_static("https://app.example.test/"),
            )
            .in_flight()?;
    let live_id = only_live.id();
    for record in [app_done, only_live] {
        let _events = app.session.service.push_record(record);
    }

    let mut time = 1.0;
    let modal = open_delete_modal_for_host(
        &mut app,
        &mut time,
        Language::English,
        "app.example.test",
        "live.example.test",
        1,
    )?;
    let expected = delete_domains_prompt(Language::English, 1, 0, 1);
    assert!(modal.iter().any(|item| item.text.contains(&expected)));

    click_exact_label(
        &mut app,
        &mut time,
        &modal,
        Language::English.map().delete_from_session_confirm,
    )?;
    let _ = settle_text(&mut app, &mut time);
    assert!(app.dialogs.delete_domains.is_open());
    assert!(retained_ids(&app).contains(&live_id));

    let _ = press_escape(&mut app, &mut time);
    assert!(!app.dialogs.delete_domains.is_open());
    assert!(retained_ids(&app).contains(&live_id));
    Ok(())
}

fn open_replay_on(app: &mut InspectorApp, id: RecordId) -> TestResult {
    let record = app
        .session
        .service
        .record(id)
        .cloned()
        .ok_or("missing record for replay")?;
    app.requests.selected = Some(id);
    app.detail.open_replay(record)?;
    Ok(())
}

fn open_hls_on(app: &mut InspectorApp, id: RecordId) -> TestResult {
    let context = app.context.clone();
    let record = app
        .session
        .service
        .record(id)
        .cloned()
        .ok_or("missing record for hls")?;
    app.dialogs.hls.open(
        record,
        app.session.records().iter().cloned().collect(),
        app.session.body_saving.storage().clone(),
        &context,
    );
    Ok(())
}

fn open_dash_on(app: &mut InspectorApp, id: RecordId) -> TestResult {
    let context = app.context.clone();
    let record = app
        .session
        .service
        .record(id)
        .cloned()
        .ok_or("missing record for dash")?;
    app.dialogs.dash.open(
        record,
        app.session.records().iter().cloned().collect(),
        app.session.body_saving.storage().clone(),
        &context,
    );
    Ok(())
}

#[test]
fn deletion_cleans_dangling_selection_caches_and_modals_while_preserving_unrelated() -> TestResult {
    let (mut app, ids) = seeded_session_app(Language::English)?;
    let context = app.context.clone();
    let mut time = 1.0;

    app.layout.main_view = MainView::Requests;
    app.requests.selected = Some(ids.api_items);
    app.requests.search.search_now(
        ("ok", SearchScope::All, MatchOptions::default()),
        app.session.records(),
        &context,
    );
    let now = Instant::now();
    app.requests.time_range = Some(TimeRange::new(now, now + Duration::from_secs(60)));
    let _ = settle_text(&mut app, &mut time);

    app.layout.main_view = MainView::Map;
    let modal = open_delete_modal_for_host(
        &mut app,
        &mut time,
        Language::English,
        "app.example.test",
        "api.example.test",
        1,
    )?;
    open_replay_on(&mut app, ids.api_items)?;
    assert!(app.detail.replay_is_open());
    click_exact_label(
        &mut app,
        &mut time,
        &modal,
        Language::English.map().delete_from_session_confirm,
    )?;
    let _ = settle_text(&mut app, &mut time);

    assert_eq!(app.requests.selected, None);
    assert!(!app.detail.replay_is_open());
    assert!(app.requests.time_range.is_some());
    assert!(!app.requests.search.shows(ids.api_items));
    assert!(!retained_ids(&app).contains(&ids.api_items));

    // Delete cdn.tracker.net while selection and replay point at unrelated app_dash.
    let modal = open_delete_modal_for_host(
        &mut app,
        &mut time,
        Language::English,
        "app.example.test",
        "cdn.tracker.net",
        1,
    )?;
    open_replay_on(&mut app, ids.app_dash)?;
    click_exact_label(
        &mut app,
        &mut time,
        &modal,
        Language::English.map().delete_from_session_confirm,
    )?;
    let _ = settle_text(&mut app, &mut time);

    assert_eq!(app.requests.selected, Some(ids.app_dash));
    assert!(app.detail.replay_is_open());
    assert!(app.requests.time_range.is_some());
    assert!(!retained_ids(&app).contains(&ids.cdn_sdk));
    assert!(retained_ids(&app).contains(&ids.app_dash));
    Ok(())
}

#[test]
fn deletion_closes_hls_modal_only_when_it_owns_a_deleted_record() -> TestResult {
    let (mut app, ids) = seeded_session_app(Language::English)?;
    let context = app.context.clone();

    open_hls_on(&mut app, ids.api_items)?;
    assert_eq!(app.dialogs.hls.source_record_id(), Some(ids.api_items));
    app.handle_map_action(
        &context,
        crate::map::MapAction::RequestDeleteDomains(BTreeSet::from(
            ["api.example.test".to_owned()],
        )),
    );
    app.confirm_delete_domains(true);
    assert!(!app.dialogs.hls.is_open());

    open_hls_on(&mut app, ids.app_dash)?;
    app.handle_map_action(
        &context,
        crate::map::MapAction::RequestDeleteDomains(BTreeSet::from(["cdn.tracker.net".to_owned()])),
    );
    app.confirm_delete_domains(true);
    assert_eq!(app.dialogs.hls.source_record_id(), Some(ids.app_dash));
    assert!(!retained_ids(&app).contains(&ids.cdn_sdk));
    Ok(())
}

#[test]
fn deletion_closes_dash_modal_only_when_it_owns_a_deleted_record() -> TestResult {
    let (mut app, ids) = seeded_session_app(Language::English)?;
    let context = app.context.clone();

    open_dash_on(&mut app, ids.api_items)?;
    assert_eq!(app.dialogs.dash.source_record_id(), Some(ids.api_items));
    app.handle_map_action(
        &context,
        crate::map::MapAction::RequestDeleteDomains(BTreeSet::from(
            ["api.example.test".to_owned()],
        )),
    );
    app.confirm_delete_domains(true);
    assert!(!app.dialogs.dash.is_open());

    open_dash_on(&mut app, ids.app_dash)?;
    app.handle_map_action(
        &context,
        crate::map::MapAction::RequestDeleteDomains(BTreeSet::from(["cdn.tracker.net".to_owned()])),
    );
    app.confirm_delete_domains(true);
    assert_eq!(app.dialogs.dash.source_record_id(), Some(ids.app_dash));
    assert!(!retained_ids(&app).contains(&ids.cdn_sdk));
    Ok(())
}

#[test]
fn modal_renders_without_overlap_on_minimum_viewport_in_both_languages() -> TestResult {
    let viewport = egui::Rect::from_min_size(
        egui::Pos2::ZERO,
        egui::vec2(Layout::MIN_WINDOW[0], Layout::MIN_WINDOW[1]),
    );
    let domains = [
        "a.example.test",
        "b.example.test",
        "c.example.test",
        "d.example.test",
        "e.example.test",
        "f.example.test",
    ]
    .into_iter()
    .map(GraphHost::parse)
    .collect::<Result<Vec<_>, _>>()?;
    let preview = DomainDeletePreview {
        domains,
        record_ids: (1..=12).map(RecordId::new).collect(),
        skipped_live: 2,
    };
    for lang in [Language::English, Language::Korean] {
        let ctx = egui::Context::default();
        let mut dialog = DeleteDomainsDialog::default();
        dialog.open(preview.clone());
        let mut shapes = Vec::new();
        for _ in 0..3 {
            let input = egui::RawInput {
                screen_rect: Some(viewport),
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| {
                let _ = dialog.show(ui.ctx(), true, lang);
            });
            out.textures_delta.clear();
            shapes = out.shapes;
        }
        let drawn = collect_text_shapes(&shapes);
        assert_no_text_overlap(&drawn, viewport, "delete-domains-modal@640x420");
        assert!(
            drawn
                .iter()
                .any(|item| item.text == lang.map().delete_from_session_heading)
        );
        assert!(
            drawn
                .iter()
                .any(|item| item.text == lang.map().delete_from_session_confirm)
        );
        assert!(drawn.iter().any(|item| item.text == lang.shared().cancel));
    }
    Ok(())
}
