use eframe::egui::{self, Key};
use http_inspector_app::analysis::url::{OriginKey, PathSegmentPattern};
use http_inspector_app::analysis::url_map::ViewNodeKey;
use http_inspector_ui_model::endpoint_view::EndpointRow;

use super::{EndpointTableState, TableContext, TableScope, move_selection, row_id, show};
use crate::i18n::Language;
use crate::map::endpoint_cache::resolve_selection;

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
        requests,
        errors: 0,
    }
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
fn move_selection_clamps_and_steps_by_key() {
    assert_eq!(move_selection(Key::ArrowDown, Some(0), 5, 3), Some(1));
    assert_eq!(move_selection(Key::ArrowDown, Some(4), 5, 3), Some(4));
    assert_eq!(move_selection(Key::ArrowUp, Some(0), 5, 3), Some(0));
    assert_eq!(move_selection(Key::ArrowUp, Some(2), 5, 3), Some(1));
    assert_eq!(move_selection(Key::Home, Some(3), 5, 3), Some(0));
    assert_eq!(move_selection(Key::End, Some(1), 5, 3), Some(4));
    assert_eq!(move_selection(Key::PageDown, Some(0), 10, 4), Some(4));
    assert_eq!(move_selection(Key::PageUp, Some(6), 10, 4), Some(2));
    assert_eq!(move_selection(Key::ArrowDown, None, 0, 4), None);
    assert_eq!(move_selection(Key::Enter, Some(0), 5, 3), None);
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
