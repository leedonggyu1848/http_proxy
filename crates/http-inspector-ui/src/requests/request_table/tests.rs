#[test]
fn status_context_filter_uses_numeric_code() -> Result<(), Box<dyn std::error::Error>> {
    use http::{Method, StatusCode};
    use http_inspector_app::analysis::filter::FilterQuery;
    use http_inspector_app::exchange::{ExchangeBuilder, ResponseFixture};

    let record = ExchangeBuilder::http(Method::GET, "http://fixture.test/")?
        .respond(ResponseFixture::new(StatusCode::NOT_FOUND))?;
    let (key, value) =
        super::row_menu::field_filter(super::Field::Status, &record).ok_or("missing filter")?;
    let term = super::filter_menu::field_term(key, &value, false);
    assert_eq!(term, "status:404");
    let parsed = FilterQuery::parse(&term);
    assert!(parsed.diagnostics.is_empty());
    assert!(parsed.matches(&record));
    Ok(())
}

use super::keyboard::move_selection;
use super::*;
use crate::requests::outcome_view::status_rank;
use eframe::egui::Key;
use http_inspector_app::exchange::Outcome;

#[test]
fn moves_within_the_visible_row_order() {
    assert_eq!(move_selection(Key::ArrowDown, None, 0, 3), None);
    assert_eq!(move_selection(Key::End, None, 0, 3), None);
    assert_eq!(move_selection(Key::ArrowDown, None, 8, 3), Some(0));
    assert_eq!(move_selection(Key::ArrowUp, None, 8, 3), Some(7));
    assert_eq!(move_selection(Key::ArrowUp, Some(0), 8, 3), Some(0));
    assert_eq!(move_selection(Key::ArrowDown, Some(7), 8, 3), Some(7));
    assert_eq!(move_selection(Key::Home, Some(5), 8, 3), Some(0));
    assert_eq!(move_selection(Key::End, Some(0), 8, 3), Some(7));
    assert_eq!(move_selection(Key::PageUp, Some(5), 8, 3), Some(2));
    assert_eq!(move_selection(Key::PageUp, Some(2), 8, 3), Some(0));
    assert_eq!(move_selection(Key::PageDown, Some(3), 8, 3), Some(6));
    assert_eq!(move_selection(Key::PageDown, Some(6), 8, 3), Some(7));
}

#[test]
fn keyboard_selection_uses_sorted_filtered_records() -> Result<(), Box<dyn std::error::Error>> {
    use http::Method;
    use http_inspector_app::exchange::ExchangeBuilder;

    let mut records = Vec::new();
    for path in ["visible-z", "hidden", "visible-a", "visible-m"] {
        records.push(
            ExchangeBuilder::http(Method::GET, format!("http://fixture.test/{path}"))?
                .in_flight()?,
        );
    }

    let id_for = |path: &str| {
        records
            .iter()
            .find(|record| record.request().target().ends_with(path))
            .map(Exchange::id)
    };
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut table = RequestTable::new();
    table.sort = table.sort.toggled(Field::Target);
    let mut selected = id_for("/hidden");
    assert!(selected.is_some());
    for (key, editing, expected) in [
        (Key::ArrowDown, false, "/visible-a"),
        (Key::ArrowDown, false, "/visible-m"),
        (Key::End, true, "/visible-m"),
        (Key::End, false, "/visible-z"),
    ] {
        let expected = id_for(expected).ok_or("expected record was not captured")?;
        let input = egui::RawInput {
            events: vec![egui::Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            let mut query = "/visible".to_owned();
            let filter = ui.text_edit_singleline(&mut query);
            if editing {
                filter.request_focus();
            } else {
                filter.surrender_focus();
            }
            let rows = records
                .iter()
                .filter(|record| record.request().target().contains(query.as_str()))
                .collect();
            let shortcuts_allowed = crate::request_shortcuts_allowed(ui.ctx());
            if let Some(id) = table
                .show(
                    ui,
                    rows,
                    selected,
                    if shortcuts_allowed {
                        TableKeys::Navigate
                    } else {
                        TableKeys::Disabled
                    },
                    TableMenus::default(),
                )
                .selected
            {
                selected = Some(id);
            }
        });
        output.textures_delta.clear();
        assert_eq!(selected, Some(expected));
        assert!(!table.follow_newest);
        assert_accessible_requests(&output)?;
    }
    Ok(())
}

fn assert_accessible_requests(output: &egui::FullOutput) -> Result<(), Box<dyn std::error::Error>> {
    let tree = output
        .platform_output
        .accesskit_update
        .as_ref()
        .ok_or("missing accessibility tree")?;
    assert!(tree.nodes.iter().any(|(_, node)| {
        node.role() == egui::Role::ListBoxOption
            && node
                .label()
                .is_some_and(|label| label.contains("GET http://"))
    }));
    assert!(tree.nodes.iter().any(|(_, node)| {
        node.role() == egui::Role::ListBoxOption && node.is_selected() == Some(true)
    }));
    // Every column drag handle is a named separator, not an unknown node.
    for column in ["Method", "Path", "Duration"] {
        let name = format!("Resize {column} column");
        assert!(
            tree.nodes.iter().any(|(_, node)| {
                node.role() == egui::Role::Splitter && node.label() == Some(name.as_str())
            }),
            "missing {name}"
        );
    }
    Ok(())
}

#[test]
fn cycles_sort_through_ascending_descending_and_arrival() {
    let arrival = RequestTable::new().sort;
    let ascending = arrival.toggled(Field::Size);
    assert_eq!(ascending.field, Some(Field::Size));
    assert!(!ascending.descending);
    let descending = ascending.toggled(Field::Size);
    assert!(descending.descending);
    assert_eq!(descending.toggled(Field::Size), arrival);
    assert_eq!(descending.toggled(Field::Method).field, Some(Field::Method));
    assert_eq!(ascending.arrow(Field::Size), " ▲");
    assert_eq!(descending.arrow(Field::Size), " ▼");
    assert_eq!(descending.arrow(Field::Method), "");
}

#[test]
fn ranks_responses_by_status_before_other_outcomes() {
    assert!(status_rank(&Outcome::InFlight) > (0, 599));
    assert!(status_rank(&Outcome::Cancelled) > status_rank(&Outcome::InFlight));
}

#[test]
fn column_widths_adapt_between_narrow_and_wide_viewports() {
    let spacing = 8.0;
    let gutter = 14.0;

    // Minimum-width table pane (~360px): Method, Path, Status fit cleanly inside.
    let narrow = column_widths(360.0, spacing, gutter);
    assert!(narrow[0] >= Field::Method.min_width());
    assert!(narrow[1] >= 84.0);
    assert!(narrow[2] >= Field::Status.min_width());
    assert!(spacing.mul_add(2.0, narrow[0] + narrow[1] + narrow[2]) <= 360.0);

    // Medium table pane (~415px): 4 leading columns fit cleanly.
    let medium = column_widths(415.0, spacing, gutter);
    assert!(spacing.mul_add(3.0, medium[0] + medium[1] + medium[2] + medium[3]) <= 415.0);

    // Wide table pane (~740px): all six columns fit cleanly.
    let wide = column_widths(740.0, spacing, gutter);
    let wide_total = spacing.mul_add(5.0, wide.iter().sum::<f32>()) + gutter;
    assert!(wide_total <= 740.0);
    assert_eq!(wide.len(), 6);
    assert!(wide[1] > narrow[1]);
    assert!(wide[1] >= Layout::REQUEST_COLUMNS.path_min);
    assert!(wide[5] >= Field::Duration.min_width());

    // Extra-wide table pane (~860px): Path expands to take spare space.
    let extra_wide = column_widths(860.0, spacing, gutter);
    let extra_total = spacing.mul_add(5.0, extra_wide.iter().sum::<f32>()) + gutter;
    assert!(extra_total <= 860.0);
    assert!(extra_wide[1] >= 250.0);
}

fn header_left(shapes: &[egui::epaint::ClippedShape], label: &str) -> Option<f32> {
    fn find_in_shape(shape: &egui::Shape, label: &str) -> Option<f32> {
        match shape {
            egui::Shape::Text(text) if text.galley.text().trim() == label => {
                Some(text.visual_bounding_rect().left())
            }
            egui::Shape::Vec(items) => items.iter().find_map(|item| find_in_shape(item, label)),
            _ => None,
        }
    }
    shapes
        .iter()
        .find_map(|clipped| find_in_shape(&clipped.shape, label))
}

#[test]
fn manual_column_resize_expands_column_and_persists() -> Result<(), Box<dyn std::error::Error>> {
    let ctx = egui::Context::default();
    let mut table = RequestTable::new();
    let viewport = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(740.0, 300.0));
    let mut run = |events: Vec<egui::Event>| {
        let input = egui::RawInput {
            screen_rect: Some(viewport),
            events,
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE)
                .show(ui, |ui| {
                    let _ = table.show(
                        ui,
                        Vec::new(),
                        None,
                        TableKeys::Disabled,
                        TableMenus::default(),
                    );
                });
        });
        output.textures_delta.clear();
        output.shapes
    };

    let mut shapes = Vec::new();
    for _ in 0..3 {
        shapes = run(Vec::new());
    }
    assert!(header_left(&shapes, "Duration").is_some());
    assert!(header_left(&shapes, "Waterfall").is_none());
    let before_target = header_left(&shapes, "Path").ok_or("missing Path header")?;
    let before_size = header_left(&shapes, "Size").ok_or("missing Size header")?;

    // Column 0 resize handle sits halfway across the spacing between Method and Path.
    let handle_x = before_target - 4.0;
    let drag_y = 12.0;
    let _ = run(vec![egui::Event::PointerMoved(egui::pos2(
        handle_x, drag_y,
    ))]);
    let _ = run(vec![egui::Event::PointerButton {
        pos: egui::pos2(handle_x, drag_y),
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: egui::Modifiers::NONE,
    }]);
    let _ = run(vec![egui::Event::PointerMoved(egui::pos2(
        handle_x + 80.0,
        drag_y,
    ))]);
    let _ = run(vec![egui::Event::PointerButton {
        pos: egui::pos2(handle_x + 80.0, drag_y),
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: egui::Modifiers::NONE,
    }]);

    let settled = run(Vec::new());
    let after_target = header_left(&settled, "Path").ok_or("missing Path header after drag")?;
    let after_size = header_left(&settled, "Size").ok_or("missing Size header after drag")?;
    assert!(
        after_target > before_target + 60.0,
        "expected Method column expansion to shift Path right: before={before_target}, after={after_target}"
    );
    assert!(
        after_size > before_size + 60.0,
        "expected later columns to shift right instead of being crushed: before={before_size}, after={after_size}"
    );

    // Width stays preserved on subsequent frames while viewport width is unchanged.
    let next = run(Vec::new());
    let next_target =
        header_left(&next, "Path").ok_or("missing Path header on subsequent frame")?;
    assert!((next_target - after_target).abs() < 1.0);
    Ok(())
}

fn rendered_text_color(
    shapes: &[egui::epaint::ClippedShape],
    exact_text: &str,
) -> Option<egui::Color32> {
    fn find(shape: &egui::Shape, exact_text: &str) -> Option<egui::Color32> {
        match shape {
            egui::Shape::Text(text) if text.galley.text() == exact_text => {
                let section_color = text
                    .galley
                    .job
                    .sections
                    .first()
                    .map(|section| section.format.color)
                    .filter(|&color| color != egui::Color32::PLACEHOLDER);
                Some(
                    text.override_text_color
                        .or(section_color)
                        .unwrap_or(text.fallback_color),
                )
            }
            egui::Shape::Vec(items) => items.iter().find_map(|item| find(item, exact_text)),
            _ => None,
        }
    }
    shapes
        .iter()
        .find_map(|clipped| find(&clipped.shape, exact_text))
}

#[test]
fn method_tone_classifies_standard_and_other_methods() -> Result<(), Box<dyn std::error::Error>> {
    use http::Method;
    use method_tone::MethodTone;

    assert_eq!(MethodTone::of(&Method::GET), MethodTone::Get);
    assert_eq!(MethodTone::of(&Method::POST), MethodTone::Post);
    assert_eq!(MethodTone::of(&Method::PUT), MethodTone::Put);
    assert_eq!(MethodTone::of(&Method::PATCH), MethodTone::Patch);
    assert_eq!(MethodTone::of(&Method::DELETE), MethodTone::Delete);
    for other in [
        Method::HEAD,
        Method::OPTIONS,
        Method::CONNECT,
        Method::TRACE,
        Method::from_bytes(b"PROPFIND")?,
    ] {
        assert_eq!(MethodTone::of(&other), MethodTone::Other, "{other}");
    }
    Ok(())
}

#[test]
fn method_tone_colors_are_distinct_and_avoid_status_colors() {
    use std::collections::HashSet;

    use method_tone::MethodTone;

    for theme in [egui::Theme::Light, egui::Theme::Dark] {
        let tokens = ThemeTokens::for_theme(theme);
        let colored = [
            MethodTone::Get,
            MethodTone::Post,
            MethodTone::Put,
            MethodTone::Patch,
            MethodTone::Delete,
        ];
        let unique: HashSet<_> = colored.iter().map(|tone| tone.color(theme)).collect();
        assert_eq!(unique.len(), colored.len(), "{theme:?}");
        for tone in colored {
            let color = tone.color(theme);
            assert_ne!(color, tokens.status.ok, "{theme:?}: {tone:?}");
            assert_ne!(color, tokens.status.warn, "{theme:?}: {tone:?}");
            assert_ne!(color, tokens.status.error, "{theme:?}: {tone:?}");
            assert_ne!(color, tokens.text.primary, "{theme:?}: {tone:?}");
        }
        assert_eq!(
            MethodTone::Other.color(theme),
            tokens.text.primary,
            "{theme:?}"
        );
    }
}

#[test]
fn method_tone_colors_meet_aa_contrast_on_data_surfaces_including_selected() {
    use crate::style::theme::assert_readable_on_data;
    use crate::style::tokens::contrast_ratio;
    use method_tone::MethodTone;

    for theme in [egui::Theme::Light, egui::Theme::Dark] {
        let surfaces = ThemeTokens::for_theme(theme).surfaces;
        let selected_bg = surfaces.pane.blend(surfaces.selected);
        for tone in MethodTone::ALL {
            let color = tone.color(theme);
            assert_readable_on_data(theme, color);
            let ratio = contrast_ratio(color, selected_bg);
            assert!(
                ratio >= 4.5,
                "{theme:?}: {tone:?} on selected row background has contrast {ratio:.2}"
            );
        }
    }
}

#[test]
fn request_table_renders_method_colors_in_unselected_and_selected_rows()
-> Result<(), Box<dyn std::error::Error>> {
    use http::{Method, StatusCode};
    use http_inspector_app::exchange::{ExchangeBuilder, ResponseFixture};
    use method_tone::MethodTone;

    let methods = [
        (Method::GET, StatusCode::OK),
        (Method::POST, StatusCode::CREATED),
        (Method::PUT, StatusCode::OK),
        (Method::PATCH, StatusCode::BAD_REQUEST),
        (Method::DELETE, StatusCode::INTERNAL_SERVER_ERROR),
        (Method::HEAD, StatusCode::OK),
    ];
    let mut records = Vec::with_capacity(methods.len());
    for (index, (method, status)) in methods.iter().enumerate() {
        let record =
            ExchangeBuilder::http(method.clone(), format!("http://fixture.test/item/{index}"))?
                .respond(ResponseFixture::new(*status))?;
        records.push(record);
    }
    let refs: Vec<&Exchange> = records.iter().collect();

    let patch_id = records.get(3).ok_or("missing PATCH record")?.id();
    let delete_id = records.get(4).ok_or("missing DELETE record")?.id();

    let viewport = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(780.0, 260.0));
    for theme in [egui::Theme::Light, egui::Theme::Dark] {
        let ctx = egui::Context::default();
        let _settings = crate::style::theme::ThemeSettings::new(&ctx);
        ctx.set_theme(theme);
        let mut table = RequestTable::new();

        for selected in [None, Some(patch_id), Some(delete_id)] {
            let mut shapes = Vec::new();
            for _ in 0..2 {
                let mut output = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(viewport),
                        ..Default::default()
                    },
                    |ui| {
                        egui::CentralPanel::default()
                            .frame(egui::Frame::NONE)
                            .show(ui, |ui| {
                                let _ = table.show(
                                    ui,
                                    refs.clone(),
                                    selected,
                                    TableKeys::Disabled,
                                    TableMenus::default(),
                                );
                            });
                    },
                );
                output.textures_delta.clear();
                shapes = output.shapes;
            }
            for (method, _) in &methods {
                let expected = MethodTone::of(method).color(theme);
                let actual = rendered_text_color(&shapes, method.as_str());
                assert_eq!(
                    actual,
                    Some(expected),
                    "{theme:?} selected={selected:?} method={method}"
                );
            }
        }
    }
    Ok(())
}
