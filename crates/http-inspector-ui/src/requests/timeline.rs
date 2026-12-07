//! Full-width capture overview and time-range selection.

use eframe::egui;
use http_inspector_ui_model::timeline::{
    OverviewTimeline, SelectionHit, TimeRange, hit_test_selection,
};
use http_inspector_ui_model::tone::Tone;

use crate::i18n::Language;
use crate::style::fonts;
use crate::style::tokens::{Layout, StrokeWidth, ThemeTokens};

#[derive(Default)]
pub(crate) struct OverviewTimelineWidget {
    drag: Option<Drag>,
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

impl OverviewTimelineWidget {
    #[expect(
        clippy::too_many_lines,
        reason = "selection input and painting share one allocated response"
    )]
    pub(crate) fn show(
        &mut self,
        ui: &mut egui::Ui,
        timeline: &OverviewTimeline,
        selection: Option<TimeRange>,
        lang: Language,
    ) -> Option<SelectionChange> {
        let (rect, response) = ui.allocate_exact_size(
            egui::vec2(ui.available_width(), Layout::TIMELINE_HEIGHT),
            egui::Sense::click_and_drag(),
        );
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
        paint(ui, timeline, visible_selection, ruler, canvas);
        if visible_selection.is_some() {
            let label = lang.requests().timeline_reset_range;
            let button = egui::Rect::from_min_size(
                egui::pos2(rect.right() - Layout::TIMELINE_RESET_WIDTH, rect.top()),
                egui::vec2(Layout::TIMELINE_RESET_WIDTH, Layout::TIMELINE_RULER_HEIGHT),
            );
            if ui
                .put(button, egui::Button::new(label).frame(false))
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

#[expect(
    clippy::too_many_lines,
    reason = "ruler, bars, selection, and separator share one painter"
)]
fn paint(
    ui: &egui::Ui,
    timeline: &OverviewTimeline,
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
    if let Some(range) = selection
        && let Some((left, right)) = timeline.selection_fractions(range)
    {
        let left = left.mul_add(canvas.width(), canvas.left());
        let right = right.mul_add(canvas.width(), canvas.left());
        let selected_rect = egui::Rect::from_x_y_ranges(left..=right, canvas.y_range());
        painter.rect_filled(
            selected_rect,
            0.0,
            tokens.surfaces.pane.blend(tokens.surfaces.selected),
        );
    }
    let mut max_ticks = 2_u8;
    while max_ticks < 8 && ruler.width() >= Layout::TIMELINE_TICK_MIN_SPACING * f32::from(max_ticks)
    {
        max_ticks += 1;
    }
    for tick in timeline.ticks(usize::from(max_ticks)) {
        let x = tick.frac.mul_add(ruler.width(), ruler.left());
        if selection.is_some()
            && x > ruler.right() - Layout::TIMELINE_RESET_WIDTH - Layout::TIMELINE_TICK_LABEL_INSET
        {
            continue;
        }
        painter.text(
            egui::pos2(x + Layout::TIMELINE_TICK_LABEL_INSET, ruler.center().y),
            egui::Align2::LEFT_CENTER,
            tick.label,
            fonts::status(),
            tokens.text.secondary,
        );
        painter.line_segment(
            [
                egui::pos2(x, ruler.bottom() - Layout::TIMELINE_TICK_LABEL_INSET),
                egui::pos2(x, ruler.bottom()),
            ],
            egui::Stroke::new(StrokeWidth::STRUCTURAL, tokens.borders.structural),
        );
    }
    let visible_lanes = u8::try_from(
        timeline
            .lane_count()
            .clamp(1, usize::from(Layout::TIMELINE_MAX_VISIBLE_LANES)),
    )
    .unwrap_or(Layout::TIMELINE_MAX_VISIBLE_LANES);
    let lane_count = f32::from(visible_lanes);
    let lane_step =
        (canvas.height() / lane_count).min(Layout::TIMELINE_BAR_HEIGHT + Layout::TIMELINE_LANE_GAP);
    let bar_height = lane_step.clamp(1.0, Layout::TIMELINE_BAR_HEIGHT);
    for bar in timeline.bars() {
        let start = bar.start_frac.mul_add(canvas.width(), canvas.left());
        let end = bar.end_frac.mul_add(canvas.width(), canvas.left());
        let lane = u8::try_from(bar.lane % usize::from(visible_lanes)).unwrap_or_default();
        let y = f32::from(lane).mul_add(lane_step, canvas.top() + Layout::TIMELINE_BAR_TOP_INSET);
        let bar_rect = egui::Rect::from_min_size(
            egui::pos2(start, y),
            egui::vec2(
                (end - start).max(Layout::TIMELINE_MIN_BAR_WIDTH),
                bar_height,
            ),
        );
        let active = selection.is_none_or(|range| timeline.bar_overlaps_range(bar, range));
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
    if let Some(range) = selection
        && let Some((left, right)) = timeline.selection_fractions(range)
    {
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
