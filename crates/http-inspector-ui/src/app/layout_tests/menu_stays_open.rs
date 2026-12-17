//! Tests that settings popups stay open across value edits while command menus
//! and dropdowns still close on selection.

use super::map::seed_synthetic_map_data;
use super::support::{
    DrawnText, collect_text_shapes, fetch_via_proxy, render_settled, response_complete,
    run_app_frame, serve_response, start_proxy_with_store, test_app, wait_for_record,
};
use crate::app::{InspectorApp, Layout, MainView, MapSubView};
use crate::detail::detail_tabs::DetailTab;
use crate::i18n::{Language, LanguagePreference, domain};
use eframe::egui;
use http_inspector_app::analysis::pipeline::AnalysisPipeline;
use http_inspector_app::analysis::search::SearchScope;
use http_inspector_app::analysis::url_map::{TreeSortField, UrlMap};

fn click_point(
    app: &mut InspectorApp,
    size: [f32; 2],
    time: &mut f64,
    pos: egui::Pos2,
) -> Vec<DrawnText> {
    let mut drawn = Vec::new();
    for events in [
        vec![egui::Event::PointerMoved(pos)],
        vec![egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        }],
        vec![egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        }],
        Vec::new(),
    ] {
        *time += 0.05;
        let out = run_app_frame(app, size, *time, events);
        drawn = collect_text_shapes(&out.shapes);
    }
    drawn
}

fn text_center(drawn: &[DrawnText], label: &str) -> Result<egui::Pos2, String> {
    drawn
        .iter()
        .find(|item| item.text == label)
        .map(|item| item.rect.center())
        .ok_or_else(|| {
            let visible: Vec<&str> = drawn.iter().map(|item| item.text.as_str()).collect();
            format!("missing {label:?}; drawn={visible:?}")
        })
}

fn has_text(drawn: &[DrawnText], label: &str) -> bool {
    drawn.iter().any(|item| item.text == label)
}

fn seeded_map_app(sub_view: MapSubView) -> Result<InspectorApp, Box<dyn std::error::Error>> {
    let mut app = test_app(egui::Context::default());
    let mut url_map = UrlMap::new();
    seed_synthetic_map_data(&mut url_map)?;
    app.session
        .service
        .set_analysis(AnalysisPipeline::seeded(url_map));
    app.layout.main_view = MainView::Map;
    app.map.panel.sub_view = sub_view;
    Ok(app)
}

#[test]
fn map_export_menu_shows_shared_folder_and_saves_directly_to_it()
-> Result<(), Box<dyn std::error::Error>> {
    let target = tempfile::tempdir()?;
    let mut app = seeded_map_app(MapSubView::Tree)?;
    app.dialogs
        .save
        .set_directory(target.path().display().to_string());
    let size = Layout::WINDOW;
    let drawn = render_settled(&mut app, size);
    let mut time = app.context.input(|input| input.time);
    let export = text_center(&drawn, "Export ▼")?;
    let drawn = click_point(&mut app, size, &mut time, export);
    assert!(has_text(&drawn, Language::English.save().save_directory));
    assert!(
        drawn
            .iter()
            .any(|item| item.text == target.path().display().to_string())
    );

    let save_tree = text_center(&drawn, Language::English.map().save_tree_text)?;
    let drawn = click_point(&mut app, size, &mut time, save_tree);
    assert!(!has_text(&drawn, Language::English.map().save_tree_text));

    let mut saved = false;
    for _ in 0..50 {
        let drawn = run_app_frame(&mut app, size, time + 0.05, Vec::new());
        time += 0.05;
        let notice_visible = collect_text_shapes(&drawn.shapes)
            .iter()
            .any(|item| item.text.contains("Saved:"));
        if target.path().read_dir()?.next().is_some() && notice_visible {
            saved = true;
            break;
        }
    }
    assert!(
        saved,
        "map export did not create a file in the selected folder"
    );
    Ok(())
}

#[test]
fn settings_menu_stays_open_across_theme_and_language_changes_and_closes_on_toggle_or_outside()
-> Result<(), Box<dyn std::error::Error>> {
    let mut app = test_app(egui::Context::default());
    let size = Layout::WINDOW;
    let mut time = 0.1;
    let drawn = render_settled(&mut app, size);
    let settings_btn = text_center(&drawn, Language::English.toolbar().settings)?;

    // Open Settings menu.
    let drawn = click_point(&mut app, size, &mut time, settings_btn);
    let dark_pos = text_center(&drawn, Language::English.shared().theme_dark)?;

    // Click Dark theme radio -> menu stays open.
    let drawn = click_point(&mut app, size, &mut time, dark_pos);
    assert!(
        has_text(&drawn, Language::English.shared().theme_light),
        "Settings menu should stay open after switching theme"
    );

    // Click Korean language radio -> menu stays open with Korean labels.
    let korean_pos = text_center(
        &drawn,
        LanguagePreference::Korean.menu_label(Language::English),
    )?;
    let drawn = click_point(&mut app, size, &mut time, korean_pos);
    assert!(
        has_text(&drawn, Language::Korean.shared().theme_light),
        "Settings menu should stay open with Korean labels after switching language"
    );

    // Click the Settings button again -> menu closes.
    let settings_btn_ko = text_center(&drawn, Language::Korean.toolbar().settings)?;
    let drawn = click_point(&mut app, size, &mut time, settings_btn_ko);
    assert!(
        !has_text(&drawn, Language::Korean.shared().theme_light),
        "Settings menu should close when clicking the menu button again"
    );

    // Re-open, then click outside -> menu closes.
    let drawn = click_point(&mut app, size, &mut time, settings_btn_ko);
    assert!(has_text(&drawn, Language::Korean.shared().theme_light));
    let drawn = click_point(
        &mut app,
        size,
        &mut time,
        egui::pos2(size[0] * 0.5, size[1] * 0.8),
    );
    assert!(
        !has_text(&drawn, Language::Korean.shared().theme_light),
        "Settings menu should close when clicking outside"
    );
    Ok(())
}

#[test]
fn https_menu_stays_open_on_decrypt_toggle_and_closes_on_outside_click()
-> Result<(), Box<dyn std::error::Error>> {
    let mut app = test_app(egui::Context::default());
    let size = Layout::WINDOW;
    let mut time = 0.1;
    let drawn = render_settled(&mut app, size);
    let https_btn = text_center(
        &drawn,
        &format!("{} ▼", Language::English.toolbar().https_off),
    )?;

    // Open HTTPS menu.
    let drawn = click_point(&mut app, size, &mut time, https_btn);
    let decrypt_label = Language::English.toolbar().decrypt_https;
    let decrypt_pos = text_center(&drawn, decrypt_label)?;

    // Toggle Decrypt HTTPS on -> menu stays open.
    let drawn = click_point(&mut app, size, &mut time, decrypt_pos);
    assert!(
        app.session.capture().https_inspection(),
        "Decrypt HTTPS checkbox should enable HTTPS inspection"
    );
    assert!(
        has_text(&drawn, decrypt_label),
        "HTTPS menu should stay open after toggling Decrypt HTTPS"
    );

    // Clicking outside closes the HTTPS menu.
    let drawn = click_point(
        &mut app,
        size,
        &mut time,
        egui::pos2(size[0] * 0.5, size[1] * 0.8),
    );
    assert!(
        !has_text(&drawn, decrypt_label),
        "HTTPS menu should close when clicking outside"
    );
    Ok(())
}

#[test]
fn https_menu_closes_when_ca_command_button_is_clicked() -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let ctx = egui::Context::default();
    let ca_panel = crate::dialogs::ca_panel::CaPanel::default();
    let size = [640.0, 420.0];
    let viewport = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(size[0], size[1]));
    let mut time = 0.1;
    let mut run = |events: Vec<egui::Event>| -> (Vec<DrawnText>, Vec<crate::app::AppAction>) {
        time += 0.05;
        let mut actions = Vec::new();
        let mut out = ctx.run_ui(
            egui::RawInput {
                time: Some(time),
                screen_rect: Some(viewport),
                events,
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    let _ = crate::workbench::controls::ghost_settings_menu(
                        ui,
                        "HTTPS on ▼",
                        Layout::TOOLBAR_BUTTON_HEIGHT,
                        |ui| {
                            InspectorApp::https_ca_section(
                                ui,
                                &ca_panel,
                                Some(dir.path()),
                                Language::English,
                                &mut actions,
                            );
                        },
                    );
                });
            },
        );
        out.textures_delta.clear();
        (collect_text_shapes(&out.shapes), actions)
    };
    let (drawn, _) = run(Vec::new());
    let btn_pos = text_center(&drawn, "HTTPS on ▼")?;
    let mut click = |pos: egui::Pos2| -> (Vec<DrawnText>, Vec<crate::app::AppAction>) {
        let mut all_actions = Vec::new();
        let mut drawn = Vec::new();
        for events in [
            vec![egui::Event::PointerMoved(pos)],
            vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            }],
            vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
            Vec::new(),
        ] {
            let (frame_drawn, frame_actions) = run(events);
            drawn = frame_drawn;
            all_actions.extend(frame_actions);
        }
        (drawn, all_actions)
    };

    let (drawn, _) = click(btn_pos);
    let ca_action_label = Language::English.ca().not_checked;
    let ca_action_pos = text_center(&drawn, ca_action_label)?;
    let (drawn, actions) = click(ca_action_pos);
    assert!(
        !actions.is_empty(),
        "clicking CA status button should emit a CA action"
    );
    assert!(
        !has_text(&drawn, ca_action_label),
        "HTTPS menu should close after clicking a CA command button"
    );
    Ok(())
}

#[test]
fn save_menu_stays_open_on_directory_edit_and_closes_on_save_command()
-> Result<(), Box<dyn std::error::Error>> {
    let mut app = test_app(egui::Context::default());
    let size = Layout::WINDOW;
    let mut time = 0.1;
    let drawn = render_settled(&mut app, size);
    let save_label = format!("{} ▼", Language::English.shared().save);
    let save_btn = text_center(&drawn, &save_label)?;

    // Open Save menu.
    let drawn = click_point(&mut app, size, &mut time, save_btn);
    let dir_label_pos = text_center(&drawn, Language::English.save().save_directory)?;
    let browse_pos = text_center(&drawn, Language::English.save().browse)?;
    let input_pos = egui::pos2(dir_label_pos.x + 20.0, browse_pos.y);

    // Focus the directory input and type characters -> menu stays open.
    let _ = click_point(&mut app, size, &mut time, input_pos);
    time += 0.05;
    let out = run_app_frame(
        &mut app,
        size,
        time,
        vec![egui::Event::Text("sub".to_owned())],
    );
    let drawn = collect_text_shapes(&out.shapes);
    assert!(
        has_text(&drawn, Language::English.save().save_window_png),
        "Save menu should stay open while typing into Save directory"
    );

    // Simulating a Browse… result update also keeps the menu open.
    app.dialogs.save.set_directory("/tmp".to_owned());
    time += 0.05;
    let out = run_app_frame(&mut app, size, time, Vec::new());
    let drawn = collect_text_shapes(&out.shapes);
    assert!(
        has_text(&drawn, Language::English.save().save_window_png),
        "Save menu should stay open after Browse… updates the directory"
    );

    // Clicking a save command closes the menu.
    let save_png_pos = text_center(&drawn, Language::English.save().save_window_png)?;
    let drawn = click_point(&mut app, size, &mut time, save_png_pos);
    assert!(
        !has_text(&drawn, Language::English.save().save_window_png),
        "Save menu should close after clicking a save command"
    );
    Ok(())
}

#[test]
fn map_edges_menu_stays_open_on_checkbox_toggle_in_wide_and_narrow_widths()
-> Result<(), Box<dyn std::error::Error>> {
    let mut app = seeded_map_app(MapSubView::Graph)?;

    // Wide layout: Edges is directly in the Map header.
    let wide = Layout::WINDOW;
    let mut time = 0.1;
    let drawn = render_settled(&mut app, wide);
    let edges_label = format!("{} ▼", Language::English.map().edges);
    let edges_btn = text_center(&drawn, &edges_label)?;

    let drawn = click_point(&mut app, wide, &mut time, edges_btn);
    let redirect_label = Language::English.map().redirect;
    let count_before_close = drawn
        .iter()
        .filter(|item| item.text == redirect_label)
        .count();
    // Pick the menu checkbox (topmost/header area, or last painted layer).
    let redirect_pos = drawn
        .iter()
        .rfind(|item| item.text == redirect_label)
        .map(|item| item.rect.center())
        .ok_or("missing Redirect checkbox in Edges menu")?;
    let drawn = click_point(&mut app, wide, &mut time, redirect_pos);
    assert_eq!(
        drawn
            .iter()
            .filter(|item| item.text == redirect_label)
            .count(),
        count_before_close,
        "Map Edges menu should stay open after toggling a checkbox in wide layout"
    );
    let drawn = click_point(
        &mut app,
        wide,
        &mut time,
        egui::pos2(wide[0] * 0.5, wide[1] * 0.8),
    );
    assert!(
        drawn
            .iter()
            .filter(|item| item.text == redirect_label)
            .count()
            < count_before_close,
        "Map Edges menu should close when clicking outside"
    );

    // Narrow layout (< 520px): Edges is nested inside the Actions ▼ menu.
    let narrow = [480.0, Layout::MIN_WINDOW[1]];
    let mut drawn = Vec::new();
    for _ in 0..4 {
        time += 0.05;
        let out = run_app_frame(&mut app, narrow, time, Vec::new());
        drawn = collect_text_shapes(&out.shapes);
    }
    let overflow_btn = text_center(&drawn, "Actions ▼")?;
    let drawn = click_point(&mut app, narrow, &mut time, overflow_btn);
    let nested_edges_btn = text_center(&drawn, &edges_label)?;
    let drawn = click_point(&mut app, narrow, &mut time, nested_edges_btn);
    let nested_count = drawn
        .iter()
        .filter(|item| item.text == redirect_label)
        .count();
    let nested_redirect_pos = drawn
        .iter()
        .rfind(|item| item.text == redirect_label)
        .map(|item| item.rect.center())
        .ok_or("missing Redirect checkbox in nested Edges menu")?;
    let drawn = click_point(&mut app, narrow, &mut time, nested_redirect_pos);
    assert_eq!(
        drawn
            .iter()
            .filter(|item| item.text == redirect_label)
            .count(),
        nested_count,
        "Nested Edges menu should stay open after toggling a checkbox in narrow layout"
    );
    assert!(
        has_text(&drawn, &edges_label),
        "Outer Actions menu should not close when toggling a checkbox inside nested Edges"
    );
    Ok(())
}

#[test]
fn dropdowns_still_close_on_selection() -> Result<(), Box<dyn std::error::Error>> {
    // 1. Search scope dropdown closes on selection.
    let mut app = test_app(egui::Context::default());
    let size = Layout::WINDOW;
    let mut time = 0.1;
    let drawn = render_settled(&mut app, size);
    let scope_all = domain::search_scope(Language::English, SearchScope::All);
    let scope_headers = domain::search_scope(Language::English, SearchScope::Headers);
    let scope_other = domain::search_scope(
        Language::English,
        SearchScope::ALL
            .last()
            .copied()
            .ok_or("SearchScope::ALL is empty")?,
    );
    let scope_btn = text_center(&drawn, &format!("{scope_all} ▼"))?;
    let drawn = click_point(&mut app, size, &mut time, scope_btn);
    assert!(has_text(&drawn, scope_other));
    let headers_pos = text_center(&drawn, scope_headers)?;
    let drawn = click_point(&mut app, size, &mut time, headers_pos);
    assert!(
        !has_text(&drawn, scope_other),
        "Search scope dropdown should close after selecting an option"
    );

    // 2. Map sort dropdown closes on selection.
    let mut app = seeded_map_app(MapSubView::Tree)?;
    let drawn = render_settled(&mut app, size);
    let sort_btn = text_center(&drawn, "Sort: Name ▼")?;
    let drawn = click_point(&mut app, size, &mut time, sort_btn);
    let requests_label = domain::tree_sort_field(Language::English, TreeSortField::Requests);
    let name_label = domain::tree_sort_field(Language::English, TreeSortField::Name);
    let requests_pos = text_center(&drawn, requests_label)?;
    let drawn = click_point(&mut app, size, &mut time, requests_pos);
    assert!(
        !has_text(&drawn, name_label),
        "Map sort dropdown should close after selecting an option"
    );
    Ok(())
}

#[test]
#[expect(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "loopback HTTP fixture populates a stored body so the Body Save menu is enabled"
)]
fn body_save_command_menu_still_closes_on_item_click() -> Result<(), Box<dyn std::error::Error>> {
    let (_dir, mut app, proxy_addr) = start_proxy_with_store(16)?;
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    let origin_addr = listener.local_addr()?;
    let server = std::thread::spawn(move || -> std::io::Result<()> {
        let (mut conn, _) = listener.accept()?;
        serve_response(&mut conn, "application/json", None, br#"{"ok":true}"#)
    });
    let _ = fetch_via_proxy(proxy_addr, origin_addr, "/body-save")?;
    server.join().map_err(|_| "origin thread panicked")??;
    let id = wait_for_record(&mut app, "/body-save", "complete", response_complete)?;
    app.stop_proxy();
    app.requests.selected = Some(id);
    app.detail.tab = DetailTab::Body;

    let size = Layout::WINDOW;
    let drawn = render_settled(&mut app, size);
    let mut time = app.context.input(|i| i.time);
    let save_label = format!("{} ▼", Language::English.shared().save);
    // The Body Save button is in the detail pane below the toolbar Save button.
    let body_save_btn = drawn
        .iter()
        .filter(|item| item.text == save_label)
        .max_by(|a, b| a.rect.top().total_cmp(&b.rect.top()))
        .map(|item| item.rect.center())
        .ok_or("missing Body Save button")?;
    let drawn = click_point(&mut app, size, &mut time, body_save_btn);
    let decoded_label = Language::English.body_saving().decoded;
    let decoded_pos = text_center(&drawn, decoded_label)?;
    let drawn = click_point(&mut app, size, &mut time, decoded_pos);
    assert!(
        !has_text(&drawn, decoded_label),
        "Body Save menu should close after clicking an item"
    );
    Ok(())
}

fn right_click_point(
    app: &mut InspectorApp,
    size: [f32; 2],
    time: &mut f64,
    pos: egui::Pos2,
) -> Vec<DrawnText> {
    let mut drawn = Vec::new();
    for events in [
        vec![egui::Event::PointerMoved(pos)],
        vec![egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Secondary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        }],
        vec![egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Secondary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        }],
        Vec::new(),
    ] {
        *time += 0.05;
        let out = run_app_frame(app, size, *time, events);
        drawn = collect_text_shapes(&out.shapes);
    }
    drawn
}

fn replace_focused_text(
    app: &mut InspectorApp,
    size: [f32; 2],
    time: &mut f64,
    text: String,
    press_enter: bool,
) -> Vec<DrawnText> {
    let mut frames = vec![
        vec![egui::Event::Key {
            key: egui::Key::A,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::COMMAND,
        }],
        vec![egui::Event::Text(text)],
    ];
    if press_enter {
        frames.push(vec![egui::Event::Key {
            key: egui::Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }]);
    }
    frames.push(Vec::new());
    let mut drawn = Vec::new();
    for events in frames {
        *time += 0.05;
        let out = run_app_frame(app, size, *time, events);
        drawn = collect_text_shapes(&out.shapes);
    }
    drawn
}

#[expect(
    clippy::disallowed_methods,
    reason = "waits for background body save completion in integration test"
)]
fn wait_body_save_idle(app: &mut InspectorApp, size: [f32; 2], time: &mut f64) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while app.session.body_saving.is_busy() && std::time::Instant::now() < deadline {
        *time += 0.05;
        let _ = run_app_frame(app, size, *time, Vec::new());
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(!app.session.body_saving.is_busy());
}

#[expect(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "loopback HTTP fixture populates a stored body for Body Save tests"
)]
fn app_with_stored_response(
    path: &str,
) -> Result<(tempfile::TempDir, InspectorApp), Box<dyn std::error::Error>> {
    let (store_dir, mut app, proxy_addr) = start_proxy_with_store(16)?;
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    let origin_addr = listener.local_addr()?;
    let server = std::thread::spawn(move || -> std::io::Result<()> {
        let (mut conn, _) = listener.accept()?;
        serve_response(&mut conn, "application/json", None, br#"{"ok":true}"#)
    });
    let _ = fetch_via_proxy(proxy_addr, origin_addr, path)?;
    server.join().map_err(|_| "origin thread panicked")??;
    let id = wait_for_record(&mut app, path, "complete", response_complete)?;
    app.stop_proxy();
    app.requests.selected = Some(id);
    app.detail.tab = DetailTab::Body;
    Ok((store_dir, app))
}

#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "verifies saved body files on disk inside temporary directories"
)]
fn body_save_menu_shows_directory_and_confirmation_updates_save_directory()
-> Result<(), Box<dyn std::error::Error>> {
    let (_store_dir, mut app) = app_with_stored_response("/body-dir-test")?;
    let initial_parent = tempfile::tempdir()?;
    let long_initial = initial_parent
        .path()
        .join("very-long-segment-one")
        .join("very-long-segment-two")
        .join("target-folder");
    std::fs::create_dir_all(&long_initial)?;
    let updated_dir = tempfile::tempdir()?;
    app.dialogs
        .save
        .set_directory(long_initial.display().to_string());

    let size = Layout::WINDOW;
    let drawn = render_settled(&mut app, size);
    let mut time = app.context.input(|i| i.time);
    let save_label = format!("{} ▼", Language::English.shared().save);
    let body_save_btn = drawn
        .iter()
        .filter(|item| item.text == save_label)
        .max_by(|a, b| a.rect.top().total_cmp(&b.rect.top()))
        .map(|item| item.rect.center())
        .ok_or("missing Body Save button")?;

    let drawn = click_point(&mut app, size, &mut time, body_save_btn);
    assert!(has_text(&drawn, Language::English.save().current_directory));
    assert!(has_text(&drawn, Language::English.save().change_folder));
    assert!(
        drawn
            .iter()
            .any(|item| item.text.contains('…') && item.text.contains("target-folder")),
        "long save directory should middle-elide while keeping the leaf folder name"
    );

    let decoded_pos = text_center(&drawn, Language::English.body_saving().decoded)?;
    let _ = click_point(&mut app, size, &mut time, decoded_pos);
    // egui::Modal performs a sizing pass on its first frame before painting.
    let mut drawn = Vec::new();
    for _ in 0..2 {
        time += 0.05;
        let out = run_app_frame(&mut app, size, time, Vec::new());
        drawn = collect_text_shapes(&out.shapes);
    }
    assert!(has_text(
        &drawn,
        Language::English.body_saving().confirm_heading
    ));
    let dir_label_pos = text_center(&drawn, Language::English.save().save_directory)?;
    let browse_pos = text_center(&drawn, Language::English.save().browse)?;
    let input_pos = egui::pos2(dir_label_pos.x + 24.0, browse_pos.y);

    let _ = click_point(&mut app, size, &mut time, input_pos);
    let missing = updated_dir.path().join("missing").display().to_string();
    let drawn = replace_focused_text(&mut app, size, &mut time, missing, false);
    assert!(has_text(
        &drawn,
        Language::English.save().directory_invalid_short
    ));

    let updated = updated_dir.path().display().to_string();
    let drawn = replace_focused_text(&mut app, size, &mut time, updated, true);
    assert_eq!(app.dialogs.save.directory()?, updated_dir.path());

    let confirm_save_pos = text_center(&drawn, Language::English.shared().save)?;
    let _ = click_point(&mut app, size, &mut time, confirm_save_pos);
    wait_body_save_idle(&mut app, size, &mut time);
    assert_eq!(std::fs::read_dir(updated_dir.path())?.count(), 1);
    assert_eq!(std::fs::read_dir(&long_initial)?.count(), 0);

    // Subsequent save via the row context menu writes directly without a dialog.
    time += 0.05;
    let drawn = collect_text_shapes(&run_app_frame(&mut app, size, time, Vec::new()).shapes);
    let row_pos = text_center(&drawn, "/body-dir-test")?;
    let drawn = right_click_point(&mut app, size, &mut time, row_pos);
    let save_resp_pos = text_center(&drawn, Language::English.requests().save_response_body)?;
    let drawn = click_point(&mut app, size, &mut time, save_resp_pos);
    assert!(!has_text(
        &drawn,
        Language::English.body_saving().confirm_heading
    ));
    wait_body_save_idle(&mut app, size, &mut time);
    assert_eq!(std::fs::read_dir(updated_dir.path())?.count(), 2);
    Ok(())
}

#[test]
#[expect(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "serves a loopback replay and checks its saved bytes in a temporary directory"
)]
fn replay_save_uses_the_displayed_response_after_clearing_the_session()
-> Result<(), Box<dyn std::error::Error>> {
    use crate::dialogs::replay_panel::ReplayAction;
    use http_inspector_app::exchange::{BodyLifecycle, BodySide, ExchangeBuilder, ResponseFixture};
    use std::net::TcpListener;

    let (_store, mut app, _) = start_proxy_with_store(16)?;
    let destination = tempfile::tempdir()?;
    app.dialogs
        .save
        .set_directory(destination.path().display().to_string());
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let url = format!("http://{}/saved-replay", listener.local_addr()?);
    let server = std::thread::spawn(move || -> std::io::Result<()> {
        let (mut conn, _) = listener.accept()?;
        serve_response(&mut conn, "text/plain", None, b"replayed content")
    });
    let original = ExchangeBuilder::http(http::Method::GET, url)?
        .request_body(Vec::new(), BodyLifecycle::Complete)
        .respond(ResponseFixture::new(http::StatusCode::NO_CONTENT))?;
    app.detail.open_replay(original)?;
    app.detail
        .apply_replay(ReplayAction::Send, app.session.capture());
    let storage = app.session.body_saving.storage().clone();
    let id = wait_for_record(&mut app, "/saved-replay", "stored", |record| {
        response_complete(record)
            && storage
                .body(record.id(), BodySide::Response)
                .is_some_and(|body| body.lifecycle() == BodyLifecycle::Complete)
    })?;
    server.join().map_err(|_| "replay origin failed")??;
    app.clear_session();
    assert!(app.session.service.record(id).is_none());

    let size = Layout::WINDOW;
    let drawn = render_settled(&mut app, size);
    let mut time = app.context.input(|input| input.time);
    let save = drawn
        .iter()
        .filter(|item| item.text == "Save ▼")
        .max_by(|a, b| a.rect.top().total_cmp(&b.rect.top()))
        .ok_or("missing replay Save menu")?;
    let drawn = click_point(&mut app, size, &mut time, save.rect.center());
    let decoded = text_center(&drawn, "Decoded")?;
    let _ = click_point(&mut app, size, &mut time, decoded);
    let drawn = render_settled(&mut app, size);
    let confirm = text_center(&drawn, "Save")?;
    time = app.context.input(|input| input.time);
    let _ = click_point(&mut app, size, &mut time, confirm);
    wait_body_save_idle(&mut app, size, &mut time);
    let file = std::fs::read_dir(destination.path())?
        .next()
        .ok_or("missing replay file")??;
    assert_eq!(std::fs::read(file.path())?, b"replayed content");
    app.stop_proxy();
    Ok(())
}

#[test]
fn settings_menu_turns_credential_display_on_and_off() -> Result<(), Box<dyn std::error::Error>> {
    let mut app = test_app(egui::Context::default());
    let size = Layout::WINDOW;
    let mut time = 0.1;
    let text = Language::English.toolbar();
    assert!(!app.session.capture().credentials_shown());
    let drawn = render_settled(&mut app, size);
    let settings = text_center(&drawn, text.settings)?;
    let mut drawn = click_point(&mut app, size, &mut time, settings);
    // The menu settles its position over the frames after it opens.
    for _ in 0..3 {
        time += 0.05;
        drawn = collect_text_shapes(&run_app_frame(&mut app, size, time, Vec::new()).shapes);
    }
    let checkbox = text_center(&drawn, text.show_credentials)?;

    let drawn = click_point(&mut app, size, &mut time, checkbox);
    assert!(app.session.capture().credentials_shown());
    assert!(has_text(&drawn, text.show_credentials));

    let _drawn = click_point(&mut app, size, &mut time, checkbox);
    assert!(!app.session.capture().credentials_shown());
    Ok(())
}
