//! Right-hand detail pane for the selected URL map node.
//!
//! Privacy invariant: query parameter values are never shown anywhere in this
//! pane. Matching requests display path-only URLs with query parameter *names*
//! only.

use std::collections::HashSet;

use eframe::egui::{self, RichText};
use http_inspector_app::analysis::endpoint_schema::EndpointSchemas;
use http_inspector_app::analysis::filter::RecordList;
use http_inspector_app::analysis::url_map::{RequestScope, ViewNode, ViewNodeKey};
use http_inspector_app::exchange::{Exchange, RecordId};

use super::detail_header::Navigation;
use super::endpoint_cache::{EndpointCache, ProjectionStamp};
use super::endpoint_table::{self, EndpointTableState, TableContext, TableScope};
use super::header_controls::GraphCommand;
use super::recent_requests::{MAX_INLINE_REQUESTS, TargetPreview, safe_display_target};
use super::{MapAction, endpoint_view, node_summary, recent_requests};
use crate::i18n::Language;
use crate::style::fonts;
use crate::style::theme::Palette;
use crate::style::tokens::Layout;
use crate::workbench::{chrome, controls, tree};

/// Caches which retained [`Exchange`]s in [`RecordList`] fall in a
/// [`RequestScope`] so steady UI frames never re-parse up to 2,000 request URLs.
#[derive(Default)]
pub(crate) struct RecordMatchCache {
    key: Option<RequestScope>,
    revision: Option<u64>,
    has_previews: bool,
    matched_count: usize,
    matched_ids: HashSet<RecordId>,
    newest_previews: Vec<(usize, TargetPreview)>,
}

impl RecordMatchCache {
    pub(crate) fn clear(&mut self) {
        self.key = None;
        self.revision = None;
        self.has_previews = false;
        self.matched_count = 0;
        self.matched_ids.clear();
        self.newest_previews.clear();
    }

    pub(crate) fn sync(
        &mut self,
        key: &RequestScope,
        records: &RecordList<Exchange>,
        build_previews: bool,
    ) {
        let revision = records.revision();
        let previews_ready = !build_previews || self.has_previews;
        if self.key.as_ref() == Some(key) && self.revision == Some(revision) && previews_ready {
            return;
        }
        self.key = Some(key.clone());
        self.revision = Some(revision);
        self.has_previews = build_previews;
        self.matched_ids.clear();
        self.newest_previews.clear();
        let mut matched_indices = Vec::new();
        for (idx, record) in records.iter().enumerate() {
            if key.matches_exchange(record) {
                let _ = self.matched_ids.insert(record.id());
                matched_indices.push(idx);
            }
        }
        self.matched_count = matched_indices.len();
        if build_previews {
            for idx in matched_indices.into_iter().rev().take(MAX_INLINE_REQUESTS) {
                if let Some(record) = records.get(idx) {
                    self.newest_previews
                        .push((idx, safe_display_target(record)));
                }
            }
        }
    }

    pub(crate) const fn matched_count(&self) -> usize {
        self.matched_count
    }

    pub(super) fn newest_previews(&self) -> &[(usize, TargetPreview)] {
        &self.newest_previews
    }

    pub(super) fn is_fresh_for(&self, key: &RequestScope, records: &RecordList<Exchange>) -> bool {
        self.key.as_ref() == Some(key) && self.revision == Some(records.revision())
    }

    pub(crate) fn fresh_ids(
        &self,
        key: &RequestScope,
        records: &RecordList<Exchange>,
    ) -> Option<&HashSet<RecordId>> {
        self.is_fresh_for(key, records).then_some(&self.matched_ids)
    }

    #[cfg(test)]
    pub(super) fn contains(&self, id: RecordId) -> bool {
        self.matched_ids.contains(&id)
    }
}

/// Endpoint list cache, selection, and table state for the selected node.
pub(super) struct Endpoints<'a> {
    pub(super) cache: &'a mut EndpointCache,
    pub(super) table: &'a mut EndpointTableState,
    pub(super) schemas: &'a EndpointSchemas,
    pub(super) stamp: ProjectionStamp,
    pub(super) shortcuts_allowed: bool,
}

pub(super) struct DetailSelection<'a> {
    pub(super) node: Option<&'a ViewNode>,
    pub(super) show_empty_selection: bool,
    pub(super) show_in_tree: bool,
    pub(super) show_selection: bool,
}

pub(super) fn show(
    ui: &mut egui::Ui,
    selection: &DetailSelection<'_>,
    records: &RecordList<Exchange>,
    cache: &mut RecordMatchCache,
    endpoints: &mut Endpoints<'_>,
    lang: Language,
) -> (Option<MapAction>, Option<Navigation>, Option<GraphCommand>) {
    let Some(node) = selection.node else {
        return (
            None,
            None,
            show_empty(ui, selection, records, endpoints, lang),
        );
    };

    cache.sync(&RequestScope::subtree(node.key.clone()), records, true);
    let (node_changed, mut selected_idx) =
        endpoints
            .cache
            .sync_list(node, endpoints.schemas, endpoints.stamp);
    if node_changed {
        endpoints.table.clear_focus(ui.ctx());
    }

    let (mut action, navigation, command) = super::detail_header::show(
        ui,
        node,
        selection.show_in_tree,
        selection.show_selection,
        lang,
    );
    let mut scroll = egui::ScrollArea::vertical()
        .id_salt("url-map-detail-scroll")
        .auto_shrink([false, false]);
    if node_changed {
        scroll = scroll.vertical_scroll_offset(0.0);
    }
    scroll.show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        let retained = cache.matched_count();
        let evicted = node
            .subtree
            .request_count
            .saturating_sub(u64::try_from(retained).unwrap_or(u64::MAX));
        if endpoints.cache.rows().len() > 1
            && ui.available_width() < Layout::SUMMARY_TWO_COLUMN_MIN_WIDTH
        {
            tree::group_with_default(
                ui,
                "map-node-summary",
                lang.map().node_summary,
                None,
                false,
                |ui| {
                    node_summary::show(ui, node, retained, evicted, lang);
                },
            );
        } else {
            node_summary::show(ui, node, retained, evicted, lang);
        }
        selected_idx = endpoint_table::show(
            ui,
            &TableContext {
                scope: TableScope::Node(&node.key),
                rows: endpoints.cache.rows(),
                revision: endpoints.cache.revision(),
                selected: selected_idx,
                shortcuts_allowed: endpoints.shortcuts_allowed,
                lang,
            },
            endpoints.table,
        );
        let selected_doc = endpoints
            .cache
            .sync_selected(selected_idx, endpoints.schemas);
        if let Some(endpoint_action) =
            endpoint_view::show(ui, selected_doc, endpoints.schemas, lang)
        {
            action = Some(endpoint_action);
        }
        if let Some(req_action) = recent_requests::show(ui, records, cache, evicted, lang) {
            action = Some(req_action);
        }
    });
    (action, navigation, command)
}

/// All paths in the current tree projection, including collapsed branches.
pub(super) fn overview(
    ui: &mut egui::Ui,
    selected: Option<usize>,
    endpoints: &mut Endpoints<'_>,
    lang: Language,
) -> (Option<MapAction>, Option<ViewNodeKey>) {
    let map = lang.map();
    let reveal = chrome::pane_header(ui, "map-detail-header", |ui| {
        let Some(key) = endpoints.cache.selected_key() else {
            pane_title(ui, map.all_endpoints);
            return false;
        };
        if ui.available_width() >= Layout::SUMMARY_TWO_COLUMN_MIN_WIDTH {
            pane_title(ui, map.all_endpoints);
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            controls::ghost_style(ui);
            let clicked = ui
                .add(controls::ghost(
                    map.show_in_tree,
                    Layout::PANE_BUTTON_HEIGHT,
                ))
                .on_hover_text(map.tooltips.reveal_endpoint)
                .clicked();
            let origin = key.origin.to_string();
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.add(
                    egui::Label::new(
                        RichText::new(&origin)
                            .font(fonts::data())
                            .color(Palette::of(ui).secondary),
                    )
                    .truncate(),
                )
                .on_hover_text(key.display_url());
            });
            clicked
        })
        .inner
    });
    egui::ScrollArea::vertical()
        .id_salt("map-endpoint-overview-scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let index = endpoint_table::show(
                ui,
                &TableContext {
                    scope: TableScope::Overview,
                    rows: endpoints.cache.rows(),
                    revision: endpoints.cache.revision(),
                    selected,
                    shortcuts_allowed: endpoints.shortcuts_allowed,
                    lang,
                },
                endpoints.table,
            );
            let doc = endpoints.cache.sync_selected(index, endpoints.schemas);
            let target = doc.as_ref().filter(|_| reveal).map(|row| row.key.clone());
            let action = endpoint_view::show(ui, doc, endpoints.schemas, lang);
            (action, target)
        })
        .inner
}

fn show_empty(
    ui: &mut egui::Ui,
    selection: &DetailSelection<'_>,
    records: &RecordList<Exchange>,
    endpoints: &mut Endpoints<'_>,
    lang: Language,
) -> Option<GraphCommand> {
    let map_text = lang.map();
    endpoints.table.clear_focus(ui.ctx());
    let command = chrome::pane_header(ui, "map-detail-header", |ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            controls::ghost_style(ui);
            let command = selection
                .show_selection
                .then(|| super::MapPanel::graph_selection_actions(ui, lang))
                .flatten();
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                pane_title(ui, map_text.node);
            });
            command
        })
        .inner
    });
    if selection.show_empty_selection || !records.is_empty() {
        ui.centered_and_justified(|ui| {
            ui.add(egui::Label::new(RichText::new(map_text.no_node_selected).weak()).wrap());
        });
    }
    command
}

fn pane_title(ui: &mut egui::Ui, title: &str) {
    ui.label(
        RichText::new(title)
            .font(fonts::panel_title())
            .color(Palette::of(ui).text),
    );
}

#[cfg(test)]
mod tests;
