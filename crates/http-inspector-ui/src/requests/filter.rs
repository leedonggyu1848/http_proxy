//! Request filtering controls above the list, backed by
//! [`http_inspector_app::analysis::filter`].

use eframe::egui;
use http_inspector_app::analysis::filter::{
    self as analysis_filter, RecordFilter, RecordList, ScopeFilter,
};
use http_inspector_app::analysis::pipeline::AnalysisPipeline;
use http_inspector_app::analysis::url_map::RequestScope;
use http_inspector_app::exchange::{Exchange, RecordId};
use std::net::SocketAddr;

use super::request_table::{RequestTable, TableMenus};
use super::toolbar::CopyTarget;
use crate::AppAction;
use crate::app::state::RequestsState;
use crate::detail::search::RequestSearch;
use crate::i18n::{Language, domain, requests};
use crate::map::RecordMatchCache;
use crate::style::indicator;
use crate::style::theme::Palette;
use crate::style::tokens::{Layout, Space, StrokeWidth, Tone};
use crate::workbench::{chrome, controls};

pub(crate) struct ListView<'a> {
    pub(crate) requests: &'a RequestsState,
    pub(crate) records: &'a RecordList<Exchange>,
    pub(crate) analysis: &'a AnalysisPipeline,
    pub(crate) proxy: Option<SocketAddr>,
    pub(crate) saving_body: bool,
    pub(crate) lang: Language,
}

impl ListView<'_> {
    /// The request pane header: outcome tabs on the left and the list's own
    /// actions on the right, then the Map filter row while one is applied.
    pub(crate) fn header(
        &self,
        ui: &mut egui::Ui,
        table: &mut RequestTable,
        actions: &mut Vec<AppAction>,
    ) {
        let lang = self.lang;
        let fits = chrome::pane_header(ui, "requests-header", |ui| {
            actions.extend(self.outcome_tabs(ui).map(AppAction::Filter));
            let fits = ui.available_width() >= list_actions_width(ui, table, lang) + Space::LG;
            if fits {
                list_actions(ui, table, lang, actions);
            }
            fits
        });
        if !fits {
            // Too narrow for both: the actions take a second header row.
            chrome::pane_header(ui, "requests-actions", |ui| {
                list_actions(ui, table, lang, actions);
            });
        }
        self.map_filter_banner(ui, actions);
        if self.requests.process_filter.is_some() {
            chrome::pane_header(ui, "process-filter", |ui| {
                controls::ghost_style(ui);
                if ui
                    .add(controls::ghost(
                        lang.process().clear_filter,
                        Layout::PANE_BUTTON_HEIGHT,
                    ))
                    .clicked()
                {
                    actions.push(AppAction::ProcessFilter(None));
                }
            });
        }
    }

    /// All, Responses, Failures, and Tunnels as text tabs, without counts:
    /// the status bar has them (S16).
    fn outcome_tabs(&self, ui: &mut egui::Ui) -> Option<RecordFilter> {
        let lang = self.lang;
        controls::tab_list(ui, lang.requests().request_outcome, |ui| {
            let mut chosen = None;
            for filter in RecordFilter::ALL {
                let selected = filter == self.requests.record_filter;
                if controls::text_tab(ui, selected, domain::record_filter(lang, filter)).clicked()
                    && !selected
                {
                    chosen = Some(filter);
                }
            }
            chosen
        })
    }

    fn map_filter_banner(&self, ui: &mut egui::Ui, actions: &mut Vec<AppAction>) {
        let Some(key) = self.requests.map_path_filter.as_ref() else {
            return;
        };
        let lang = self.lang;
        let text = lang.requests();
        let retained = self.requests.map_filter_cache.matched_count();
        let counted = self.map_scope_total(key);
        let evicted = counted.saturating_sub(u64::try_from(retained).unwrap_or(u64::MAX));
        let approximate = key.method.is_some() && self.records.evicted() > 0;
        let frame = egui::Frame::new().inner_margin(Layout::PANE_ROW_MARGIN);
        let row = frame.show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                let scope = format!("{}: {}", text.map_filter, key.display());
                ui.add(egui::Label::new(egui::RichText::new(&scope).monospace()).truncate())
                    .on_hover_text(scope);
                let retention = map_retention_label(retained, evicted, approximate, lang);
                // The filter row is chrome, where warning text is not readable,
                // so a dot marks counts that are partial.
                let count = if evicted > 0 || approximate {
                    indicator::dot_label(ui, Tone::Warning, retention)
                } else {
                    ui.label(egui::RichText::new(retention).weak())
                };
                if approximate {
                    count.on_hover_text(text.tooltips.estimate_hint);
                }
                if ui.small_button(text.clear_map_filter).clicked() {
                    actions.push(AppAction::ClearMapFilter);
                }
            })
        });
        ui.painter().hline(
            ui.max_rect().x_range(),
            row.response.rect.bottom(),
            egui::Stroke::new(StrokeWidth::STRUCTURAL, Palette::of(ui).borders.subtle),
        );
    }

    /// Requests the Map counted for `scope` since the last `Clear`.
    fn map_scope_total(&self, scope: &RequestScope) -> u64 {
        scope.method.as_ref().map_or_else(
            || self.analysis.url_map().matching_request_count(&scope.key),
            |method| {
                self.analysis.endpoint_schemas().request_count(
                    &self.analysis.url_map().matching_node_ids(&scope.key),
                    method,
                )
            },
        )
    }

    pub(crate) fn table(
        &self,
        ui: &mut egui::Ui,
        table: &mut RequestTable,
        rows: Vec<&Exchange>,
        shortcuts_allowed: bool,
        actions: &mut Vec<AppAction>,
    ) -> Option<RecordId> {
        let requests = self.requests;
        if rows.is_empty() {
            let message = empty_list_text(self.records.len(), self.proxy, self.lang);
            if let Some(address) = empty_list_copy_address(self.records.len(), self.proxy) {
                let message = egui::WidgetText::from(egui::RichText::new(message).weak())
                    .into_galley(
                        ui,
                        Some(egui::TextWrapMode::Wrap),
                        ui.available_width(),
                        egui::TextStyle::Body,
                    );
                let height = 2.0_f32.mul_add(
                    Layout::PANE_BUTTON_HEIGHT + ui.spacing().item_spacing.y,
                    message.size().y,
                );
                ui.vertical_centered(|ui| {
                    ui.add_space(((ui.available_height() - height) / 2.0).max(0.0));
                    ui.add(egui::Label::new(message));
                    controls::ghost_style(ui);
                    for (target, label) in [
                        (
                            CopyTarget::Address,
                            self.lang.requests().copy_proxy_url_action,
                        ),
                        (
                            CopyTarget::Environment,
                            self.lang.requests().copy_http_proxy_env_action,
                        ),
                    ] {
                        if ui
                            .add(controls::ghost(label, Layout::PANE_BUTTON_HEIGHT))
                            .clicked()
                        {
                            actions.push(AppAction::CopyText(target.text(address)));
                        }
                    }
                });
            } else {
                ui.centered_and_justified(|ui| {
                    ui.add(egui::Label::new(egui::RichText::new(message).weak()).wrap());
                });
            }
            return None;
        }
        let result = table.show(
            ui,
            rows,
            requests.selected,
            shortcuts_allowed,
            TableMenus {
                saving_body: self.saving_body,
                filter_enabled: self.requests.search.field_menu_enabled(),
                lang: self.lang,
            },
        );
        actions.extend(result.selected.map(AppAction::SelectRecord));
        actions.extend(result.action);
        result.selected
    }
}

/// Follow newest, Arrival order, and Clear, right-aligned in the header.
fn list_actions(
    ui: &mut egui::Ui,
    table: &mut RequestTable,
    lang: Language,
    actions: &mut Vec<AppAction>,
) {
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        controls::ghost_style(ui);
        if ui
            .add(controls::ghost(
                lang.shared().clear,
                Layout::PANE_BUTTON_HEIGHT,
            ))
            .on_hover_text(lang.requests().tooltips.clear_list)
            .clicked()
        {
            actions.push(AppAction::ClearSession);
        }
        table.controls(ui, lang);
    });
}

/// Width [`list_actions`] takes.
fn list_actions_width(ui: &egui::Ui, table: &RequestTable, lang: Language) -> f32 {
    let spacing = ui.spacing().item_spacing.x;
    let mut width = controls::button_width(ui, lang.shared().clear)
        + controls::checkbox_width(ui, super::request_table::follow_newest_label(lang))
        + spacing;
    if table.is_sorted() {
        width +=
            controls::button_width(ui, super::request_table::arrival_order_label(lang)) + spacing;
    }
    width
}

fn map_retention_label(retained: usize, evicted: u64, approximate: bool, lang: Language) -> String {
    requests::map_retention_label(lang, retained, evicted, approximate)
}

/// Records that match the outcome filter, optional Map node prefix, and search, in arrival order.
pub(crate) fn visible_records<'a>(
    records: &'a RecordList<Exchange>,
    filter: RecordFilter,
    search: &RequestSearch,
    map_filter: Option<&RequestScope>,
    map_cache: Option<&RecordMatchCache>,
) -> Vec<&'a Exchange> {
    let scope = map_filter.map(|key| {
        map_cache
            .and_then(|cache| cache.fresh_ids(key, records))
            .map_or(ScopeFilter::Live(key), ScopeFilter::Cached)
    });
    analysis_filter::visible_records(records, filter, scope, |record| search.matches(record))
}

/// One line for a list without rows: why it is empty and, while capturing,
/// the proxy address to point a client at.
fn empty_list_copy_address(captured: usize, proxy: Option<SocketAddr>) -> Option<SocketAddr> {
    proxy.filter(|_| captured == 0)
}

fn empty_list_text(captured: usize, proxy: Option<std::net::SocketAddr>, lang: Language) -> String {
    let text = lang.requests();
    match proxy {
        _ if captured > 0 => text.no_requests_match.to_owned(),
        Some(address) => requests::empty_list_running(lang, address),
        None => text.no_requests_stopped.to_owned(),
    }
}

#[cfg(test)]
mod tests;
