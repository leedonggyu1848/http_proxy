//! Request filtering controls above the list, backed by
//! [`http_inspector_app::analysis::filter`].

use eframe::egui;
use http_inspector_app::analysis::filter::{
    self as analysis_filter, RecordFilter, RecordList, ScopeFilter,
};
use http_inspector_app::analysis::pipeline::AnalysisPipeline;
use http_inspector_app::analysis::url_map::RequestScope;
use http_inspector_app::exchange::Exchange;
use std::net::SocketAddr;

use super::request_table::{RequestTable, TableKeys, TableMenus, TableResult};
use super::toolbar::CopyTarget;
use crate::AppAction;
use crate::app::state::RequestsState;
use crate::detail::search::{DeepSearchControl, RequestSearch, SearchCoverage};
use crate::i18n::{self, Language, domain, requests};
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
    pub(crate) body_storage_available: bool,
    pub(crate) save_directory: &'a str,
    pub(crate) lang: Language,
}

impl ListView<'_> {
    /// The request pane header: outcome tabs on the left and the list's own
    /// actions on the right, then the Map filter row while one is applied.
    pub(crate) fn header(
        &self,
        ui: &mut egui::Ui,
        table: &mut RequestTable,
        has_rows: bool,
        actions: &mut Vec<AppAction>,
    ) {
        let lang = self.lang;
        let deep = has_rows.then(|| self.deep_control()).flatten();
        let fits = chrome::pane_header(ui, "requests-header", |ui| {
            actions.extend(self.outcome_tabs(ui).map(AppAction::Filter));
            let fits =
                ui.available_width() >= list_actions_width(ui, table, lang, deep) + Space::LG;
            if fits {
                list_actions(ui, table, lang, deep, actions);
            }
            fits
        });
        if !fits {
            // Too narrow for both: the actions take a second header row.
            chrome::pane_header(ui, "requests-actions", |ui| {
                list_actions(ui, table, lang, deep, actions);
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
        keys: TableKeys,
        actions: &mut Vec<AppAction>,
    ) -> TableResult {
        let requests = self.requests;
        if rows.is_empty() {
            self.empty_list(ui, actions);
            return TableResult::default();
        }
        let mut result = table.show(
            ui,
            rows,
            requests.selected,
            keys,
            TableMenus {
                saving_body: self.saving_body,
                filter_enabled: self.requests.search.field_menu_enabled(),
                save_directory: self.save_directory,
                lang: self.lang,
            },
        );
        actions.extend(result.selected.map(AppAction::SelectRecord));
        actions.extend(result.action.take());
        result
    }

    fn deep_control(&self) -> Option<DeepControl> {
        self.requests
            .search
            .deep_search_control(self.records)
            .map(|control| DeepControl {
                control,
                storage_available: self.body_storage_available,
            })
    }

    fn empty_list(&self, ui: &mut egui::Ui, actions: &mut Vec<AppAction>) {
        let captured = self.records.len();
        let message = weak_wrapped_galley(ui, empty_list_text(captured, self.proxy, self.lang));
        let copy_address = empty_list_copy_address(captured, self.proxy);
        let notice =
            empty_list_coverage_notice(captured, self.requests.search.search_coverage(), self.lang)
                .map(|text| weak_wrapped_galley(ui, text));
        let deep = self.deep_control();
        let button_count = if copy_address.is_some() {
            2
        } else {
            usize::from(deep.is_some())
        };
        let height = empty_list_content_height(
            message.size().y,
            notice.as_ref().map(|galley| galley.size().y),
            button_count,
            ui.spacing().item_spacing.y,
        );
        ui.vertical_centered(|ui| {
            ui.add_space(((ui.available_height() - height) / 2.0).max(0.0));
            ui.add(egui::Label::new(message));
            if let Some(notice) = notice {
                ui.add_space(Space::XS);
                ui.add(egui::Label::new(notice));
            }
            if let Some(control) = deep {
                deep_search_button(ui, control, self.lang, actions);
            }
            if let Some(address) = copy_address {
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
            }
        });
    }
}

/// Follow newest, Arrival order, and Clear, right-aligned in the header.
fn list_actions(
    ui: &mut egui::Ui,
    table: &mut RequestTable,
    lang: Language,
    deep: Option<DeepControl>,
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
        if let Some(control) = deep {
            deep_search_button(ui, control, lang, actions);
        }
    });
}

/// Width [`list_actions`] takes.
fn list_actions_width(
    ui: &egui::Ui,
    table: &RequestTable,
    lang: Language,
    deep: Option<DeepControl>,
) -> f32 {
    let spacing = ui.spacing().item_spacing.x;
    let mut width = controls::button_width(ui, lang.shared().clear)
        + controls::checkbox_width(ui, super::request_table::follow_newest_label(lang))
        + spacing;
    if let Some(control) = deep {
        width += controls::button_width(ui, control.label(lang)) + spacing;
    }
    if table.is_sorted() {
        width +=
            controls::button_width(ui, super::request_table::arrival_order_label(lang)) + spacing;
    }
    width
}

#[derive(Clone, Copy)]
struct DeepControl {
    control: DeepSearchControl,
    storage_available: bool,
}

impl DeepControl {
    fn label(self, lang: Language) -> &'static str {
        if self.control == DeepSearchControl::Cancel {
            lang.shared().cancel
        } else {
            lang.requests().search_full_bodies
        }
    }
}

fn deep_search_button(
    ui: &mut egui::Ui,
    control: DeepControl,
    lang: Language,
    actions: &mut Vec<AppAction>,
) {
    let cancelling = control.control == DeepSearchControl::Cancel;
    let enabled =
        cancelling || (control.storage_available && control.control == DeepSearchControl::Start);
    let hints = &lang.requests().tooltips;
    controls::ghost_style(ui);
    let response = ui.add_enabled(
        enabled,
        controls::ghost(control.label(lang), Layout::PANE_BUTTON_HEIGHT),
    );
    if cancelling {
        if response.clicked() {
            actions.push(AppAction::CancelDeepSearch);
        }
    } else {
        let hint = if !control.storage_available {
            hints.search_full_bodies_storage_unavailable
        } else if control.control == DeepSearchControl::Unavailable {
            hints.search_full_bodies_worker_unavailable
        } else {
            hints.search_full_bodies
        };
        if response
            .on_hover_text(hint)
            .on_disabled_hover_text(hint)
            .clicked()
        {
            actions.push(AppAction::StartDeepSearch);
        }
    }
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

fn weak_wrapped_galley(ui: &egui::Ui, text: String) -> std::sync::Arc<egui::Galley> {
    egui::WidgetText::from(egui::RichText::new(text).weak()).into_galley(
        ui,
        Some(egui::TextWrapMode::Wrap),
        ui.available_width(),
        egui::TextStyle::Body,
    )
}

fn empty_list_content_height(
    message_height: f32,
    notice_height: Option<f32>,
    button_count: usize,
    item_spacing: f32,
) -> f32 {
    let mut height = message_height;
    if let Some(notice_height) = notice_height {
        height += item_spacing + Space::XS + notice_height;
    }
    if button_count > 0 {
        let buttons = f32::from(u16::try_from(button_count).unwrap_or(u16::MAX));
        height = buttons.mul_add(Layout::PANE_BUTTON_HEIGHT + item_spacing, height);
    }
    height
}

fn empty_list_coverage_notice(
    captured: usize,
    coverage: Option<SearchCoverage>,
    lang: Language,
) -> Option<String> {
    if captured == 0 {
        return None;
    }
    let coverage = coverage?;
    let preview_kib = http_inspector_app::exchange::capture::BODY_PREVIEW_BYTES / 1024;
    i18n::detail::search_coverage_notice(
        lang,
        coverage.partial,
        coverage.binary,
        coverage.undecodable,
        preview_kib,
    )
}

fn empty_list_copy_address(captured: usize, proxy: Option<SocketAddr>) -> Option<SocketAddr> {
    proxy.filter(|_| captured == 0)
}

/// One line for a list without rows: why it is empty and, while capturing,
/// the proxy address to point a client at.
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
