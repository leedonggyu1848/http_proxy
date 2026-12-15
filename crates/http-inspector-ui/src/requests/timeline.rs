//! Full-width capture overview and time-range selection.

use std::time::{Duration, Instant};

use eframe::egui;
use http_inspector_app::analysis::filter::RecordList;
use http_inspector_app::exchange::{Exchange, RecordId};
use http_inspector_ui_model::outcome_view::outcome_tone;
use http_inspector_ui_model::timeline::{
    OverviewTimeline, SelectionHit, TimeRange, hit_test_selection,
};
use http_inspector_ui_model::tone::Tone;

use crate::i18n::Language;
use crate::style::fonts;
use crate::style::tokens::{Layout, StrokeWidth, ThemeTokens};

const LIVE_REFRESH: Duration = Duration::from_millis(250);

#[derive(Clone, Copy, PartialEq, Eq)]
struct CacheKey {
    revision: u64,
    len: usize,
    first: Option<RecordId>,
    last: Option<RecordId>,
    width_bits: u32,
}

#[derive(Clone, Copy)]
pub(crate) struct PaintBar {
    start_frac: f32,
    end_frac: f32,
    start_offset: Duration,
    end_offset: Duration,
    lane: u8,
    tone: Option<Tone>,
}

struct LiveRecord {
    record: Exchange,
    settled: Option<Duration>,
    tone: Option<Tone>,
}

impl LiveRecord {
    fn new(record: &Exchange) -> Self {
        Self {
            record: record.clone(),
            settled: record.timing().settled(),
            tone: outcome_tone(record.outcome()),
        }
    }

    fn changed(&self) -> bool {
        !self.record.is_live()
            || self.record.timing().settled() != self.settled
            || outcome_tone(self.record.outcome()) != self.tone
    }
}

#[derive(Default)]
pub(crate) struct TimelineCache {
    key: Option<CacheKey>,
    timeline: Option<OverviewTimeline>,
    bars: Vec<PaintBar>,
    live: Vec<LiveRecord>,
    refreshed_at: Option<Instant>,
    #[cfg(test)]
    pub(crate) rebuilds: usize,
}

impl TimelineCache {
    pub(crate) fn get(
        &mut self,
        records: &RecordList<Exchange>,
        now: Instant,
        width: f32,
    ) -> Option<(&OverviewTimeline, &[PaintBar])> {
        let key = CacheKey {
            revision: records.revision(),
            len: records.len(),
            first: records.iter().next().map(Exchange::id),
            last: records.iter().next_back().map(Exchange::id),
            width_bits: width.to_bits(),
        };
        let live_changed = self.live.iter().any(LiveRecord::changed);
        let live_due = !self.live.is_empty()
            && self
                .refreshed_at
                .is_none_or(|refreshed| now.saturating_duration_since(refreshed) >= LIVE_REFRESH);
        if self.key != Some(key) || live_changed || live_due {
            self.timeline = OverviewTimeline::from_exchanges(records.iter(), now);
            self.bars = self
                .timeline
                .as_ref()
                .map_or_else(Vec::new, |timeline| aggregate_bars(timeline, width));
            self.live = records
                .iter()
                .filter(|record| record.is_live())
                .map(LiveRecord::new)
                .collect();
            self.refreshed_at = Some(now);
            self.key = Some(key);
            #[cfg(test)]
            {
                self.rebuilds += 1;
            }
        }
        self.timeline
            .as_ref()
            .map(|timeline| (timeline, self.bars.as_slice()))
    }
}

const fn tone_order(tone: Option<Tone>) -> u8 {
    match tone {
        None | Some(Tone::Success) => 0,
        Some(Tone::Warning) => 1,
        Some(Tone::Danger) => 2,
    }
}

fn aggregate_bars(timeline: &OverviewTimeline, width: f32) -> Vec<PaintBar> {
    let lanes = usize::from(Layout::TIMELINE_MAX_VISIBLE_LANES);
    let mut bars: Vec<_> = timeline
        .bars()
        .iter()
        .map(|bar| PaintBar {
            start_frac: bar.start_frac,
            end_frac: bar.end_frac,
            start_offset: bar.start_offset,
            end_offset: bar.end_offset,
            lane: u8::try_from(bar.lane % lanes).unwrap_or_default(),
            tone: bar.tone,
        })
        .collect();
    bars.sort_by(|a, b| {
        (a.lane, tone_order(a.tone))
            .cmp(&(b.lane, tone_order(b.tone)))
            .then_with(|| a.start_frac.total_cmp(&b.start_frac))
    });
    let mut merged: Vec<PaintBar> = Vec::with_capacity(bars.len());
    for bar in bars {
        if let Some(last) = merged.last_mut()
            && last.lane == bar.lane
            && last.tone == bar.tone
            && bar.start_frac * width
                <= last.end_frac.mul_add(width, Layout::TIMELINE_MIN_BAR_WIDTH)
        {
            last.end_frac = last.end_frac.max(bar.end_frac);
            last.end_offset = last.end_offset.max(bar.end_offset);
        } else {
            merged.push(bar);
        }
    }
    merged
}

#[derive(Default)]
pub(crate) struct OverviewTimelineWidget {
    drag: Option<Drag>,
    #[cfg(test)]
    pub(crate) last_rect: Option<egui::Rect>,
}

#[derive(Clone, Copy)]
pub(crate) enum SelectionChange {
    Set(TimeRange),
    Clear,
}

impl SelectionChange {
    pub(crate) const fn value(self) -> Option<TimeRange> {
        match self {
            Self::Set(range) => Some(range),
            Self::Clear => None,
        }
    }
}

#[derive(Clone, Copy)]
struct Drag {
    start_x: f32,
    original: Option<TimeRange>,
    hit: SelectionHit,
}

fn visible_lanes(timeline: &OverviewTimeline) -> u8 {
    u8::try_from(timeline.lane_count())
        .unwrap_or(u8::MAX)
        .clamp(1, Layout::TIMELINE_MAX_VISIBLE_LANES)
}

impl OverviewTimelineWidget {
    /// Reserve enough space to drag a range even on a single lane.
    pub(crate) fn height(timeline: &OverviewTimeline) -> f32 {
        let step = Layout::TIMELINE_BAR_HEIGHT + Layout::TIMELINE_LANE_GAP;
        f32::from(visible_lanes(timeline))
            .mul_add(step, Layout::TIMELINE_RULER_HEIGHT)
            .clamp(Layout::TIMELINE_MIN_HEIGHT, Layout::TIMELINE_MAX_HEIGHT)
    }

    #[expect(
        clippy::too_many_lines,
        reason = "selection input and painting share one allocated response"
    )]
    pub(crate) fn show(
        &mut self,
        ui: &mut egui::Ui,
        timeline: &OverviewTimeline,
        bars: &[PaintBar],
        selection: Option<TimeRange>,
        lang: Language,
    ) -> Option<SelectionChange> {
        let (rect, response) = ui.allocate_exact_size(
            egui::vec2(ui.available_width(), Self::height(timeline)),
            egui::Sense::click_and_drag(),
        );
        #[cfg(test)]
        {
            self.last_rect = Some(rect);
        }
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::Role::Slider, true, lang.requests().timeline_overview)
        });
        let ruler = egui::Rect::from_min_size(
            rect.min,
            egui::vec2(rect.width(), Layout::TIMELINE_RULER_HEIGHT),
        );
        let canvas = egui::Rect::from_min_max(egui::pos2(rect.left(), ruler.bottom()), rect.max);
        let mut changed = None;
        if response.drag_started()
            && let Some(pointer) = response.interact_pointer_pos()
        {
            let start_x = pointer.x - response.drag_delta().x;
            let hit = selection
                .and_then(|range| selection_hit(timeline, range, canvas, start_x))
                .unwrap_or(SelectionHit::Outside);
            self.drag = Some(Drag {
                start_x,
                original: selection,
                hit,
            });
        }
        if let Some(drag) = self.drag {
            let pointer_x = response.interact_pointer_pos().map_or_else(
                || drag.start_x + response.drag_delta().x,
                |pointer| pointer.x,
            );
            let distance = pointer_x - drag.start_x;
            if response.dragged() || response.drag_stopped() {
                let next = match (drag.hit, drag.original) {
                    (SelectionHit::Body, Some(original)) => {
                        Some(timeline.shift_range(original, distance / canvas.width()))
                    }
                    (SelectionHit::LeftHandle, Some(original)) => {
                        Some(original.resized_left(instant_at(timeline, canvas, pointer_x)))
                    }
                    (SelectionHit::RightHandle, Some(original)) => {
                        Some(original.resized_right(instant_at(timeline, canvas, pointer_x)))
                    }
                    _ if distance.abs() >= Layout::TIMELINE_MIN_SELECTION_PX => {
                        Some(timeline.range_from_fractions(
                            fraction_at(canvas, drag.start_x),
                            fraction_at(canvas, pointer_x),
                        ))
                    }
                    _ if response.drag_stopped() => None,
                    _ => selection,
                };
                if next != selection {
                    changed = Some(next.map_or(SelectionChange::Clear, SelectionChange::Set));
                }
                ui.ctx().request_repaint();
            }
            if response.drag_stopped() {
                self.drag = None;
            }
        } else if selection.is_some() && (response.double_clicked() || response.clicked()) {
            let hit = response.interact_pointer_pos().and_then(|pointer| {
                selection.and_then(|range| selection_hit(timeline, range, canvas, pointer.x))
            });
            if response.double_clicked() || hit == Some(SelectionHit::Outside) {
                changed = Some(SelectionChange::Clear);
            }
        }

        let visible_selection = changed.map_or(selection, SelectionChange::value);
        paint(ui, timeline, bars, visible_selection, ruler, canvas);
        if visible_selection.is_some() {
            let label = lang.requests().timeline_reset_range;
            let button = egui::Rect::from_min_size(
                egui::pos2(rect.right() - Layout::TIMELINE_RESET_WIDTH, rect.top()),
                egui::vec2(Layout::TIMELINE_RESET_WIDTH, Layout::TIMELINE_RULER_HEIGHT),
            );
            if ui
                .place(button, egui::Button::new(label).frame(false))
                .on_hover_text(lang.requests().tooltips.timeline_reset_range)
                .clicked()
            {
                changed = Some(SelectionChange::Clear);
            }
        }
        let hover = match selection.and_then(|range| {
            response
                .hover_pos()
                .and_then(|p| selection_hit(timeline, range, canvas, p.x))
        }) {
            Some(SelectionHit::LeftHandle | SelectionHit::RightHandle) => {
                egui::CursorIcon::ResizeHorizontal
            }
            Some(SelectionHit::Body) if response.dragged() => egui::CursorIcon::Grabbing,
            Some(SelectionHit::Body) => egui::CursorIcon::Grab,
            _ => egui::CursorIcon::Crosshair,
        };
        response
            .on_hover_cursor(hover)
            .on_hover_text(lang.requests().tooltips.timeline_overview);
        changed
    }
}

fn fraction_at(canvas: egui::Rect, x: f32) -> f32 {
    ((x - canvas.left()) / canvas.width()).clamp(0.0, 1.0)
}

fn instant_at(timeline: &OverviewTimeline, canvas: egui::Rect, x: f32) -> std::time::Instant {
    timeline.fraction_to_instant(fraction_at(canvas, x))
}

fn selection_hit(
    timeline: &OverviewTimeline,
    range: TimeRange,
    canvas: egui::Rect,
    x: f32,
) -> Option<SelectionHit> {
    let (left, right) = timeline.selection_fractions(range)?;
    Some(hit_test_selection(
        x,
        left.mul_add(canvas.width(), canvas.left()),
        right.mul_add(canvas.width(), canvas.left()),
        Layout::TIMELINE_HANDLE_HIT / 2.0,
    ))
}

fn paint_ticks(
    painter: &egui::Painter,
    timeline: &OverviewTimeline,
    ruler: egui::Rect,
    show_reset: bool,
    tokens: &ThemeTokens,
) {
    let label_end = ruler.right()
        - if show_reset {
            Layout::TIMELINE_RESET_WIDTH
        } else {
            0.0
        };
    let mut max_ticks = 2_u8;
    while max_ticks < 8 && ruler.width() >= Layout::TIMELINE_TICK_MIN_SPACING * f32::from(max_ticks)
    {
        max_ticks += 1;
    }
    for tick in timeline.ticks(usize::from(max_ticks)) {
        let x = tick.frac.mul_add(ruler.width(), ruler.left());
        let label = painter.layout_no_wrap(tick.label, fonts::status(), tokens.text.secondary);
        let left = x + Layout::TIMELINE_TICK_LABEL_INSET;
        if left + label.size().x > label_end {
            break;
        }
        let top = ruler.center().y - label.size().y / 2.0;
        painter.galley(egui::pos2(left, top), label, tokens.text.secondary);
        painter.line_segment(
            [
                egui::pos2(x, ruler.bottom() - Layout::TIMELINE_TICK_LABEL_INSET),
                egui::pos2(x, ruler.bottom()),
            ],
            egui::Stroke::new(StrokeWidth::STRUCTURAL, tokens.borders.structural),
        );
    }
}

fn paint(
    ui: &egui::Ui,
    timeline: &OverviewTimeline,
    bars: &[PaintBar],
    selection: Option<TimeRange>,
    ruler: egui::Rect,
    canvas: egui::Rect,
) {
    let tokens = ThemeTokens::for_theme(ui.ctx().theme());
    let painter = ui.painter().with_clip_rect(ruler.union(canvas));
    painter.rect_filled(ruler, 0.0, tokens.surfaces.chrome);
    painter.rect_filled(
        canvas,
        0.0,
        if selection.is_some() {
            tokens.surfaces.base
        } else {
            tokens.surfaces.pane
        },
    );
    let fractions = selection.and_then(|range| timeline.selection_fractions(range));
    if let Some((left, right)) = fractions {
        let left = left.mul_add(canvas.width(), canvas.left());
        let right = right.mul_add(canvas.width(), canvas.left());
        let selected_rect = egui::Rect::from_x_y_ranges(left..=right, canvas.y_range());
        painter.rect_filled(
            selected_rect,
            0.0,
            tokens.surfaces.pane.blend(tokens.surfaces.selected),
        );
    }
    paint_ticks(&painter, timeline, ruler, selection.is_some(), &tokens);
    let visible_lanes = visible_lanes(timeline);
    let lane_count = f32::from(visible_lanes);
    let lane_step =
        (canvas.height() / lane_count).min(Layout::TIMELINE_BAR_HEIGHT + Layout::TIMELINE_LANE_GAP);
    let bar_height = lane_step.clamp(1.0, Layout::TIMELINE_BAR_HEIGHT);
    let top = canvas.center().y - f32::midpoint((lane_count - 1.0) * lane_step, bar_height);
    for bar in bars {
        let start = bar.start_frac.mul_add(canvas.width(), canvas.left());
        let end = bar.end_frac.mul_add(canvas.width(), canvas.left());
        let lane = bar.lane % visible_lanes;
        let y = f32::from(lane).mul_add(lane_step, top);
        let bar_rect = egui::Rect::from_min_size(
            egui::pos2(start, y),
            egui::vec2(
                (end - start).max(Layout::TIMELINE_MIN_BAR_WIDTH),
                bar_height,
            ),
        );
        let active = selection.is_none_or(|range| {
            timeline
                .origin()
                .checked_add(bar.start_offset)
                .is_some_and(|start| {
                    range.overlaps_span(start, bar.end_offset.saturating_sub(bar.start_offset))
                })
        });
        let color = if active {
            match bar.tone {
                Some(Tone::Warning) => tokens.status.warn,
                Some(Tone::Danger) => tokens.status.error,
                _ => tokens.accent.primary,
            }
        } else {
            tokens.text.secondary
        };
        painter.rect_filled(bar_rect, 0.0, color);
    }
    if let Some((left, right)) = fractions {
        for frac in <[f32; 2]>::from((left, right)) {
            let x = frac.mul_add(canvas.width(), canvas.left());
            painter.rect_filled(
                egui::Rect::from_min_size(
                    egui::pos2(x - Layout::TIMELINE_HANDLE_WIDTH / 2.0, canvas.top()),
                    egui::vec2(Layout::TIMELINE_HANDLE_WIDTH, canvas.height()),
                ),
                0.0,
                tokens.accent.primary,
            );
        }
    }
    painter.line_segment(
        [canvas.left_bottom(), canvas.right_bottom()],
        egui::Stroke::new(StrokeWidth::STRUCTURAL, tokens.borders.structural),
    );
}

#[cfg(test)]
mod tests;
