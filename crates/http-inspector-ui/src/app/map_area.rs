//! Draws the Map tree, detail, and graph areas.

use super::{InspectorApp, can_dock_graph_legend, split_graph_legend, split_panes};
use crate::i18n::Language;
use crate::map::{DetailInput, MapAction, MapPanel, MapSubView};
use crate::style::tokens::Layout;
use eframe::egui;

impl InspectorApp {
    /// Map main area: tree or graph on the left, with the selected node's detail
    /// on the right. The pane header holds the view tabs and the map actions.
    pub(super) fn map_area(
        &mut self,
        ui: &mut egui::Ui,
        height: f32,
        shortcuts_allowed: bool,
    ) -> Option<MapAction> {
        let lang = self.language();
        let save_busy = self.dialogs.save.is_busy();
        if self.map.panel.sub_view == MapSubView::Graph {
            return self.map_graph_area(ui, height, save_busy, shortcuts_allowed, lang);
        }

        let mut share = self.layout.detail_share;
        let action = split_panes(
            ui,
            height,
            &mut share,
            (
                "map-main-area",
                "map-split",
                "map-tree-pane",
                "map-detail-pane",
            ),
            lang,
            |left_ui, right_ui| {
                let header = self.map.panel.header(
                    left_ui,
                    self.session.analysis().url_map(),
                    save_busy,
                    lang,
                );
                self.map.panel.tree_filters(left_ui, lang);
                self.map.panel.show_tree_pane(
                    left_ui,
                    self.session.analysis().url_map(),
                    shortcuts_allowed,
                    lang,
                );
                let detail = self.map.panel.show_detail_pane(
                    right_ui,
                    &DetailInput {
                        map: self.session.analysis().url_map(),
                        records: self.session.records(),
                        schemas: self.session.analysis().endpoint_schemas(),
                        shortcuts_allowed,
                        lang,
                    },
                );
                detail.or(header)
            },
        );
        self.layout.detail_share = share;
        action
    }

    fn map_graph_area(
        &mut self,
        ui: &mut egui::Ui,
        height: f32,
        save_busy: bool,
        shortcuts_allowed: bool,
        lang: Language,
    ) -> Option<MapAction> {
        let mut share = self.layout.detail_share;
        let action = split_panes(
            ui,
            height,
            &mut share,
            (
                "map-main-area",
                "map-split",
                "map-graph-pane",
                "map-detail-pane",
            ),
            lang,
            |left_ui, right_ui| {
                let header = self.map.panel.header(
                    left_ui,
                    self.session.analysis().url_map(),
                    save_busy,
                    lang,
                );
                self.show_graph_body(left_ui, lang);
                let detail = self.map.panel.show_detail_pane(
                    right_ui,
                    &DetailInput {
                        map: self.session.analysis().url_map(),
                        records: self.session.records(),
                        schemas: self.session.analysis().endpoint_schemas(),
                        shortcuts_allowed,
                        lang,
                    },
                );
                detail.or(header)
            },
        );
        self.layout.detail_share = share;
        action
    }

    fn show_graph_body(&mut self, main: &mut egui::Ui, lang: Language) {
        let rect = main.max_rect();
        let body_rect =
            egui::Rect::from_min_max(egui::pos2(rect.left(), main.cursor().top()), rect.max);
        let url_map = self.session.analysis().url_map();
        if self.map.panel.legend_open
            && body_rect.width() >= Layout::MIN_DETAIL_WIDTH + Layout::GRAPH_LEGEND_DEFAULT_WIDTH
            && can_dock_graph_legend(body_rect.width())
        {
            let mut legend_width = self.map.panel.legend_width;
            split_graph_legend(
                main,
                body_rect,
                &mut legend_width,
                lang,
                |canvas_ui, legend_ui| {
                    self.map.panel.show_graph_pane(canvas_ui, url_map, lang);
                    MapPanel::show_graph_legend(legend_ui, lang);
                },
            );
            self.map.panel.legend_width = legend_width;
        } else {
            let mut canvas_ui = main.new_child(
                egui::UiBuilder::new()
                    .id_salt("map-graph-canvas")
                    .max_rect(body_rect)
                    .layout(egui::Layout::top_down(egui::Align::Min)),
            );
            canvas_ui.shrink_clip_rect(body_rect);
            self.map
                .panel
                .show_graph_pane(&mut canvas_ui, url_map, lang);
        }
    }
}
