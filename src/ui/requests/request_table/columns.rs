//! Column definitions of the request list: sortable fields, their widths,
//! and row ordering.

use std::cmp::Ordering;

use egui_extras::Column;
use http_inspector_app::analysis::filter::content_type;
use http_inspector_app::exchange::Exchange;

use super::cells::{duration, target_text};
use crate::ui::i18n::Language;
use crate::ui::requests::outcome_view::status_rank;
use crate::ui::style::tokens::{Layout, Space};

/// Space before the method, kept free for the selection bar of the row.
pub(super) const ROW_LEAD: f32 = Layout::SELECTION_BAR_WIDTH + Space::S;
/// Space before the status text, kept for the failure tick.
const STATUS_LEAD: f32 = Layout::TICK_WIDTH + Space::S;

/// Sortable column of the request list.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Field {
    Method,
    Target,
    Status,
    Type,
    Size,
    Duration,
    Waterfall,
}

impl Field {
    pub(super) const ALL: [Self; 7] = [
        Self::Method,
        Self::Target,
        Self::Status,
        Self::Type,
        Self::Size,
        Self::Duration,
        Self::Waterfall,
    ];

    pub(super) const fn title(self, lang: Language) -> &'static str {
        let text = lang.requests();
        match self {
            Self::Method => text.col_method,
            Self::Target => text.col_path,
            Self::Status => lang.shared().status,
            Self::Type => text.col_type,
            Self::Size => text.col_size,
            Self::Duration => text.col_duration,
            Self::Waterfall => text.col_waterfall,
        }
    }

    /// Minimum width kept even if the user drags a column narrow.
    pub(super) const fn min_width(self) -> f32 {
        let widths = Layout::REQUEST_COLUMNS;
        match self {
            Self::Method => widths.method_min,
            Self::Target => widths.path_resize_min,
            Self::Status => widths.status_min,
            Self::Type => widths.kind_min,
            Self::Size => widths.size_min,
            Self::Duration => widths.duration_min,
            Self::Waterfall => widths.waterfall_min,
        }
    }

    /// Numbers line up on the right so that their digits compare.
    pub(super) const fn is_numeric(self) -> bool {
        matches!(self, Self::Size | Self::Duration)
    }

    /// Text before the title, matching the lead of the column's cells.
    pub(super) const fn lead(self) -> f32 {
        match self {
            Self::Method => ROW_LEAD,
            Self::Status => STATUS_LEAD,
            Self::Waterfall => Space::XS,
            _ => 0.0,
        }
    }

    /// Columns truncate their text instead of clipping, because a clipped
    /// cell gets its own clip rectangle and therefore its own draw call.
    pub(super) fn column(self, width: f32) -> Column {
        Column::initial(width.max(self.min_width())).at_least(self.min_width())
    }

    pub(super) fn compare(self, left: &Exchange, right: &Exchange) -> Ordering {
        match self {
            Self::Method => left
                .request()
                .method()
                .as_str()
                .cmp(right.request().method().as_str()),
            Self::Target => target_text(left).cmp(target_text(right)),
            Self::Status => status_rank(left.outcome()).cmp(&status_rank(right.outcome())),
            Self::Type => content_type(left).cmp(&content_type(right)),
            Self::Size => left.received_bytes().cmp(&right.received_bytes()),
            Self::Duration => duration(left).cmp(&duration(right)),
            Self::Waterfall => left
                .started()
                .cmp(&right.started())
                .then_with(|| left.id().value().cmp(&right.id().value())),
        }
    }
}

/// Computes responsive initial column widths for `viewport_width`.
/// When all seven columns fit, `Path` takes the spare width. When the
/// table is narrower, `Path` fills the space beside the leading columns
/// that fit cleanly without slicing the next column at the pane border, while
/// the remaining columns stay reachable via horizontal scrolling.
pub(super) fn column_widths(viewport_width: f32, spacing_x: f32, scroll_gutter: f32) -> [f32; 7] {
    let w = Layout::REQUEST_COLUMNS;
    let pack = |method, target, status| {
        [
            method,
            target,
            status,
            w.kind,
            w.size,
            w.duration,
            w.waterfall,
        ]
    };

    let usable = (viewport_width - scroll_gutter).max(0.0);
    let fixed_wide = w.method + w.status_wide + w.kind + w.size + w.duration + w.waterfall;
    let all_spacing = spacing_x * 6.0;
    if usable >= fixed_wide + all_spacing + w.path_min {
        return pack(
            w.method,
            (usable - fixed_wide - all_spacing).floor(),
            w.status_wide,
        );
    }

    let visible = viewport_width.max(0.0);
    for (gaps, fixed_non_path) in [
        (
            5.0,
            w.method + w.status_compact + w.kind + w.size + w.duration,
        ),
        (4.0, w.method + w.status_compact + w.kind + w.size),
        (3.0, w.method + w.status_compact + w.kind),
    ] {
        let fixed = spacing_x.mul_add(gaps, fixed_non_path) + Space::XS;
        if visible >= fixed + w.path_min {
            return pack(w.method, (visible - fixed).floor(), w.status_compact);
        }
    }

    let method = w
        .method
        .min((visible * 0.22).floor().max(Field::Method.min_width()));
    let status = w
        .status_compact
        .min((visible * 0.30).floor().max(Field::Status.min_width()));
    let target = spacing_x
        .mul_add(-2.0, visible - method - status - Space::XS)
        .floor();
    pack(method, w.path_compact.fit(target), status)
}
