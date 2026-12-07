//! Node summary table at the top of the Map detail pane.
//!
//! Renders node-level metrics and flags as a colon-free key-value table in two
//! columns when the pane is wide enough and one column when narrow. Status
//! exceptions use a left tick beside primary text (D1, D2, D4).
//!
//! Privacy invariant: only aggregated counts, method names, content types,
//! sizes, timings, and timestamps are rendered; query or body values never
//! appear here.

use std::time::SystemTime;

use eframe::egui::{self, RichText};
use http_inspector_app::analysis::url_map::{NodeStats, StatusBucket, ViewNode};
use http_inspector_app::exchange::ByteSize;

use crate::i18n::{self, Language, domain};
use crate::style::fonts;
use crate::style::theme::Palette;
use crate::style::tokens::{Layout, Radius, Space, StrokeWidth, Tone, tone_color};
use crate::workbench::{text, tree};

/// A single key-value entry in the node summary table.
struct SummaryEntry<'a> {
    key: &'a str,
    value: SummaryValue<'a>,
}

enum SummaryValue<'a> {
    Text(RichText),
    ErrorTotal(u64, Option<Tone>),
    Status(&'a NodeStats, Option<StatusBucket>),
}

/// Renders the node summary table directly under the detail pane header.
pub(super) fn show(
    ui: &mut egui::Ui,
    node: &ViewNode,
    retained: usize,
    evicted: u64,
    lang: Language,
) {
    let entries = collect_entries(ui, node, retained, evicted, lang);
    paint_entries(ui, entries, lang);
}

#[derive(Default, Debug, Eq, PartialEq)]
pub(super) struct MultiMetrics {
    pub(super) requests: u64,
    pub(super) errors: u64,
    pub(super) bytes: u64,
    pub(super) first_party: u64,
    pub(super) third_party: u64,
}

pub(super) fn show_multi(
    ui: &mut egui::Ui,
    metrics: &MultiMetrics,
    status: Option<&NodeStats>,
    lang: Language,
) {
    let palette = Palette::of(ui);
    let redundant_error = status.and_then(|stats| redundant_error_bucket(stats, metrics.errors));
    let data = |value: String| {
        SummaryValue::Text(RichText::new(value).font(fonts::data()).color(palette.text))
    };
    let mut entries = vec![
        SummaryEntry {
            key: lang.shared().requests,
            value: data(metrics.requests.to_string()),
        },
        SummaryEntry {
            key: lang.map().endpoint_col_errors,
            value: SummaryValue::ErrorTotal(
                metrics.errors,
                redundant_error.map(|bucket| match bucket {
                    StatusBucket::S4xx => Tone::Warning,
                    _ => Tone::Danger,
                }),
            ),
        },
        SummaryEntry {
            key: lang.map().transferred,
            value: data(ByteSize::new(metrics.bytes).to_string()),
        },
        SummaryEntry {
            key: lang.shared().first_party,
            value: data(metrics.first_party.to_string()),
        },
        SummaryEntry {
            key: lang.shared().third_party,
            value: data(metrics.third_party.to_string()),
        },
    ];
    if let Some(stats) = status.filter(|stats| has_status_after(stats, redundant_error)) {
        entries.push(SummaryEntry {
            key: lang.shared().status,
            value: SummaryValue::Status(stats, redundant_error),
        });
    }
    paint_entries(ui, entries, lang);
}

fn redundant_error_bucket(stats: &NodeStats, errors: u64) -> Option<StatusBucket> {
    if errors == 0 {
        return None;
    }
    let buckets = [
        (StatusBucket::S4xx, stats.status.s4xx),
        (StatusBucket::S5xx, stats.status.s5xx),
        (StatusBucket::Failed, stats.status.failed),
    ];
    let mut nonzero = buckets.into_iter().filter(|(_, count)| *count > 0);
    let (kind, count) = nonzero.next()?;
    (count == errors && nonzero.next().is_none()).then_some(kind)
}

fn has_status_after(stats: &NodeStats, excluded: Option<StatusBucket>) -> bool {
    status_buckets(stats, Language::English)
        .into_iter()
        .any(|(_, count, _, kind)| count > 0 && Some(kind) != excluded)
}

fn paint_entries(ui: &mut egui::Ui, entries: Vec<SummaryEntry<'_>>, lang: Language) {
    let row_width = ui.available_width();
    let two_columns = row_width >= Layout::SUMMARY_TWO_COLUMN_MIN_WIDTH;
    let total_rows = if two_columns {
        entries.len().div_ceil(2)
    } else {
        entries.len()
    };

    let mut iter = entries.into_iter();
    let mut row_index = 0usize;
    while let Some(left) = iter.next() {
        let right = if two_columns { iter.next() } else { None };
        row_index += 1;
        let is_last = row_index == total_rows;
        paint_summary_row(
            ui,
            SummaryRowLayout {
                row_width,
                two_columns,
                is_last,
                lang,
            },
            left,
            right,
        );
    }
}

fn collect_entries<'a>(
    ui: &egui::Ui,
    node: &'a ViewNode,
    retained: usize,
    evicted: u64,
    lang: Language,
) -> Vec<SummaryEntry<'a>> {
    let shared = lang.shared();
    let map_text = lang.map();
    let palette = Palette::of(ui);
    let stats = &node.subtree;
    let data = |value: String| {
        SummaryValue::Text(RichText::new(value).font(fonts::data()).color(palette.text))
    };

    let methods = stats.methods.names().join(" · ");
    let methods_text = if methods.is_empty() {
        shared.not_observed.to_owned()
    } else {
        methods
    };
    let timing_text = match (stats.avg_duration_ms(), stats.max_duration_ms()) {
        (Some(avg), Some(max)) => i18n::map::avg_max(lang, avg, max),
        _ => shared.not_observed.to_owned(),
    };
    let observed_text = format!(
        "{} – {}",
        format_wall_time(stats.first_seen),
        format_wall_time(stats.last_seen),
    );

    let mut entries = vec![
        SummaryEntry {
            key: shared.requests,
            value: data(i18n::map::node_requests(
                lang,
                stats.request_count,
                node.direct.request_count,
                retained,
                evicted,
            )),
        },
        SummaryEntry {
            key: map_text.methods,
            value: data(methods_text),
        },
        SummaryEntry {
            key: shared.status,
            value: SummaryValue::Status(stats, None),
        },
        SummaryEntry {
            key: map_text.content_type,
            value: data(format_content_types(stats)),
        },
        SummaryEntry {
            key: map_text.transferred,
            value: data(ByteSize::new(stats.total_bytes).to_string()),
        },
        SummaryEntry {
            key: map_text.response_time,
            value: data(timing_text),
        },
        SummaryEntry {
            key: map_text.observed,
            value: data(observed_text),
        },
    ];
    push_node_flags(ui, node, lang, &mut entries);
    entries
}

/// Appends rows that only some nodes have: party, folded IDs, tunnel, and
/// overflow-merged requests.
fn push_node_flags(
    ui: &egui::Ui,
    node: &ViewNode,
    lang: Language,
    entries: &mut Vec<SummaryEntry<'_>>,
) {
    let shared = lang.shared();
    let map_text = lang.map();
    let palette = Palette::of(ui);
    let stats = &node.subtree;
    let data = |value: String| {
        SummaryValue::Text(RichText::new(value).font(fonts::data()).color(palette.text))
    };

    if stats.is_third_party() {
        entries.push(SummaryEntry {
            key: map_text.party,
            value: data(i18n::map::third_party_hits(lang, stats.third_party_hits)),
        });
    }
    if node.is_folded_id {
        let kinds: Vec<&str> = stats
            .observed_id_kinds
            .iter()
            .map(|kind| domain::id_kind(lang, *kind))
            .collect();
        entries.push(SummaryEntry {
            key: map_text.folded_ids,
            value: data(text::folded_kinds(node.folded_count, &kinds)),
        });
    }
    if stats.is_tunnel_only() {
        entries.push(SummaryEntry {
            key: shared.tunnel,
            value: SummaryValue::Text(
                RichText::new(map_text.no_path_info)
                    .font(fonts::data())
                    .color(palette.secondary),
            ),
        });
    }
    if stats.overflow_merged > 0 {
        entries.push(SummaryEntry {
            key: map_text.merged,
            value: SummaryValue::Text(
                RichText::new(i18n::map::merged_at_cap(lang, stats.overflow_merged))
                    .font(fonts::data())
                    .color(palette.warning),
            ),
        });
    }
}

#[derive(Clone, Copy)]
struct SummaryRowLayout {
    row_width: f32,
    two_columns: bool,
    is_last: bool,
    lang: Language,
}

fn paint_summary_row(
    ui: &mut egui::Ui,
    layout: SummaryRowLayout,
    left: SummaryEntry<'_>,
    right: Option<SummaryEntry<'_>>,
) {
    let top_left = ui.cursor().min;
    let inner_left = top_left.x + Space::MD;
    let inner_width = Space::MD
        .mul_add(-2.0, layout.row_width)
        .max(Layout::DETAIL_VALUE_MIN_WIDTH);
    let col_width = if layout.two_columns {
        ((inner_width - Space::MD) / 2.0).max(Layout::DETAIL_VALUE_MIN_WIDTH)
    } else {
        inner_width
    };
    let key_width = Layout::SUMMARY_KEY_WIDTH.fit(col_width * 0.42);
    let top_pad = Space::XS;

    let left_height = render_cell(
        ui,
        egui::pos2(inner_left, top_left.y + top_pad),
        col_width,
        key_width,
        left,
        layout.lang,
    );
    let right_height = if layout.two_columns {
        right.map_or(0.0, |entry| {
            render_cell(
                ui,
                egui::pos2(inner_left + col_width + Space::MD, top_left.y + top_pad),
                col_width,
                key_width,
                entry,
                layout.lang,
            )
        })
    } else {
        0.0
    };

    let height = top_pad
        .mul_add(2.0, left_height.max(right_height))
        .max(Layout::TREE_ROW_HEIGHT);
    let rect = egui::Rect::from_min_size(top_left, egui::vec2(layout.row_width, height));
    let _ = ui.allocate_rect(rect, egui::Sense::hover());
    if ui.is_rect_visible(rect) {
        let palette = Palette::of(ui);
        let color = if layout.is_last {
            palette.borders.structural
        } else {
            palette.borders.subtle
        };
        let stroke = egui::Stroke::new(StrokeWidth::STRUCTURAL, color);
        ui.painter()
            .hline(rect.x_range(), rect.bottom() - 0.5, stroke);
    }
}

fn render_cell(
    ui: &mut egui::Ui,
    origin: egui::Pos2,
    col_width: f32,
    key_width: f32,
    entry: SummaryEntry<'_>,
    lang: Language,
) -> f32 {
    let key_rect =
        egui::Rect::from_min_size(origin, egui::vec2(key_width, Layout::TREE_ROW_HEIGHT));
    let mut key_ui = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(key_rect)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    key_ui.set_width(key_width);
    key_ui.set_max_width(key_width);
    key_ui.add(egui::Label::new(tree::key_text(&key_ui, entry.key)).wrap());

    let value_x = origin.x + key_width + Space::SM;
    let value_width = (col_width - key_width - Space::SM).max(Layout::DETAIL_VALUE_MIN_WIDTH);
    let value_rect = egui::Rect::from_min_size(
        egui::pos2(value_x, origin.y),
        egui::vec2(value_width, Layout::TREE_ROW_HEIGHT),
    );
    let mut value_ui = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(value_rect)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    value_ui.set_width(value_width);
    value_ui.set_max_width(value_width);
    match entry.value {
        SummaryValue::Text(rich) => {
            value_ui.add(egui::Label::new(rich).wrap());
        }
        SummaryValue::ErrorTotal(count, tone) => {
            paint_status_bucket(&mut value_ui, &count.to_string(), tone);
        }
        SummaryValue::Status(stats, excluded) => {
            render_status_buckets(&mut value_ui, stats, excluded, lang);
        }
    }

    key_ui.min_rect().height().max(value_ui.min_rect().height())
}

/// Renders non-zero status buckets. Normal buckets keep default text color;
/// 4xx, 5xx, and failures show a left tick beside default text (D1, D2, D4).
fn render_status_buckets(
    ui: &mut egui::Ui,
    stats: &NodeStats,
    excluded: Option<StatusBucket>,
    lang: Language,
) {
    let shared = lang.shared();
    let palette = Palette::of(ui);
    let non_zero: Vec<(&str, u64, Option<Tone>)> = status_buckets(stats, lang)
        .into_iter()
        .filter(|(_, count, _, kind)| *count > 0 && Some(*kind) != excluded)
        .map(|(label, count, tone, _)| (label, count, tone))
        .collect();
    if non_zero.is_empty() {
        ui.add(
            egui::Label::new(
                RichText::new(shared.not_observed)
                    .font(fonts::data())
                    .color(palette.secondary),
            )
            .wrap(),
        );
        return;
    }
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(Space::SM, Space::XXS);
        for (label, count, tone) in non_zero {
            paint_status_bucket(ui, &format!("{label} {count}"), tone);
        }
    });
}

const fn status_buckets(
    stats: &NodeStats,
    lang: Language,
) -> [(&str, u64, Option<Tone>, StatusBucket); 7] {
    let shared = lang.shared();
    [
        ("2xx", stats.status.s2xx, None, StatusBucket::S2xx),
        ("3xx", stats.status.s3xx, None, StatusBucket::S3xx),
        (
            "4xx",
            stats.status.s4xx,
            Some(Tone::Warning),
            StatusBucket::S4xx,
        ),
        (
            "5xx",
            stats.status.s5xx,
            Some(Tone::Danger),
            StatusBucket::S5xx,
        ),
        (
            shared.failed,
            stats.status.failed,
            Some(Tone::Danger),
            StatusBucket::Failed,
        ),
        (
            shared.tunnel,
            stats.status.tunnel,
            None,
            StatusBucket::Tunnel,
        ),
        (
            shared.pending,
            stats.status.pending,
            None,
            StatusBucket::Pending,
        ),
    ]
}

fn paint_status_bucket(ui: &mut egui::Ui, text: &str, tone: Option<Tone>) {
    let palette = Palette::of(ui);
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_owned(), fonts::data(), palette.text);
    let tick_lead = if tone.is_some() {
        Layout::TICK_WIDTH + Space::S
    } else {
        0.0
    };
    let size = egui::vec2(
        tick_lead + galley.size().x,
        galley.size().y.max(Layout::TICK_HEIGHT),
    );
    let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    if !ui.is_rect_visible(rect) {
        return;
    }
    if let Some(tone) = tone {
        let tick_top = rect.center().y - Layout::TICK_HEIGHT / 2.0;
        let tick_rect = egui::Rect::from_min_size(
            egui::pos2(rect.left(), tick_top),
            egui::vec2(Layout::TICK_WIDTH, Layout::TICK_HEIGHT),
        );
        ui.painter()
            .rect_filled(tick_rect, Radius::PANE, tone_color(tone, ui.ctx().theme()));
    }
    let text_pos = egui::pos2(
        rect.left() + tick_lead,
        rect.center().y - galley.size().y / 2.0,
    );
    ui.painter().galley(text_pos, galley, palette.text);
}

fn format_content_types(stats: &NodeStats) -> String {
    if stats.content_types.is_empty() {
        return "—".to_owned();
    }
    let mut pairs: Vec<(&String, &u64)> = stats.content_types.iter().collect();
    pairs.sort_by(|left, right| right.1.cmp(left.1).then_with(|| left.0.cmp(right.0)));
    pairs
        .into_iter()
        .take(5)
        .map(|(ct, count)| format!("{ct} ({count})"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Formats a UTC wall-clock timestamp as `HH:MM:SS UTC` (or `—` when absent).
pub(super) fn format_wall_time(time: Option<SystemTime>) -> String {
    let Some(time) = time else {
        return "—".to_owned();
    };
    let Ok(duration) = time.duration_since(SystemTime::UNIX_EPOCH) else {
        return "—".to_owned();
    };
    let secs = duration.as_secs() % 86_400;
    let hours = secs / 3_600;
    let minutes = (secs % 3_600) / 60;
    let seconds = secs % 60;
    format!("{hours:02}:{minutes:02}:{seconds:02} UTC")
}

#[cfg(test)]
mod tests;
