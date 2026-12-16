//! Map pane header controls: sub-view tabs, tree filter bar, graph actions,
//! and the export menu.

use super::{
    MapAction, MapDestination, MapExportFormat, MapPanel, MapSubView, SaveControls, graph_pane,
    graph_selection::NeighborDirection,
};
use crate::i18n::{self, Language, domain};
use crate::style::tokens::Layout;
use crate::workbench::{controls, text};
use eframe::egui;
use http_inspector_app::analysis::url_map::{
    ContentTypeFilter, ForceLayout, PartyFilter, SortDirection, StatusFilter, TreeSortField, UrlMap,
};

impl MapPanel {
    pub(super) fn sub_view_tabs(&self, ui: &mut egui::Ui, lang: Language) -> Option<MapAction> {
        let map = lang.map();
        controls::tab_list(ui, map.map_view, |ui| {
            let mut action = None;
            for (view, label) in [
                (MapSubView::Tree, lang.shared().tree),
                (MapSubView::Graph, map.graph),
            ] {
                if controls::text_tab(ui, self.sub_view == view, label).clicked()
                    && self.sub_view != view
                {
                    action = Some(MapAction::Navigate(MapDestination::Tab(view)));
                }
            }
            action
        })
    }

    pub(super) fn tree_controls(&mut self, ui: &mut egui::Ui, lang: Language) {
        let map = lang.map();
        let shared = lang.shared();
        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
        choice_menu(ui, &mut self.filter.status, &StatusFilter::ALL, |option| {
            domain::status_filter(lang, option)
        });
        choice_menu(
            ui,
            &mut self.filter.content_type,
            &ContentTypeFilter::ALL,
            |option| domain::content_type_filter(lang, option),
        );
        choice_menu(ui, &mut self.filter.party, &PartyFilter::ALL, |option| {
            domain::party_filter(lang, option)
        });
        let fold = controls::ghost_toggle(
            ui,
            self.filter.fold_ids,
            map.fold_ids,
            Layout::PANE_BUTTON_HEIGHT,
        )
        .on_hover_text(map.tooltips.fold_ids_hint);
        if fold.clicked() {
            self.filter.fold_ids = !self.filter.fold_ids;
        }
        let sort = i18n::map::sort_label(lang, domain::tree_sort_field(lang, self.sort));
        wrap_before(ui, &[&text::menu_label(&sort), self.direction.arrow()]);
        tree_menu(ui, &sort, |ui| {
            for option in TreeSortField::ALL {
                if ui
                    .selectable_value(
                        &mut self.sort,
                        option,
                        domain::tree_sort_field(lang, option),
                    )
                    .changed()
                {
                    self.direction = if option == TreeSortField::Name {
                        SortDirection::Asc
                    } else {
                        SortDirection::Desc
                    };
                }
            }
        });
        let direction = match self.direction {
            SortDirection::Asc => map.tooltips.ascending,
            SortDirection::Desc => map.tooltips.descending,
        };
        if ui
            .add(controls::ghost(
                self.direction.arrow(),
                Layout::PANE_BUTTON_HEIGHT,
            ))
            .accessible_name(direction)
            .on_hover_text(direction)
            .clicked()
        {
            self.direction = self.direction.toggled();
        }
        wrap_before(ui, &[shared.expand_all, shared.collapse_all]);
        for (label, expanded) in [(shared.expand_all, true), (shared.collapse_all, false)] {
            if ui
                .add(controls::ghost(label, Layout::PANE_BUTTON_HEIGHT))
                .clicked()
            {
                self.set_all_expanded(expanded);
            }
        }
    }

    pub(super) fn sync_graph_header(&mut self, graph_map: &UrlMap) {
        self.layout.sync(graph_map.graph());
        let before = self.graph_selection.hosts.clone();
        self.graph_selection
            .retain_visible(self.layout.nodes().iter().map(|node| node.host.as_str()));
        if self.graph_selection.hosts != before {
            self.sync_graph_detail(graph_map);
        }
    }

    /// Relayout and display controls for the graph pane.
    pub(super) fn graph_actions(&mut self, ui: &mut egui::Ui, lang: Language) {
        let map = lang.map();
        if ui
            .add(controls::ghost(map.relayout, Layout::PANE_BUTTON_HEIGHT))
            .on_hover_text(map.tooltips.relayout_hint)
            .clicked()
        {
            self.layout = ForceLayout::new(self.layout.max_domains());
            self.viewport.reset();
        }
        let mut limit = self.layout.max_domains();
        let _ = controls::ghost_menu(
            ui,
            text::menu_label(&i18n::map::top_domains(lang, limit)),
            Layout::PANE_BUTTON_HEIGHT,
            |ui| {
                for count in [15_usize, 40, 80, 150] {
                    ui.selectable_value(&mut limit, count, i18n::map::top_domains(lang, count));
                }
            },
        );
        self.layout.set_max_domains(limit);
        let _ = controls::ghost_settings_menu(
            ui,
            text::menu_label(map.edges),
            Layout::PANE_BUTTON_HEIGHT,
            |ui| graph_pane::edges_menu(ui, &mut self.edge_visibility, lang),
        );
        let legend =
            controls::ghost_toggle(ui, self.legend_open, map.legend, Layout::PANE_BUTTON_HEIGHT)
                .on_hover_text(map.tooltips.legend_hint);
        if legend.clicked() {
            self.legend_open = !self.legend_open;
        }
    }

    pub(super) fn graph_selection_actions(
        ui: &mut egui::Ui,
        lang: Language,
    ) -> Option<GraphCommand> {
        let map = lang.map();
        controls::ghost_menu(
            ui,
            text::menu_label(map.selection_actions),
            Layout::PANE_BUTTON_HEIGHT,
            |ui| {
                if ui.button(map.fit_selection).clicked() {
                    return Some(GraphCommand::Fit);
                }
                if ui.button(map.expand_neighbors).clicked() {
                    return Some(GraphCommand::Expand(NeighborDirection::All));
                }
                if ui.button(map.add_callers).clicked() {
                    return Some(GraphCommand::Expand(NeighborDirection::Callers));
                }
                if ui.button(map.add_targets).clicked() {
                    return Some(GraphCommand::Expand(NeighborDirection::Targets));
                }
                ui.separator();
                if ui.button(map.isolate).clicked() {
                    return Some(GraphCommand::Isolate);
                }
                if ui.button(map.hide_selected).clicked() {
                    return Some(GraphCommand::Hide);
                }
                None
            },
        )
        .inner
        .flatten()
    }

    pub(super) fn graph_hidden_status(&mut self, ui: &mut egui::Ui, lang: Language) {
        let hidden = self.graph_selection.hidden_hosts.len();
        if hidden == 0 {
            return;
        }
        // While the blank-canvas menu offers Show all, the header copy keeps
        // its space but is not drawn, so nothing shifts and one copy shows.
        if ui
            .add_visible(
                !self.graph_menu.show_all_open,
                controls::ghost(lang.map().show_all, Layout::PANE_BUTTON_HEIGHT),
            )
            .clicked()
        {
            self.graph_selection.show_all();
        }
        ui.label(i18n::map::hidden_domains(lang, hidden));
    }

    pub(super) fn apply_graph_command(&mut self, map: &UrlMap, command: GraphCommand) {
        match command {
            GraphCommand::Fit => self.fit_selection = graph_pane::FitRequest::Selection,
            GraphCommand::Expand(direction) => self.graph_selection.expand_neighbors(
                map.graph(),
                self.layout.nodes().iter().map(|node| node.host.clone()),
                self.edge_visibility,
                direction,
            ),
            GraphCommand::Isolate => self
                .graph_selection
                .isolate(self.layout.nodes().iter().map(|node| node.host.clone())),
            GraphCommand::Hide => self.graph_selection.hide_selected(),
        }
        self.sync_graph_detail(map);
    }

    pub(super) fn export_menu(
        ui: &mut egui::Ui,
        map: &UrlMap,
        save: &SaveControls,
        lang: Language,
    ) -> Option<MapAction> {
        let text_cat = lang.map();
        let has_data = map.node_count() > 0;
        ui.add_enabled_ui(!save.is_busy() && has_data, |ui| {
            let menu = controls::ghost_menu(
                ui,
                text::menu_label(text_cat.export),
                Layout::PANE_BUTTON_HEIGHT,
                |ui| {
                    ui.label(lang.save().save_directory);
                    let mut action = save
                        .directory_field(ui, lang, "map-export-directory")
                        .into_iter()
                        .next()
                        .map(MapAction::SaveMenu);
                    ui.separator();
                    for (separator, label, chosen) in [
                        (
                            false,
                            text_cat.save_tree_text,
                            MapAction::Export(MapExportFormat::TreeText),
                        ),
                        (
                            false,
                            text_cat.save_map_json,
                            MapAction::Export(MapExportFormat::TreeJson),
                        ),
                        (
                            true,
                            text_cat.save_graph_mermaid,
                            MapAction::Export(MapExportFormat::GraphMermaid),
                        ),
                        (
                            false,
                            text_cat.save_graph_dot,
                            MapAction::Export(MapExportFormat::GraphDot),
                        ),
                        (
                            true,
                            text_cat.copy_mermaid,
                            MapAction::Copy(MapExportFormat::GraphMermaid),
                        ),
                        (
                            false,
                            text_cat.copy_dot,
                            MapAction::Copy(MapExportFormat::GraphDot),
                        ),
                    ] {
                        if separator {
                            ui.separator();
                        }
                        if ui.button(label).clicked() {
                            action = Some(chosen);
                            ui.close();
                        }
                    }
                    action
                },
            );
            menu.inner.flatten()
        })
        .inner
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum GraphCommand {
    Fit,
    Expand(NeighborDirection),
    Isolate,
    Hide,
}

fn tree_menu(ui: &mut egui::Ui, label: &str, contents: impl FnOnce(&mut egui::Ui)) {
    let label = text::menu_label(label);
    wrap_before(ui, &[&label]);
    let _ = controls::ghost_menu(ui, label, Layout::PANE_BUTTON_HEIGHT, contents);
}

/// A Ghost menu that shows the current choice of `value` and lists the
/// others.
fn choice_menu<T: Copy + PartialEq>(
    ui: &mut egui::Ui,
    value: &mut T,
    options: &[T],
    label: impl Fn(T) -> &'static str,
) {
    tree_menu(ui, label(*value), |ui| {
        for &option in options {
            ui.selectable_value(value, option, label(option));
        }
    });
}

// A menu owns a child UI, so wrap the group before that UI can inherit a sliver of width.
fn wrap_before(ui: &mut egui::Ui, labels: &[&str]) {
    let gap = ui.spacing().item_spacing.x;
    let needed = labels
        .iter()
        .map(|label| controls::button_width(ui, label) + gap)
        .sum::<f32>()
        - gap;
    if ui.available_rect_before_wrap().width() < needed && ui.max_rect().width() >= needed {
        ui.end_row();
    }
}
