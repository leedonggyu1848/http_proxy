//! Header actions for the selected URL map node.

use eframe::egui::{self, RichText};
use http_inspector_app::analysis::url_map::{RequestScope, ViewNode};

use super::{MapAction, header_controls::GraphCommand};
use crate::i18n::Language;
use crate::style::{fonts, theme::Palette, tokens::Layout};
use crate::workbench::{chrome, controls};

/// The pane header: the node URL and actions for the current map view (D22).
pub(super) fn show(
    ui: &mut egui::Ui,
    node: &ViewNode,
    show_in_tree: bool,
    show_selection: bool,
    lang: Language,
    show_in_tree_clicked: &mut bool,
) -> (Option<MapAction>, Option<GraphCommand>) {
    let map_text = lang.map();
    chrome::pane_header(ui, "map-detail-header", |ui| {
        let action = ui
            .with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                controls::ghost_style(ui);
                let full_width = controls::button_width(ui, map_text.show_in_requests)
                    + if show_in_tree {
                        controls::button_width(ui, map_text.show_in_tree)
                            + ui.spacing().item_spacing.x
                    } else {
                        0.0
                    };
                let compact = ui.available_width() < full_width + 100.0;
                let requests_label = if compact {
                    map_text.show_in_requests_compact
                } else {
                    map_text.show_in_requests
                };
                let requests = ui.add(controls::ghost(requests_label, Layout::PANE_BUTTON_HEIGHT));
                if compact {
                    ui.ctx().accesskit_node_builder(requests.id, |node| {
                        node.set_label(map_text.show_in_requests);
                    });
                }
                let clicked = requests
                    .on_hover_text(map_text.tooltips.show_in_requests_hint)
                    .clicked();
                if show_in_tree {
                    let tree_label = if compact {
                        map_text.show_in_tree_compact
                    } else {
                        map_text.show_in_tree
                    };
                    let tree = ui.add(controls::ghost(tree_label, Layout::PANE_BUTTON_HEIGHT));
                    if compact {
                        ui.ctx().accesskit_node_builder(tree.id, |node| {
                            node.set_label(map_text.show_in_tree);
                        });
                    }
                    *show_in_tree_clicked = tree
                        .on_hover_text(map_text.tooltips.show_in_tree_hint)
                        .clicked();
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
                (clicked, command)
            })
            .inner;
        (
            action
                .0
                .then(|| MapAction::ShowInRequests(RequestScope::subtree(node.key.clone()))),
            action.1,
        )
    })
}
