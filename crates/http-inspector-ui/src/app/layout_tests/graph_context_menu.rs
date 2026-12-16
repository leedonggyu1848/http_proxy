//! Graph canvas context menu tests: target hosts, hide and isolate, Show
//! all, and Requests filters, driven with real pointer and key events.

use super::graph_legend::{
    click_point, click_point_with_modifiers, clip_rect_for_text, drag_point, seeded_graph_app,
    settle_graph_frames,
};
use super::support::{DrawnText, collect_text_shapes, run_app_frame};
use crate::app::{InspectorApp, Layout, MainView};
use crate::i18n::{Language, LanguageSettings, map::GraphMenuItem};
use eframe::egui;
use std::collections::BTreeSet;

type TestResult = Result<(), Box<dyn std::error::Error>>;

const SIZE: [f32; 2] = Layout::WINDOW;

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

fn secondary_drag(app: &mut InspectorApp, time: &mut f64, from: egui::Pos2, to: egui::Pos2) {
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Secondary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    for events in [
        vec![egui::Event::PointerMoved(from)],
        vec![button(from, true)],
        vec![egui::Event::PointerMoved(to)],
        vec![button(to, false)],
        Vec::new(),
    ] {
        *time += 0.05;
        let _ = run_app_frame(app, SIZE, *time, events);
    }
}

fn press_escape(app: &mut InspectorApp, time: &mut f64) {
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
}

fn labels(drawn: &[DrawnText]) -> BTreeSet<&str> {
    drawn.iter().map(|item| item.text.as_str()).collect()
}

/// Clicks the lowest drawn `label`. The detail header above the graph can
/// also show **Show in Requests**; the menu opens below the pointer.
fn click_label(
    app: &mut InspectorApp,
    time: &mut f64,
    drawn: &[DrawnText],
    label: &str,
) -> TestResult {
    let pos = lowest(drawn, label)
        .ok_or_else(|| format!("missing {label}"))?
        .center();
    click_point(app, SIZE, time, pos);
    Ok(())
}

fn lowest(drawn: &[DrawnText], label: &str) -> Option<egui::Rect> {
    drawn
        .iter()
        .filter(|item| item.text == label)
        .map(|item| item.rect)
        .max_by(|a, b| a.top().total_cmp(&b.top()))
}

fn menu_open(app: &InspectorApp) -> bool {
    egui::Popup::is_any_open(&app.context)
}

struct Canvas {
    rect: egui::Rect,
    app_node: egui::Pos2,
    api_node: egui::Pos2,
    cdn_node: egui::Pos2,
    blank: egui::Pos2,
}

fn settled_canvas(
    app: &mut InspectorApp,
    time: &mut f64,
) -> Result<Canvas, Box<dyn std::error::Error>> {
    let out = settle_graph_frames(app, SIZE, time, 40);
    let rect = clip_rect_for_text(&out.shapes, "app.example.test").ok_or("graph canvas")?;
    let node = |host: &str| {
        app.map
            .panel
            .graph_node_screen_pos(rect, host)
            .ok_or_else(|| format!("missing node {host}"))
    };
    Ok(Canvas {
        rect,
        app_node: node("app.example.test")?,
        api_node: node("api.example.test")?,
        cdn_node: node("cdn.tracker.net")?,
        blank: egui::pos2(rect.left() + 20.0, rect.top() + 20.0),
    })
}

fn item(lang: Language, item: GraphMenuItem, count: usize) -> String {
    crate::i18n::map::graph_menu_label(lang, item, count)
}

fn hosts(names: &[&str]) -> BTreeSet<String> {
    names.iter().map(|&name| name.to_owned()).collect()
}

fn select_app_and_api(app: &mut InspectorApp, time: &mut f64, canvas: &Canvas) {
    click_point(app, SIZE, time, canvas.app_node);
    click_point_with_modifiers(app, SIZE, time, canvas.api_node, egui::Modifiers::SHIFT);
}

/// An unselected node becomes the only target; Escape closes the menu and
/// keeps that selection.
fn check_single_node_menu(app: &mut InspectorApp, time: &mut f64, canvas: &Canvas, lang: Language) {
    let drawn = secondary_click(app, time, canvas.app_node);
    assert!(menu_open(app), "{lang:?}");
    assert_eq!(
        app.map.panel.graph_selected_hosts(),
        &hosts(&["app.example.test"])
    );
    // Items follow the issue order from top to bottom.
    let tops: Vec<f32> = GraphMenuItem::ALL
        .into_iter()
        .map(|entry| {
            let label = item(lang, entry, 1);
            lowest(&drawn, &label).map_or(f32::NAN, |rect| rect.top())
        })
        .collect();
    assert!(tops.iter().all(|top| top.is_finite()), "{lang:?}: {tops:?}");
    assert!(tops.is_sorted_by(|a, b| a < b), "{lang:?}: {tops:?}");
    assert!(!labels(&drawn).contains(lang.map().show_all), "{lang:?}");
    press_escape(app, time);
    assert!(!menu_open(app), "{lang:?}");
    assert_eq!(
        app.map.panel.graph_selected_hosts(),
        &hosts(&["app.example.test"])
    );
}

/// A selected node targets the whole selection with its count in each label;
/// blank canvas then offers only Show all, and nothing once no domain is
/// hidden.
fn check_group_hide_and_blank_menu(
    app: &mut InspectorApp,
    time: &mut f64,
    canvas: &Canvas,
    lang: Language,
) -> TestResult {
    let text = lang.map();
    select_app_and_api(app, time, canvas);
    let drawn = secondary_click(app, time, canvas.api_node);
    let both = hosts(&["api.example.test", "app.example.test"]);
    assert_eq!(app.map.panel.graph_selected_hosts(), &both);
    let shown = labels(&drawn);
    for entry in GraphMenuItem::ALL {
        assert!(
            shown.contains(item(lang, entry, 2).as_str()),
            "{lang:?}: {entry:?}"
        );
    }
    click_label(
        app,
        time,
        &drawn,
        &item(lang, GraphMenuItem::HideInGraph, 2),
    )?;
    assert!(!menu_open(app));
    assert_eq!(app.map.panel.graph_hidden_hosts(), &both);
    assert!(app.map.panel.graph_selected_hosts().is_empty());

    let before = collect_text_shapes(&settle_graph_frames(app, SIZE, time, 1).shapes);
    let hidden_label = crate::i18n::map::hidden_domains(lang, 2);
    let hidden_rect = |drawn: &[DrawnText]| {
        drawn
            .iter()
            .find(|shape| shape.text == hidden_label)
            .map(|shape| shape.rect)
    };
    let header_show_all = before
        .iter()
        .find(|shape| shape.text == text.show_all)
        .map(|shape| shape.rect)
        .ok_or("missing header Show all")?;
    let _ = secondary_click(app, time, canvas.blank);
    let drawn = collect_text_shapes(&settle_graph_frames(app, SIZE, time, 1).shapes);
    assert!(menu_open(app), "{lang:?}");
    let shown = labels(&drawn);
    for entry in GraphMenuItem::ALL {
        for count in [1, 2] {
            let label = item(lang, entry, count);
            assert!(
                !shown.contains(label.as_str()),
                "{lang:?}: blank canvas offered {label}"
            );
        }
    }
    // The header copy keeps its space but is not drawn while the menu shows
    // Show all, so the hidden count does not move.
    let show_alls: Vec<_> = drawn
        .iter()
        .filter(|shape| shape.text == text.show_all)
        .collect();
    assert_eq!(show_alls.len(), 1, "{lang:?}");
    let menu_show_all = show_alls
        .first()
        .map(|shape| shape.rect)
        .ok_or("missing menu Show all")?;
    assert_ne!(menu_show_all, header_show_all);
    assert_eq!(hidden_rect(&drawn), hidden_rect(&before), "{lang:?}");
    click_point(app, SIZE, time, menu_show_all.center());
    assert!(app.map.panel.graph_hidden_hosts().is_empty());

    let _ = secondary_click(app, time, canvas.blank);
    assert!(!menu_open(app), "{lang:?}");
    Ok(())
}

/// Another node replaces the multi-selection, and Isolate acts on it.
fn check_replace_and_isolate(
    app: &mut InspectorApp,
    time: &mut f64,
    canvas: &Canvas,
    lang: Language,
) -> TestResult {
    select_app_and_api(app, time, canvas);
    let drawn = secondary_click(app, time, canvas.cdn_node);
    assert_eq!(
        app.map.panel.graph_selected_hosts(),
        &hosts(&["cdn.tracker.net"])
    );
    click_label(app, time, &drawn, &item(lang, GraphMenuItem::ShowOnly, 1))?;
    let hidden = app.map.panel.graph_hidden_hosts();
    assert!(!hidden.contains("cdn.tracker.net"), "{hidden:?}");
    assert!(hidden.contains("app.example.test"), "{hidden:?}");
    assert!(hidden.contains("api.example.test"), "{hidden:?}");
    Ok(())
}

#[test]
fn context_menu_targets_clicked_node_or_whole_selection_in_both_languages() -> TestResult {
    for lang in [Language::English, Language::Korean] {
        let mut app = seeded_graph_app()?;
        app.layout.language = LanguageSettings::fixed(lang);
        let mut time = 1.0;
        let canvas = settled_canvas(&mut app, &mut time)?;
        assert!(canvas.rect.contains(canvas.blank));
        check_single_node_menu(&mut app, &mut time, &canvas, lang);
        check_group_hide_and_blank_menu(&mut app, &mut time, &canvas, lang)?;
        check_replace_and_isolate(&mut app, &mut time, &canvas, lang)?;
    }
    Ok(())
}

#[test]
fn context_menu_leaves_primary_click_marquee_and_secondary_drag_alone() -> TestResult {
    let mut app = seeded_graph_app()?;
    let mut time = 1.0;
    let canvas = settled_canvas(&mut app, &mut time)?;

    // A secondary drag is not a click, so no menu opens.
    secondary_drag(
        &mut app,
        &mut time,
        canvas.blank,
        canvas.blank + egui::vec2(30.0, 20.0),
    );
    assert!(!menu_open(&app));

    // A primary click outside the open menu closes it and still selects.
    let _ = secondary_click(&mut app, &mut time, canvas.app_node);
    assert!(menu_open(&app));
    click_point(&mut app, SIZE, &mut time, canvas.cdn_node);
    assert!(!menu_open(&app));
    assert_eq!(
        app.map.panel.graph_selected_hosts(),
        &hosts(&["cdn.tracker.net"])
    );

    // A primary marquee still selects after the menu was used.
    let _ = secondary_click(&mut app, &mut time, canvas.app_node);
    press_escape(&mut app, &mut time);
    let min = canvas.app_node.min(canvas.api_node) - egui::vec2(12.0, 12.0);
    let max = canvas.app_node.max(canvas.api_node) + egui::vec2(12.0, 12.0);
    let _ = drag_point(&mut app, SIZE, &mut time, min, max);
    let selected = app.map.panel.graph_selected_hosts();
    assert!(selected.contains("app.example.test"), "{selected:?}");
    assert!(selected.contains("api.example.test"), "{selected:?}");
    Ok(())
}

fn push_requests(app: &mut InspectorApp) -> Result<(), Box<dyn std::error::Error>> {
    use http::Method;
    use http_inspector_app::exchange::ExchangeBuilder;
    for (method, target) in [
        (Method::GET, "https://app.example.test/dashboard"),
        (Method::GET, "http://app.example.test:8443/alt"),
        (Method::POST, "https://app.example.test/save"),
        (Method::GET, "https://api.example.test/v1"),
        (Method::GET, "https://myapp.example.test/"),
        (Method::GET, "https://app.example.test.evil/"),
        (Method::GET, "https://cdn.tracker.net/sdk.js"),
        (Method::GET, "http://[::1]:8080/local"),
    ] {
        let record = ExchangeBuilder::http(method, target)?.in_flight()?;
        let _evicted = app.session.service.records_mut().push(record);
    }
    Ok(())
}

fn shown_targets(app: &mut InspectorApp, time: &mut f64) -> Vec<String> {
    *time += 0.05;
    let _ = run_app_frame(app, SIZE, *time, Vec::new());
    app.filtered_records()
        .iter()
        .map(|record| record.request().target().to_owned())
        .collect()
}

fn filter_text_shown(app: &mut InspectorApp, time: &mut f64, text: &str) -> bool {
    *time += 0.05;
    let drawn = collect_text_shapes(&run_app_frame(app, SIZE, *time, Vec::new()).shapes);
    labels(&drawn).contains(text)
}

fn back_to_graph(app: &mut InspectorApp, time: &mut f64) {
    app.layout.main_view = MainView::Map;
    let _ = settle_graph_frames(app, SIZE, time, 2);
}

#[test]
fn show_in_requests_shows_all_targets_despite_conflicting_prior_filters() -> TestResult {
    use http_inspector_app::analysis::filter::RecordFilter;
    use http_inspector_app::analysis::search::{MatchOptions, SearchScope};

    let mut app = seeded_graph_app()?;
    push_requests(&mut app)?;
    let context = app.context.clone();
    // Each prior filter alone would hide some target requests.
    app.requests.search.search_now(
        (
            "method:DELETE -host:=app.example.test",
            SearchScope::All,
            MatchOptions::default(),
        ),
        app.session.records(),
        &context,
    );
    app.requests.record_filter = RecordFilter::Responses;
    let lang = Language::English;
    let mut time = 1.0;
    let canvas = settled_canvas(&mut app, &mut time)?;
    app.layout.main_view = MainView::Requests;
    assert_eq!(shown_targets(&mut app, &mut time), Vec::<String>::new());
    back_to_graph(&mut app, &mut time);

    select_app_and_api(&mut app, &mut time, &canvas);
    let drawn = secondary_click(&mut app, &mut time, canvas.app_node);
    click_label(
        &mut app,
        &mut time,
        &drawn,
        &item(lang, GraphMenuItem::ShowInRequests, 2),
    )?;
    assert_eq!(app.layout.main_view, MainView::Requests);
    assert_eq!(app.requests.record_filter, RecordFilter::All);
    assert!(filter_text_shown(
        &mut app,
        &mut time,
        "host:=api.example.test,=app.example.test"
    ));
    assert_eq!(
        shown_targets(&mut app, &mut time),
        [
            "https://app.example.test/dashboard",
            "http://app.example.test:8443/alt",
            "https://app.example.test/save",
            "https://api.example.test/v1",
        ]
    );

    // Regex mode would read the term as a pattern, so Show turns it off.
    let regex = MatchOptions {
        regex: true,
        ..MatchOptions::default()
    };
    app.requests.search.search_now(
        ("zzz", SearchScope::All, regex),
        app.session.records(),
        &context,
    );
    back_to_graph(&mut app, &mut time);
    let drawn = secondary_click(&mut app, &mut time, canvas.cdn_node);
    click_label(
        &mut app,
        &mut time,
        &drawn,
        &item(lang, GraphMenuItem::ShowInRequests, 1),
    )?;
    assert!(app.requests.search.field_menu_enabled());
    assert_eq!(
        shown_targets(&mut app, &mut time),
        ["https://cdn.tracker.net/sdk.js"]
    );
    Ok(())
}

#[test]
fn hide_in_requests_appends_a_reversible_exclusion_for_all_targets() -> TestResult {
    use http_inspector_app::analysis::search::{MatchOptions, SearchScope};

    let mut app = seeded_graph_app()?;
    push_requests(&mut app)?;
    let context = app.context.clone();
    app.requests.search.search_now(
        ("method:GET", SearchScope::All, MatchOptions::default()),
        app.session.records(),
        &context,
    );
    let lang = Language::English;
    let mut time = 1.0;
    let canvas = settled_canvas(&mut app, &mut time)?;

    select_app_and_api(&mut app, &mut time, &canvas);
    let drawn = secondary_click(&mut app, &mut time, canvas.app_node);
    click_label(
        &mut app,
        &mut time,
        &drawn,
        &item(lang, GraphMenuItem::HideInRequests, 2),
    )?;
    assert_eq!(app.layout.main_view, MainView::Requests);
    assert!(filter_text_shown(
        &mut app,
        &mut time,
        "method:GET -host:=api.example.test,=app.example.test"
    ));
    // Lookalike and longer domains stay; the earlier term still applies.
    assert_eq!(
        shown_targets(&mut app, &mut time),
        [
            "https://myapp.example.test/",
            "https://app.example.test.evil/",
            "https://cdn.tracker.net/sdk.js",
            "http://[::1]:8080/local",
        ]
    );

    // Deleting the appended term restores the earlier list.
    app.requests.search.search_now(
        ("method:GET", SearchScope::All, MatchOptions::default()),
        app.session.records(),
        &context,
    );
    assert_eq!(shown_targets(&mut app, &mut time).len(), 7);

    // In regex mode the exclusion item is disabled and changes nothing.
    let regex = MatchOptions {
        regex: true,
        ..MatchOptions::default()
    };
    app.requests.search.search_now(
        ("api", SearchScope::All, regex),
        app.session.records(),
        &context,
    );
    back_to_graph(&mut app, &mut time);
    let drawn = secondary_click(&mut app, &mut time, canvas.cdn_node);
    click_label(
        &mut app,
        &mut time,
        &drawn,
        &item(lang, GraphMenuItem::HideInRequests, 1),
    )?;
    assert_eq!(app.layout.main_view, MainView::Map);
    app.layout.main_view = MainView::Requests;
    assert_eq!(
        shown_targets(&mut app, &mut time),
        ["https://api.example.test/v1"]
    );
    Ok(())
}
