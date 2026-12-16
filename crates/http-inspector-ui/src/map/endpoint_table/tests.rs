use eframe::egui::{self, Key};
use http_inspector_app::analysis::url::{OriginKey, PathSegmentPattern};
use http_inspector_app::analysis::url_map::ViewNodeKey;
use http_inspector_ui_model::endpoint_view::EndpointRow;

use super::{EndpointTableState, TableContext, TableScope, row_id, show};
use crate::i18n::Language;
use crate::map::endpoint_cache::resolve_selection;
use crate::workbench::table_rows::has_visible_text;

fn row(path: &[&str], method: &str, requests: u64) -> EndpointRow {
    EndpointRow {
        key: ViewNodeKey {
            origin: OriginKey::new("http", "shop.test", None),
            path: path
                .iter()
                .map(|seg| PathSegmentPattern::Literal((*seg).to_owned()))
                .collect(),
        },
        method: method.to_owned(),
        sources: Box::default(),
        requests,
        errors: 0,
        average: None,
    }
}

#[test]
fn only_hide_the_origin_shared_by_every_search_result() {
    let catalog = row(&["catalog"], "GET", 2);
    let mut api = row(&["catalog"], "GET", 1);
    api.key.origin = OriginKey::new("http", "api.test", None);
    let mut secure = row(&["catalog"], "GET", 1);
    secure.key.origin = OriginKey::new("https", "shop.test", None);
    let rows = [catalog, api, secure];
    let label = |indices: &[usize]| {
        let url = "http://shop.test/catalog";
        url.get(super::overview_prefix_bytes(&rows, indices)..)
    };
    assert_eq!(label(&[0]), Some("/catalog"));
    assert_eq!(label(&[0, 1]), Some("shop.test/catalog"));
    assert_eq!(label(&[0, 1, 2]), Some("http://shop.test/catalog"));
}

#[test]
fn resolve_selection_resets_on_node_change_preserves_by_key_and_falls_back() {
    let orders = row(&["api", "orders"], "GET", 5);
    let cart = row(&["api", "cart"], "POST", 3);
    let items = row(&["api", "items"], "DELETE", 1);
    let rows = vec![orders.clone(), cart.clone(), items.clone()];

    // Empty list has no selection.
    assert_eq!(resolve_selection(&[], false, None), None);

    // Node change always resets to the first (most requested) row.
    let prev = (cart.key.clone(), cart.method.clone());
    assert_eq!(resolve_selection(&rows, true, Some(&prev)), Some(0));

    // Same node preserves selection by (ViewNodeKey, method) even after reordering.
    let reordered = vec![items.clone(), orders.clone(), cart];
    assert_eq!(resolve_selection(&reordered, false, Some(&prev)), Some(2));

    // If the previously selected endpoint disappears, fall back to the first row.
    let without_cart = vec![orders, items];
    assert_eq!(
        resolve_selection(&without_cart, false, Some(&prev)),
        Some(0)
    );
}

#[test]
fn arrow_navigation_keeps_focus_on_selected_rendered_row() {
    let rows = vec![
        row(&["api", "orders"], "GET", 5),
        row(&["api", "cart"], "POST", 3),
        row(&["api", "items"], "DELETE", 1),
    ];
    let node_key = ViewNodeKey {
        origin: OriginKey::new("http", "shop.test", None),
        path: vec![PathSegmentPattern::Literal("api".to_owned())],
    };
    let ctx = egui::Context::default();
    let mut state = EndpointTableState::default();
    let mut selected = Some(0);
    let input = |events| egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(600.0, 400.0),
        )),
        events,
        ..Default::default()
    };
    let render = |events, selected: &mut Option<usize>, state: &mut EndpointTableState| {
        let mut output = ctx.run_ui(input(events), |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                let table = TableContext {
                    scope: TableScope::Node(&node_key),
                    rows: &rows,
                    revision: 0,
                    selected: *selected,
                    shortcuts_allowed: true,
                    lang: Language::English,
                };
                *selected = show(ui, &table, state).or(*selected);
            });
        });
        output.textures_delta.clear();
    };

    render(Vec::new(), &mut selected, &mut state);
    let Some(first_row) = rows.first() else {
        return;
    };
    ctx.memory_mut(|memory| memory.request_focus(row_id(&TableScope::Node(&node_key), first_row)));
    render(Vec::new(), &mut selected, &mut state);
    assert!(ctx.memory(|memory| memory.has_focus(row_id(&TableScope::Node(&node_key), first_row))));
    for (key, expected) in [(Key::ArrowDown, 1), (Key::ArrowUp, 0)] {
        render(
            vec![egui::Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
            &mut selected,
            &mut state,
        );
        assert_eq!(selected, Some(expected));
        let Some(expected_row) = rows.get(expected) else {
            return;
        };
        assert!(
            ctx.memory(
                |memory| memory.has_focus(row_id(&TableScope::Node(&node_key), expected_row))
            ),
            "focus moved away from selected row after {key:?}"
        );
    }
}

#[test]
fn end_key_scrolls_offscreen_endpoint_into_view_and_selects_accesskit_row()
-> Result<(), Box<dyn std::error::Error>> {
    let rows: Vec<_> = (0..20)
        .map(|index| row(&["api", &format!("item-{index:02}")], "GET", 1))
        .collect();
    let node_key = ViewNodeKey {
        origin: OriginKey::new("http", "shop.test", None),
        path: vec![PathSegmentPattern::Literal("api".to_owned())],
    };
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut state = EndpointTableState::default();
    let mut selected = Some(0);
    let mut render = |events| {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(600.0, 400.0),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    let table = TableContext {
                        scope: TableScope::Node(&node_key),
                        rows: &rows,
                        revision: 0,
                        selected,
                        shortcuts_allowed: true,
                        lang: Language::English,
                    };
                    selected = show(ui, &table, &mut state).or(selected);
                });
            },
        );
        output.textures_delta.clear();
        output
    };

    let first = render(Vec::new());
    assert!(!has_visible_text(&first, "/item-19"));
    let first_row = rows.first().ok_or("missing first endpoint")?;
    ctx.memory_mut(|memory| memory.request_focus(row_id(&TableScope::Node(&node_key), first_row)));
    let _ = render(Vec::new());
    let end = render(vec![egui::Event::Key {
        key: Key::End,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }]);
    assert_eq!(selected, Some(19));
    assert!(
        has_visible_text(&end, "/item-19"),
        "last endpoint was not painted after scrolling"
    );
    let tree = end
        .platform_output
        .accesskit_update
        .as_ref()
        .ok_or("missing accessibility tree")?;
    assert!(
        tree.nodes.iter().any(|(_, node)| {
            node.role() == egui::Role::ListBoxOption
                && node.label().is_some_and(|label| label.contains("/item-19"))
                && node.is_selected() == Some(true)
        }),
        "last endpoint was not selected in AccessKit after scrolling"
    );
    Ok(())
}
