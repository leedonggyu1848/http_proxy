//! Header actions for the selected URL map node.

use eframe::egui::{self, RichText};
use http_inspector_app::analysis::url_map::{RequestScope, ViewNode};

use super::{MapAction, header_controls::GraphCommand};
use crate::i18n::Language;
use crate::style::{fonts, theme::Palette, tokens::Layout};
use crate::workbench::{chrome, controls};

pub(super) enum Navigation {
    Overview,
    Tree,
}

/// The pane header: the node URL and actions for the current map view (D22).
pub(super) fn show(
    ui: &mut egui::Ui,
    node: &ViewNode,
    show_in_tree: bool,
    show_selection: bool,
    lang: Language,
) -> (Option<MapAction>, Option<Navigation>, Option<GraphCommand>) {
    let map = lang.map();
    chrome::pane_header(ui, "map-detail-header", |ui| {
        controls::ghost_style(ui);
        let nav_label = if show_in_tree {
            map.show_in_tree
        } else {
            map.back_to_endpoints
        };
        let full_width = controls::button_width(ui, map.subtree_requests)
            + controls::button_width(ui, nav_label)
            + ui.spacing().item_spacing.x
            + Layout::ENDPOINT_DOC_TITLE_MIN_WIDTH;
        let compact = ui.available_width() < full_width;
        let mut navigation = (!show_in_tree
            && ui
                .add(controls::ghost(
                    map.back_to_endpoints,
                    Layout::PANE_BUTTON_HEIGHT,
                ))
                .accessible_name(map.all_endpoints)
                .on_hover_text(map.all_endpoints)
                .clicked())
        .then_some(Navigation::Overview);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let clicked = action_button(
                ui,
                compact,
                map.subtree_requests,
                map.show_in_requests_compact,
                map.tooltips.show_in_requests_hint,
            );
            if show_in_tree
                && action_button(
                    ui,
                    compact,
                    map.show_in_tree,
                    map.show_in_tree_compact,
                    map.tooltips.show_in_tree_hint,
                )
            {
                navigation = Some(Navigation::Tree);
            }
            let command = show_selection
                .then(|| super::MapPanel::graph_selection_actions(ui, lang))
                .flatten();
            let url = node.key.display_url();
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.add(
                    egui::Label::new(
                        RichText::new(&url)
                            .font(fonts::data())
                            .color(Palette::of(ui).text),
                    )
                    .truncate(),
                )
                .on_hover_text(url);
            });
            let action =
                clicked.then(|| MapAction::ShowInRequests(RequestScope::subtree(node.key.clone())));
            (action, navigation, command)
        })
        .inner
    })
}

fn action_button(ui: &mut egui::Ui, compact: bool, full: &str, short: &str, hint: &str) -> bool {
    ui.add(controls::ghost(
        if compact { short } else { full },
        Layout::PANE_BUTTON_HEIGHT,
    ))
    .accessible_name(full)
    .on_hover_text(hint)
    .clicked()
}
