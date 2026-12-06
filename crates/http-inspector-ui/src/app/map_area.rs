//! Draws the Map tree, detail, and graph areas.

use super::{
    InspectorApp, can_dock_graph_legend, paint_pane_surfaces, split_graph_legend, split_panes,
};
use crate::i18n::Language;
use crate::map::MapAction;
use crate::map::{MapPanel, MapSubView};
use eframe::egui;

impl InspectorApp {
    /// Map main area: split tree + detail panes in Tree sub-view, or full-width
    /// relationship graph canvas (with an optional docked right legend pane) in
    /// Graph sub-view. The pane header holds the view tabs and the map actions.
    pub(super) fn map_area(
        &mut self,
        ui: &mut egui::Ui,
        height: f32,
        shortcuts_allowed: bool,
    ) -> Option<MapAction> {
        let lang = self.language();
        let save_busy = self.dialogs.save.is_busy();
        if self.map.panel.sub_view == MapSubView::Graph {
            return self.map_graph_area(ui, height, save_busy, lang);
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
                    self.session.analysis().url_map(),
                    self.session.records(),
                    self.session.analysis().endpoint_schemas(),
                    lang,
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
        lang: Language,
    ) -> Option<MapAction> {
        let size = egui::vec2(ui.available_width(), height);
        let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
        let mut main = ui.new_child(
            egui::UiBuilder::new()
                .id_salt("map-graph-area")
                .max_rect(rect)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        main.shrink_clip_rect(rect);
        main.spacing_mut().item_spacing.y = 0.0;
        paint_pane_surfaces(&main, [rect, egui::Rect::NOTHING]);
        let action = self.map.panel.header(
            &mut main,
            self.session.analysis().url_map(),
            save_busy,
            lang,
        );
        let body_rect =
            egui::Rect::from_min_max(egui::pos2(rect.left(), main.cursor().top()), rect.max);
        let url_map = self.session.analysis().url_map();
        if self.map.panel.legend_open && can_dock_graph_legend(body_rect.width()) {
            let mut legend_width = self.map.panel.legend_width;
            split_graph_legend(
                &mut main,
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
        action
    }
}
