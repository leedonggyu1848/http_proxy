//! Virtualized host -> path tree pane with keyboard navigation, counts in
//! aligned monospace columns, and brief new-node highlights.

use std::time::Duration;

use eframe::egui::{self, Key, RichText};
use http_inspector_app::analysis::url_map::{
    NodeStats, RowKind, TreeSortField, UrlMap, ViewNodeKey, VisibleRow,
};

use super::MapPanel;
use crate::i18n::{self, Language};
use crate::style::fonts;
use crate::style::theme::Palette;
use crate::style::tokens::{Layout, Space};
use crate::workbench::{text, tree};

const NEW_NODE_HIGHLIGHT: Duration = Duration::from_secs(2);

pub(super) fn show(
    panel: &mut MapPanel,
    ui: &mut egui::Ui,
    map: &UrlMap,
    shortcuts_allowed: bool,
    lang: Language,
) {
    if panel.cached_rows.is_empty() {
        let message = if map.node_count() == 0 {
            lang.map().no_urls_yet
        } else {
            lang.map().no_nodes_match
        };
        ui.centered_and_justified(|ui| {
            ui.add(egui::Label::new(RichText::new(message).weak()).wrap());
        });
        return;
    }

    let available_height = ui.available_height().max(Layout::TREE_ROW_HEIGHT);
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "positive viewport height divided by fixed row height"
    )]
    {
        panel.page_rows = ((available_height / Layout::TREE_ROW_HEIGHT).floor() as usize).max(1);
    }

    if shortcuts_allowed {
        handle_keyboard(panel, ui);
    }

    let mut scroll = egui::ScrollArea::both()
        .id_salt("url-map-tree-rows")
        .auto_shrink([false, false]);
    if let Some(offset) = panel.restore_tree_offset.take() {
        scroll = scroll.scroll_offset(offset);
    }
    if let Some(target_row) = panel.keyboard_scroll_to.take() {
        #[allow(clippy::cast_precision_loss, reason = "row index for scroll offset")]
        let offset = available_height
            .mul_add(-0.35, target_row as f32 * Layout::TREE_ROW_HEIGHT)
            .max(0.0);
        scroll = scroll.vertical_scroll_offset(offset);
    }

    let mut toggle_key: Option<(ViewNodeKey, bool)> = None;
    let mut select_key: Option<ViewNodeKey> = None;
    let mut any_fading = false;
    let row_count = panel.cached_rows.len();

    let output = scroll.show_rows(ui, Layout::TREE_ROW_HEIGHT, row_count, |ui, range| {
        ui.spacing_mut().item_spacing.y = 0.0;
        for index in range {
            let Some(row) = panel.cached_rows.get(index) else {
                continue;
            };
            let is_selected = panel.selected.as_ref() == Some(&row.key);
            let related = panel.endpoint_cache.selected_key().is_some_and(|key| {
                key == &row.key
                    || (!row.expansion.is_expanded()
                        && key.origin == row.key.origin
                        && key.path.starts_with(&row.key.path))
            });
            let outcome = render_row(ui, row, is_selected, related, panel.sort, lang);
            if outcome.toggled {
                toggle_key = Some((row.key.clone(), !row.expansion.is_expanded()));
            }
            if outcome.clicked {
                select_key = Some(row.key.clone());
            }
            any_fading |= outcome.fading;
        }
    });

    panel.tree_offset = output.state.clamped_offset();
    if let Some((key, expanded)) = toggle_key {
        panel.set_expanded(key, expanded);
        ui.ctx().request_repaint();
    }
    if let Some(key) = select_key {
        panel
            .graph_selection
            .replace([key.origin.host().to_owned()]);
        panel.selected = Some(key);
        panel.endpoint_table.clear_focus(ui.ctx());
    }
    if any_fading {
        ui.ctx().request_repaint_after(Duration::from_millis(200));
    }
}

struct RowOutcome {
    clicked: bool,
    toggled: bool,
    fading: bool,
}

/// One 24pt tree row: the node name, then its counts right-aligned in fixed
/// columns so they line up from row to row (D15, D18).
fn render_row(
    ui: &mut egui::Ui,
    row: &VisibleRow,
    is_selected: bool,
    related: bool,
    sort: TreeSortField,
    lang: Language,
) -> RowOutcome {
    let palette = Palette::of(ui);
    let age = row.created_at.elapsed();
    let fading = age < NEW_NODE_HIGHLIGHT;
    if fading && !is_selected && !related {
        let rect = egui::Rect::from_min_size(
            ui.cursor().min,
            egui::vec2(ui.available_width(), Layout::TREE_ROW_HEIGHT),
        );
        let strength = new_highlight_strength(age);
        ui.painter().rect_filled(
            rect,
            0.0,
            palette.surfaces.cross_highlight.gamma_multiply(strength),
        );
    }
    let mark = if is_selected {
        tree::Mark::Selected
    } else if related {
        tree::Mark::Highlighted
    } else {
        tree::Mark::None
    };
    let shown = tree::row(
        ui,
        tree::TreeRow::new(row.depth, &row.label)
            .disclosure(tree::Disclosure::new(
                row.expansion.is_expandable(),
                row.expansion.is_expanded(),
            ))
            .mark(mark)
            .clickable(),
        |ui| render_row_metrics(ui, row, &palette, sort, lang),
    );
    let response = shown.response.on_hover_ui(|ui| {
        ui.monospace(row.key.display_url());
        ui.label(status_breakdown(&row.subtree, lang));
    });
    let clicked = response.clicked() && !shown.toggled;
    let toggled = shown.toggled || (response.double_clicked() && row.expansion.is_expandable());
    RowOutcome {
        clicked,
        toggled,
        fading,
    }
}

fn format_row_label(row: &VisibleRow, palette: &Palette) -> RichText {
    match row.kind {
        RowKind::Origin => RichText::new(&row.label)
            .font(fonts::control())
            .color(palette.text),
        RowKind::FoldedId { count } => RichText::new(text::folded_ids(&row.label, count))
            .font(fonts::data())
            .color(palette.secondary),
        RowKind::Segment => RichText::new(&row.label)
            .font(fonts::data())
            .color(palette.text),
    }
}

/// Party and tunnel markers, methods, failures, and the request count,
/// right to left from the row's right edge.
fn render_row_metrics(
    ui: &mut egui::Ui,
    row: &VisibleRow,
    palette: &Palette,
    sort: TreeSortField,
    lang: Language,
) {
    let stats = &row.subtree;
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        ui.add_space(Space::SM);
        let data = |text: String, color| RichText::new(text).font(fonts::data()).color(color);
        column(
            ui,
            Layout::MAP_COUNT_WIDTH,
            data(
                i18n::map::request_total(lang, stats.request_count),
                palette.text,
            ),
        );
        let errors = stats.status.errors();
        let metric = sort_metric(stats, sort);
        if metric.is_none()
            || ui.available_width()
                >= Layout::MAP_LABEL_MIN_WIDTH + Layout::MAP_COUNT_WIDTH + Layout::MAP_METRIC_WIDTH
        {
            let errors_text = if errors > 0 {
                data(i18n::map::error_total(lang, errors), palette.error)
            } else {
                RichText::new("")
            };
            column(ui, Layout::MAP_COUNT_WIDTH, errors_text);
        }
        if let Some(metric) = metric {
            column(ui, Layout::MAP_METRIC_WIDTH, data(metric, palette.text));
        }
        let mut methods: Vec<String> = stats
            .methods
            .names()
            .into_iter()
            .take(MAX_METHODS)
            .map(str::to_owned)
            .collect();
        let total_methods = stats.methods.names().len();
        if total_methods > MAX_METHODS {
            methods.push(format!("+{}", total_methods - MAX_METHODS));
        }
        let methods = methods.join(" ");
        let room = |ui: &egui::Ui, value: &str, font| {
            let width = ui
                .painter()
                .layout_no_wrap(value.to_owned(), font, palette.secondary)
                .size()
                .x;
            ui.available_width()
                >= width + ui.spacing().item_spacing.x + Layout::MAP_LABEL_MIN_WIDTH
        };
        if !methods.is_empty() && room(ui, &methods, fonts::data()) {
            ui.add(egui::Label::new(data(methods, palette.secondary)).selectable(false));
        }
        let shared = lang.shared();
        let mut markers = Vec::new();
        if stats.has_tunnel {
            markers.push(shared.tunnel);
        }
        if stats.is_third_party() {
            markers.push(shared.third_party);
        }
        let markers = markers.join(" · ");
        if !markers.is_empty() && room(ui, &markers, fonts::control()) {
            ui.add(
                egui::Label::new(
                    RichText::new(markers)
                        .font(fonts::control())
                        .color(palette.secondary),
                )
                .selectable(false),
            );
        }
        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.add(
                egui::Label::new(format_row_label(row, palette))
                    .truncate()
                    .selectable(false),
            );
        });
    });
}

/// Methods listed in a row before the rest are counted as `+N`.
const MAX_METHODS: usize = 4;

/// Display the selected metric alongside traffic without repeating counts.
fn sort_metric(stats: &NodeStats, sort: TreeSortField) -> Option<String> {
    match sort {
        TreeSortField::ErrorRate => Some(http_inspector_ui_model::endpoint_view::error_rate(
            stats.status.errors(),
            stats.status.completed_http(),
        )),
        TreeSortField::Average => Some(
            stats
                .avg_duration_ms()
                .map_or_else(|| "—".to_owned(), text::milliseconds),
        ),
        TreeSortField::Bytes => Some(text::byte_count(stats.total_bytes)),
        TreeSortField::Name | TreeSortField::Requests | TreeSortField::Errors => None,
    }
}

fn column(ui: &mut egui::Ui, width: f32, text: RichText) {
    ui.allocate_ui_with_layout(
        egui::vec2(width, Layout::TREE_ROW_HEIGHT),
        egui::Layout::right_to_left(egui::Align::Center),
        |ui| {
            ui.add(egui::Label::new(text).truncate().selectable(false));
        },
    );
}

/// Every status count of a node, for the row tooltip and screen readers.
fn status_breakdown(stats: &NodeStats, lang: Language) -> String {
    let counts = compact_status_numbers(stats, lang);
    if counts.is_empty() {
        i18n::map::request_total(lang, stats.request_count)
    } else {
        format!(
            "{} · {counts}",
            i18n::map::request_total(lang, stats.request_count)
        )
    }
}

fn compact_status_numbers(stats: &NodeStats, lang: Language) -> String {
    let map = lang.map();
    let mut parts = Vec::new();
    if stats.status.s2xx > 0 {
        parts.push(format!("2xx:{}", stats.status.s2xx));
    }
    if stats.status.s3xx > 0 {
        parts.push(format!("3xx:{}", stats.status.s3xx));
    }
    let errs = stats.status.errors();
    if errs > 0 {
        parts.push(format!("{}:{errs}", map.status_err_short));
    }
    if stats.status.tunnel > 0 {
        parts.push(format!("{}:{}", map.status_tun_short, stats.status.tunnel));
    }
    if stats.status.pending > 0 {
        parts.push(format!(
            "{}:{}",
            map.status_pend_short, stats.status.pending
        ));
    }
    parts.join(" ")
}

/// Share of the cross-highlight color left on a node of `age`: full when
/// the node appears, fading to none over [`NEW_NODE_HIGHLIGHT`].
fn new_highlight_strength(age: Duration) -> f32 {
    1.0 - (age.as_secs_f32() / NEW_NODE_HIGHLIGHT.as_secs_f32()).clamp(0.0, 1.0)
}

#[derive(Clone, Copy)]
enum TreeNavKey {
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
}

fn take_nav_keys(ui: &egui::Ui) -> Vec<TreeNavKey> {
    let mut keys = Vec::new();
    ui.input_mut(|input| {
        input.events.retain(|event| {
            if let egui::Event::Key {
                key,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
                ..
            } = *event
            {
                let mapped = match key {
                    Key::ArrowUp => Some(TreeNavKey::Up),
                    Key::ArrowDown => Some(TreeNavKey::Down),
                    Key::ArrowLeft => Some(TreeNavKey::Left),
                    Key::ArrowRight => Some(TreeNavKey::Right),
                    Key::Home => Some(TreeNavKey::Home),
                    Key::End => Some(TreeNavKey::End),
                    Key::PageUp => Some(TreeNavKey::PageUp),
                    Key::PageDown => Some(TreeNavKey::PageDown),
                    _ => None,
                };
                if let Some(nav) = mapped {
                    keys.push(nav);
                    return false;
                }
            }
            true
        });
    });
    keys
}

fn handle_keyboard(panel: &mut MapPanel, ui: &egui::Ui) {
    let keys = take_nav_keys(ui);
    if keys.is_empty() {
        return;
    }
    let len = panel.cached_rows.len();
    let Some(last) = len.checked_sub(1) else {
        return;
    };
    let mut current = panel
        .selected
        .as_ref()
        .and_then(|sel| panel.cached_rows.iter().position(|row| &row.key == sel));
    let mut expanded_change: Option<(ViewNodeKey, bool)> = None;

    for key in keys {
        match key {
            TreeNavKey::Up => {
                current = Some(current.map_or(last, |i| i.saturating_sub(1)));
            }
            TreeNavKey::Down => {
                current = Some(current.map_or(0, |i| (i + 1).min(last)));
            }
            TreeNavKey::Home => current = Some(0),
            TreeNavKey::End => current = Some(last),
            TreeNavKey::PageUp => {
                current = Some(current.map_or(last, |i| i.saturating_sub(panel.page_rows)));
            }
            TreeNavKey::PageDown => {
                current = Some(current.map_or(0, |i| i.saturating_add(panel.page_rows).min(last)));
            }
            TreeNavKey::Right => {
                if let Some(idx) = current
                    && let Some(row) = panel.cached_rows.get(idx)
                {
                    if row.expansion.is_expandable() && !row.expansion.is_expanded() {
                        expanded_change = Some((row.key.clone(), true));
                    } else if row.expansion.is_expanded() && idx < last {
                        current = Some(idx + 1);
                    }
                }
            }
            TreeNavKey::Left => {
                if let Some(idx) = current
                    && let Some(row) = panel.cached_rows.get(idx)
                {
                    if row.expansion.is_expanded() {
                        expanded_change = Some((row.key.clone(), false));
                    } else if let Some(parent_key) = &row.parent
                        && let Some(parent_idx) =
                            panel.cached_rows.iter().position(|r| &r.key == parent_key)
                    {
                        current = Some(parent_idx);
                    }
                }
            }
        }
    }

    if let Some((key, expanded)) = expanded_change {
        panel.set_expanded(key, expanded);
    }
    if let Some(idx) = current
        && let Some(row) = panel.cached_rows.get(idx)
    {
        panel
            .graph_selection
            .replace([row.key.origin.host().to_owned()]);
        panel.selected = Some(row.key.clone());
        panel.keyboard_scroll_to = Some(idx);
    }
    ui.memory_mut(|memory| memory.move_focus(egui::FocusDirection::None));
    ui.ctx().request_repaint();
}

#[cfg(test)]
mod tests {
    use super::*;
    use http::Method;
    use http_inspector_app::analysis::url_map::StatusBucket;
    use std::time::SystemTime;

    #[test]
    fn compact_status_numbers_includes_tunnel_and_pending_for_accessibility() {
        let now = SystemTime::UNIX_EPOCH;
        let mut stats = NodeStats::default();
        stats.record_request(&Method::GET, StatusBucket::S2xx, now, false, false);
        stats.record_request(&Method::CONNECT, StatusBucket::Tunnel, now, false, true);
        stats.record_request(&Method::GET, StatusBucket::Pending, now, false, false);
        stats.record_request(&Method::CONNECT, StatusBucket::Failed, now, false, true);
        assert_eq!(
            compact_status_numbers(&stats, Language::English),
            "2xx:1 err:1 tun:1 pend:1"
        );
    }
}
