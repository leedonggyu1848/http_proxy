//! App shell tests: language and theme switching, shell bands, toolbar,
//! tab lists, and the docked terminal.

use super::support::{
    assert_no_text_overlap, render_frame, render_settled, run_app_frame, sample_exchanges,
    test_app, text_center_y,
};
use crate::app::{Layout, MainView, StrokeWidth};
use crate::detail::detail_tabs::DetailTab;
use eframe::egui;
use std::time::Duration;

#[test]
fn cache_toggle_works_in_both_toolbar_layouts() -> Result<(), &'static str> {
    use crate::i18n::{Language, LanguageSettings};

    for lang in [Language::English, Language::Korean] {
        let mut app = test_app(egui::Context::default());
        app.layout.language = LanguageSettings::fixed(lang);
        assert!(!app.session.capture().cache_disabled());
        for (size, expected) in [(Layout::WINDOW, true), (Layout::MIN_WINDOW, false)] {
            let drawn = render_settled(&mut app, size);
            assert!(
                !drawn
                    .iter()
                    .any(|item| item.text == lang.toolbar().disable_cache)
            );
            let menu = drawn
                .iter()
                .find(|item| item.text == lang.toolbar().settings)
                .ok_or("missing settings")?;
            super::support::click(&mut app, size, menu.rect.center());
            let opened = render_settled(&mut app, size);
            let button = opened
                .iter()
                .find(|item| item.text == lang.toolbar().disable_cache)
                .ok_or("missing cache toggle")?;
            super::support::click(&mut app, size, button.rect.center());
            assert_eq!(app.session.capture().cache_disabled(), expected);
        }
    }
    Ok(())
}

#[test]
fn korean_layout_has_no_text_overlap_in_default_and_narrow_windows()
-> Result<(), Box<dyn std::error::Error>> {
    use crate::i18n::{Language, LanguageSettings};

    let mut app = test_app(egui::Context::default());
    app.layout.language = LanguageSettings::fixed(Language::Korean);
    for record in sample_exchanges()? {
        let _events = app.session.service.push_record(record);
    }

    for (label, size) in [
        ("korean-default", Layout::WINDOW),
        ("korean-narrow", Layout::MIN_WINDOW),
    ] {
        let viewport = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(size[0], size[1]));
        app.layout.main_view = MainView::Requests;
        for tab in [DetailTab::Headers, DetailTab::Body] {
            app.detail.tab = tab;
            let drawn = render_settled(&mut app, size);
            assert_no_text_overlap(&drawn, viewport, &format!("{label}-requests-{tab:?}"));
            assert!(
                drawn.iter().any(|item| item.text.contains("메서드")),
                "{label}: expected Korean column header in Requests view"
            );
        }

        app.layout.main_view = MainView::Map;
        app.map.panel.sub_view = super::MapSubView::Tree;
        let drawn = render_settled(&mut app, size);
        assert_no_text_overlap(&drawn, viewport, &format!("{label}-map-tree"));
        assert!(
            drawn.iter().any(|item| item.text.starts_with("맵")),
            "{label}: expected Korean Map tab label"
        );
        assert!(
            drawn.iter().any(|item| item.text.contains("트리")),
            "{label}: expected Korean Tree view label"
        );

        app.map.panel.sub_view = super::MapSubView::Graph;
        let drawn = render_settled(&mut app, size);
        assert_no_text_overlap(&drawn, viewport, &format!("{label}-map-graph"));
    }
    Ok(())
}

#[test]
fn switching_language_updates_ui_immediately_without_restart() {
    use crate::i18n::{Language, LanguagePreference, LanguageSettings};

    let mut app = test_app(egui::Context::default());
    app.layout.language = LanguageSettings::fixed(Language::English);

    let english_drawn = render_settled(&mut app, Layout::WINDOW);
    assert!(english_drawn.iter().any(|item| item.text == "Requests"));
    assert!(english_drawn.iter().any(|item| item.text == "Settings"));

    let ctx = app.context.clone();
    app.layout
        .language
        .set_preference(&ctx, LanguagePreference::Korean);
    let (korean_drawn, _) = render_frame(&mut app, Layout::WINDOW, Vec::new());
    assert!(korean_drawn.iter().any(|item| item.text == "요청"));
    assert!(korean_drawn.iter().any(|item| item.text == "설정"));
    assert!(!korean_drawn.iter().any(|item| item.text == "Requests"));

    app.layout
        .language
        .set_preference(&ctx, LanguagePreference::English);
    let (restored_drawn, _) = render_frame(&mut app, Layout::WINDOW, Vec::new());
    assert!(restored_drawn.iter().any(|item| item.text == "Requests"));
    assert!(!restored_drawn.iter().any(|item| item.text == "요청"));
}

#[test]
fn shell_tabs_are_announced_as_tab_lists() -> Result<(), Box<dyn std::error::Error>> {
    let mut app = test_app(egui::Context::default());
    app.context.enable_accesskit();
    let viewport = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1_280.0, 820.0));
    let mut tree = None;
    for _ in 0..3 {
        let input = egui::RawInput {
            screen_rect: Some(viewport),
            ..Default::default()
        };
        let mut output = app.context.clone().run_ui(input, |ui| {
            egui::CentralPanel::default()
                .show(ui, |ui| app.render_ui(ui, &eframe::Frame::_new_kittest()));
        });
        output.textures_delta.clear();
        tree = output.platform_output.accesskit_update;
    }
    let tree = tree.ok_or("missing accessibility tree")?;
    let node = |id| {
        tree.nodes
            .iter()
            .find(|(node_id, _)| *node_id == id)
            .map(|(_, node)| node)
    };
    let tabs_of = |name: &str| -> Option<Vec<(String, Option<bool>)>> {
        let (_, list) = tree
            .nodes
            .iter()
            .find(|(_, node)| node.role() == egui::Role::TabList && node.label() == Some(name))?;
        Some(
            list.children()
                .iter()
                .filter_map(|&id| node(id))
                .filter(|tab| tab.role() == egui::Role::Tab)
                .map(|tab| {
                    (
                        tab.label().unwrap_or_default().to_owned(),
                        tab.is_selected(),
                    )
                })
                .collect(),
        )
    };
    let selected = |label: &str, on: bool| (label.to_owned(), Some(on));
    assert_eq!(
        tabs_of("View").ok_or("missing View tab list")?,
        vec![selected("Requests", true), selected("Map", false)]
    );
    assert_eq!(
        tabs_of("Request outcome").ok_or("missing Request outcome tab list")?,
        vec![
            selected("All", true),
            selected("Responses", false),
            selected("Failures", false),
            selected("Tunnels", false),
        ]
    );
    assert_eq!(
        tabs_of("Request details").ok_or("missing Request details tab list")?,
        vec![
            selected("Headers", true),
            selected("Body", false),
            selected("Timing", false),
            selected("Process", false),
        ]
    );
    // The drag handle between the list and the details is a named separator.
    assert!(tree.nodes.iter().any(|(_, node)| {
        node.role() == egui::Role::Splitter && node.label() == Some("Resize panes")
    }));
    Ok(())
}

/// The text announced for the terminal: its text runs, one per line.
fn terminal_value(output: &egui::FullOutput) -> Option<String> {
    let nodes = &output.platform_output.accesskit_update.as_ref()?.nodes;
    let (_, terminal) = nodes
        .iter()
        .find(|(_, node)| node.role() == egui::Role::Terminal)?;
    let lines: Vec<&str> = terminal
        .children()
        .iter()
        .filter_map(|id| nodes.iter().find(|(node_id, _)| node_id == id))
        .filter_map(|(_, node)| node.value())
        .collect();
    Some(lines.join("\n"))
}

#[test]
fn docked_terminal_sits_above_the_status_bar_and_takes_the_keys()
-> Result<(), Box<dyn std::error::Error>> {
    use http_inspector_app::host::ShellTarget;

    let mut app = test_app(egui::Context::default());
    app.context.enable_accesskit();
    let size = Layout::WINDOW;
    // `render_frame` wraps the app in a CentralPanel with an 8px margin.
    let margin = 8.0;
    let status_top = size[1] - margin - Layout::STATUS_BAR_HEIGHT;
    let hidden = render_settled(&mut app, size);
    let count_y = text_center_y(&hidden, "0 requests")?;
    assert!(!hidden.iter().any(|item| item.text == "Restart"));

    let context = app.context.clone();
    let target = ShellTarget::new("127.0.0.1:18080".parse()?, None);
    app.terminal.toggle(Some(target), &context);
    assert!(app.terminal.is_visible());
    let shown = render_settled(&mut app, size);
    let header_top = status_top - Layout::TERMINAL_DEFAULT_HEIGHT + StrokeWidth::STRUCTURAL;
    let restart = text_center_y(&shown, "Restart")?;
    assert!(
        (header_top..=header_top + Layout::PANE_HEADER_HEIGHT).contains(&restart),
        "Restart at y={restart}, outside the terminal header from {header_top}"
    );
    // The status bar stays put; the main panes give up the height.
    assert!((text_center_y(&shown, "0 requests")? - count_y).abs() < 0.5);
    assert!(app.terminal.has_focus(&context));

    // Typed keys reach the shell, not the request list.
    let mut time = 1.0;
    let mut events = vec![
        egui::Event::Text("echo ok$((1+1))".to_owned()),
        egui::Event::Key {
            key: egui::Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        },
    ];
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        time += 0.02;
        let output = run_app_frame(&mut app, size, time, std::mem::take(&mut events));
        let value = terminal_value(&output).unwrap_or_default();
        if value.lines().any(|line| line.trim_end() == "ok2") {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "no shell output; screen:\n{value}"
        );
    }

    app.terminal.toggle(None, &context);
    assert!(!app.terminal.is_visible());
    let hidden_again = render_settled(&mut app, size);
    assert!(!hidden_again.iter().any(|item| item.text == "Restart"));
    // Showing it again keeps the same shell.
    app.terminal.toggle(None, &context);
    assert!(app.terminal.is_visible());
    app.terminal.close();
    assert!(!app.terminal.is_visible());
    Ok(())
}

#[test]
fn https_inspection_renders_status_without_authorization_warning_or_curl_prose()
-> Result<(), Box<dyn std::error::Error>> {
    use crate::i18n::{Language, LanguageSettings};

    for (language, https_label, stopped_label) in [
        (Language::English, "HTTPS on ▼", "Stopped"),
        (Language::Korean, "HTTPS 켬 ▼", "중지됨"),
    ] {
        let mut app = test_app(egui::Context::default());
        app.layout.language = LanguageSettings::fixed(language);
        app.session.capture_mut().set_https_inspection(true);

        let drawn = render_settled(&mut app, Layout::WINDOW);
        let texts: Vec<&str> = drawn.iter().map(|item| item.text.as_str()).collect();
        assert!(
            texts.iter().all(|text| {
                !text.contains("authorized to inspect")
                    && !text.contains("검사 권한")
                    && !text.to_ascii_lowercase().contains("curl")
            }),
            "{language:?}: unexpected authorization warning or curl prose in {texts:?}"
        );
        let _ = text_center_y(&drawn, https_label)?;
        let _ = text_center_y(&drawn, stopped_label)?;
    }
    Ok(())
}
