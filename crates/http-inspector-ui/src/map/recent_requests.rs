//! Collapsible recent-requests section at the bottom of the Map detail pane.
//!
//! Starts collapsed so the node summary and endpoint view remain in focus.
//! When expanded, rows follow the request list column colors (categorical
//! method text and left-tick status exceptions) and display path-only targets
//! with query parameter names only.

use eframe::egui::{self, RichText};
use http_inspector_app::analysis::filter::RecordList;
use http_inspector_app::analysis::url::{parse_exchange_target, percent_decode_display};
use http_inspector_app::exchange::{Exchange, Outcome};

use super::MapAction;
use super::detail_pane::RecordMatchCache;
use super::node_summary::format_wall_time;
use crate::i18n::{self, Language};
use crate::requests::outcome_view::outcome_text;
use crate::requests::request_table::MethodTone;
use crate::style::fonts;
use crate::style::indicator;
use crate::style::theme::Palette;
use crate::style::tokens::{Layout, Space, StrokeWidth, Tone};
use crate::workbench::tree;

/// Maximum matching retained requests listed directly inside the node detail pane.
pub(super) const MAX_INLINE_REQUESTS: usize = 100;

/// Cached target string for a retained request, guaranteed free of query values.
pub(super) enum TargetPreview {
    Invalid,
    Tunnel(String),
    Path(String),
}

impl TargetPreview {
    pub(super) fn display(&self, lang: Language) -> String {
        match self {
            Self::Invalid => lang.map().invalid_target.to_owned(),
            Self::Tunnel(origin) => i18n::map::tunnel_target(lang, origin),
            Self::Path(path) => path.clone(),
        }
    }

    #[cfg(test)]
    pub(super) fn as_english(&self) -> String {
        self.display(Language::English)
    }
}

/// Renders the collapsed-by-default recent requests group and returns a
/// `SelectRequest` action when the user clicks a row.
pub(super) fn show(
    ui: &mut egui::Ui,
    records: &RecordList<Exchange>,
    cache: &RecordMatchCache,
    evicted: u64,
    lang: Language,
) -> Option<MapAction> {
    let map_text = lang.map();
    let total_retained = cache.matched_count();
    let mut action = None;

    paint_top_divider(ui);
    tree::group_with_default(
        ui,
        "map-recent-requests",
        map_text.recent_requests,
        Some(total_retained),
        false,
        |ui| {
            render_notices(ui, evicted, total_retained, lang);
            for (idx, preview) in cache.newest_previews() {
                let Some(record) = records.get(*idx) else {
                    continue;
                };
                if let Some(selected) = render_request_row(ui, record, preview, lang) {
                    action = Some(selected);
                }
            }
        },
    );
    action
}

fn paint_top_divider(ui: &mut egui::Ui) {
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), StrokeWidth::STRUCTURAL),
        egui::Sense::hover(),
    );
    if ui.is_rect_visible(rect) {
        let stroke = egui::Stroke::new(StrokeWidth::STRUCTURAL, Palette::of(ui).borders.structural);
        ui.painter().hline(rect.x_range(), rect.center().y, stroke);
    }
}

fn render_notices(ui: &mut egui::Ui, evicted: u64, total_retained: usize, lang: Language) {
    let palette = Palette::of(ui);
    if evicted > 0 {
        tree::row(ui, tree::TreeRow::new(1, ""), |ui| {
            ui.label(
                RichText::new(i18n::toolbar::older_removed(lang, evicted))
                    .font(fonts::status())
                    .color(palette.warning),
            );
        });
    }
    if total_retained > MAX_INLINE_REQUESTS {
        tree::row(ui, tree::TreeRow::new(1, ""), |ui| {
            ui.label(
                RichText::new(i18n::map::newest_of(
                    lang,
                    MAX_INLINE_REQUESTS,
                    total_retained,
                ))
                .font(fonts::status())
                .color(palette.secondary),
            );
        });
    }
}

fn render_request_row(
    ui: &mut egui::Ui,
    record: &Exchange,
    preview: &TargetPreview,
    lang: Language,
) -> Option<MapAction> {
    let map_text = lang.map();
    let safe_path = preview.display(lang);
    let shown = tree::row(
        ui,
        tree::TreeRow::new(1, safe_path.as_str()).clickable(),
        |ui| render_request_cells(ui, record, safe_path.as_str(), lang),
    );
    shown
        .response
        .on_hover_text(map_text.tooltips.open_in_requests)
        .clicked()
        .then(|| MapAction::SelectRequest(record.id()))
}

fn render_request_cells(ui: &mut egui::Ui, record: &Exchange, safe_path: &str, lang: Language) {
    let palette = Palette::of(ui);
    let method = record.request().method();
    let method_color = MethodTone::of(method).color(ui.ctx().theme());
    let (status_label, status_tone) = recent_status_text(record.outcome(), lang);
    let started_text = format_wall_time(Some(record.started_at()));
    let cols = Layout::RECENT_REQUEST_COLUMNS;

    ui.spacing_mut().item_spacing.x = Space::S;
    ui.allocate_ui_with_layout(
        egui::vec2(cols.method, Layout::TREE_ROW_HEIGHT),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.add(
                egui::Label::new(
                    RichText::new(method.as_str())
                        .font(fonts::data())
                        .color(method_color),
                )
                .truncate()
                .selectable(false),
            );
        },
    );
    ui.allocate_ui_with_layout(
        egui::vec2(cols.status, Layout::TREE_ROW_HEIGHT),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.spacing_mut().item_spacing.x = Space::S;
            indicator::tick(ui, status_tone);
            ui.add(
                egui::Label::new(
                    RichText::new(&status_label)
                        .font(fonts::data())
                        .color(palette.text),
                )
                .truncate()
                .selectable(false),
            );
        },
    );
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        ui.add_space(Space::MD);
        if ui.available_width() >= cols.path_min + cols.time + Space::S {
            ui.allocate_ui_with_layout(
                egui::vec2(cols.time, Layout::TREE_ROW_HEIGHT),
                egui::Layout::right_to_left(egui::Align::Center),
                |ui| {
                    ui.add(
                        egui::Label::new(
                            RichText::new(&started_text)
                                .font(fonts::status())
                                .color(palette.secondary),
                        )
                        .selectable(false),
                    );
                },
            );
        }
        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.add(
                egui::Label::new(
                    RichText::new(safe_path)
                        .font(fonts::data())
                        .color(palette.text),
                )
                .truncate()
                .selectable(false),
            );
        });
    });
}

fn recent_status_text(outcome: &Outcome, lang: Language) -> (String, Option<Tone>) {
    let (label, tone) = outcome_text(outcome, lang);
    match outcome {
        Outcome::Response(response) => (response.status().as_str().to_owned(), tone),
        _ => (label, tone),
    }
}

/// Formats an exchange target for the Map screen WITHOUT query values.
///
/// Preserves the normalized path and appends only query parameter names
/// (e.g. `/users?page,sort`), ensuring tokens in query values never appear in
/// the Map UI.
pub(super) fn safe_display_target(record: &Exchange) -> TargetPreview {
    let Some(url) = parse_exchange_target(record.request().target(), record.source()) else {
        return TargetPreview::Invalid;
    };
    if url.is_tunnel() {
        return TargetPreview::Tunnel(url.origin().to_string());
    }
    let path = if url.segments().is_empty() {
        "/".to_owned()
    } else {
        let mut out = String::new();
        for seg in url.segments() {
            out.push('/');
            out.push_str(&percent_decode_display(seg));
        }
        out
    };
    if url.query_param_names().is_empty() {
        TargetPreview::Path(path)
    } else {
        let names: Vec<String> = url
            .query_param_names()
            .iter()
            .map(|name| percent_decode_display(name))
            .collect();
        TargetPreview::Path(format!("{path}?{}", names.join(",")))
    }
}
