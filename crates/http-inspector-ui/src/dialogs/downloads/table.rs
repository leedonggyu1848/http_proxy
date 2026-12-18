//! Fixed column headers and a virtualized, newest-first job list.

use super::{Action, selection::Selection};
use eframe::egui;
use http_inspector_app::exchange::ByteSize;
use http_inspector_app::media::{Job, JobId, Status};

use crate::i18n::{Language, dialogs::dash::duration_label};
use crate::style::fonts;
use crate::style::theme::Palette;
use crate::style::tokens::{Layout, Space};
use crate::workbench::table_rows::{self, CellStyle, ColumnSpan};
use crate::workbench::{chrome, controls};

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Filter {
    All,
    Active,
    Finished,
    Failed,
}

impl Filter {
    pub(super) const fn matches(self, status: Status) -> bool {
        match self {
            Self::All => true,
            Self::Active => status.active(),
            Self::Finished => matches!(status, Status::Completed | Status::Partial),
            Self::Failed => super::is_failure(status),
        }
    }

    pub(super) fn tabs(&mut self, ui: &mut egui::Ui, jobs: &[Job], lang: Language) -> bool {
        let text = lang.downloads();
        let previous = *self;
        controls::tab_list(ui, text.title, |ui| {
            for (filter, label) in [
                (Self::All, text.all),
                (Self::Active, text.active),
                (Self::Finished, text.finished),
                (Self::Failed, lang.shared().failed),
            ] {
                let count = jobs.iter().filter(|job| filter.matches(job.status)).count();
                if controls::counted_tab(ui, *self == filter, label, count).clicked() {
                    *self = filter;
                }
            }
        });
        *self != previous
    }
}

#[derive(Clone, Copy)]
pub(super) struct Input {
    pub(super) busy: bool,
    pub(super) shortcuts: bool,
}

pub(super) fn show(
    parent: &mut egui::Ui,
    rect: egui::Rect,
    jobs: &[&Job],
    selected: &mut Selection,
    input: Input,
    lang: Language,
) -> Option<Action> {
    let Input { busy, shortcuts } = input;
    let mut child = parent.new_child(egui::UiBuilder::new().id_salt("media-rows").max_rect(rect));
    let ui = &mut child;
    ui.shrink_clip_rect(rect);
    let columns = Columns::new(rect.width());
    let header = chrome::allocate(ui, Layout::TABLE_HEADER_HEIGHT);
    chrome::paint(ui, header, chrome::Edge::Bottom);
    columns.header(ui, header, lang);
    if jobs.is_empty() {
        ui.add_space(Space::SM);
        ui.vertical_centered(|ui| ui.label(lang.downloads().empty));
        return None;
    }
    let row_id = |id: JobId| egui::Id::unique(("download", id));
    let current = jobs.iter().position(|job| Some(job.id) == selected.anchor);
    let focused = ui.memory(egui::Memory::focused);
    let owns_keys = focused.is_none_or(|id| jobs.iter().any(|job| id == row_id(job.id)));
    let viewport = ui.available_height();
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "bounded viewport size in whole table rows"
    )]
    let page = (viewport / Layout::TABLE_ROW_HEIGHT) as usize;
    let moved = if shortcuts && owns_keys {
        table_rows::take_selection_keys(ui, current, jobs.len(), page.max(1), |_| false)
    } else {
        None
    };
    if shortcuts
        && owns_keys
        && ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::A))
    {
        selected.ids = jobs.iter().map(|j| j.id).collect();
        selected.anchor = jobs.first().map(|j| j.id);
    }
    let mut action = None;
    let mut scroll = egui::ScrollArea::vertical()
        .id_salt("history")
        .auto_shrink([false, false]);
    if let Some(index) = moved
        && let Some(job) = jobs.get(index)
    {
        let id = job.id;
        selected.set(Some(id));
        ui.memory_mut(|m| m.request_focus(row_id(id)));
        let id = ui.make_persistent_id("history");
        if let Some(offset) = table_rows::target_scroll_offset(ui.ctx(), id, index, viewport) {
            scroll = scroll.vertical_scroll_offset(offset).animated(false);
        }
    }
    let mut drag_target = None;
    let mut dragging = false;
    scroll.show_rows(ui, Layout::TABLE_ROW_HEIGHT, jobs.len(), |ui, rows| {
        for &job in jobs.get(rows).unwrap_or_default() {
            let row = chrome::allocate(ui, Layout::TABLE_ROW_HEIGHT);
            let response = ui.interact(row, row_id(job.id), egui::Sense::click_and_drag());
            selected.interact(&response, jobs, job.id);
            dragging |= response.dragged_by(egui::PointerButton::Primary)
                || response.drag_stopped_by(egui::PointerButton::Primary);
            if ui.rect_contains_pointer(row) {
                drag_target = Some(job.id);
            }
            action = action.or_else(|| selected.menu(&response, jobs, lang, busy));
            let chosen = selected.ids.contains(&job.id);
            columns.paint_row(ui, response, job, chosen, lang);
        }
    });
    if dragging && let Some(target) = drag_target {
        selected.range(jobs, target);
    }
    action
}

fn progress_hint(job: &Job) -> Option<String> {
    if job.file_format.is_some()
        || job.total == 0
        || !matches!(job.status, Status::Running | Status::Paused)
    {
        return None;
    }
    let percent = job.completed.saturating_mul(100) / job.total;
    Some(format!("{percent}%"))
}

struct Columns {
    name: ColumnSpan,
    status: ColumnSpan,
    quality: ColumnSpan,
    duration: ColumnSpan,
    segments: ColumnSpan,
    reused: ColumnSpan,
    size: ColumnSpan,
}

impl Columns {
    fn new(width: f32) -> Self {
        let mut right = width - Space::SM - Layout::SCROLLBAR_WIDTH;
        let mut take = |size| {
            let span = ColumnSpan {
                left: right - size,
                right,
            };
            right = span.left - Space::S;
            span
        };
        let size = take(Layout::MAP_METRIC_WIDTH);
        let reused = take(Layout::MAP_COUNT_WIDTH);
        let segments = if width >= Layout::STACKED_LAYOUT_MAX_WIDTH {
            take(Layout::HLS_PROGRESS_WIDTH)
        } else {
            take(Layout::TIMING_VALUE_WIDTH)
        };
        let duration = take(Layout::MAP_COUNT_WIDTH);
        let quality = take(Layout::MAP_COUNT_WIDTH);
        let status = take(Layout::BULK_PROGRESS_WIDTH);
        let name = ColumnSpan {
            left: Space::SM,
            right,
        };
        Self {
            name,
            status,
            quality,
            duration,
            segments,
            reused,
            size,
        }
    }

    fn paint_row(
        &self,
        ui: &egui::Ui,
        response: egui::Response,
        job: &Job,
        chosen: bool,
        lang: Language,
    ) {
        let row = response.rect;
        let percent = progress_hint(job);
        response.widget_info(|| {
            let status = super::status(job, lang);
            let label = match (&job.file_format, &percent) {
                (Some(format), _) => format!(
                    "{format} {} {status} {}",
                    job.name,
                    ByteSize::new(job.bytes)
                ),
                (None, Some(value)) => format!("{} {status} {value}", job.name),
                (None, None) => format!("{} {status}", job.name),
            };
            egui::WidgetInfo::selected(egui::Role::ListBoxOption, true, chosen, label)
        });
        table_rows::paint_row_background(ui, row, &response, chosen);
        let elided = self.job(ui, row, job, lang);
        if let Some(pos) = response.hover_pos() {
            if let Some(hint) = percent
                && table_rows::cell_clip(row, self.segments).contains(pos)
            {
                response.on_hover_text(hint);
            } else if elided && table_rows::cell_clip(row, self.name).contains(pos) {
                response.on_hover_text(&job.name);
            }
        }
    }

    fn header(&self, ui: &egui::Ui, rect: egui::Rect, lang: Language) {
        let style = CellStyle {
            font: fonts::column_header(),
            color: Palette::of(ui).secondary,
        };
        table_rows::paint_left(ui, rect, self.name, lang.downloads().file, &style);
        table_rows::paint_left(ui, rect, self.status, lang.shared().status, &style);
        for (column, label) in [
            (self.quality, lang.hls().col_quality),
            (self.duration, lang.hls().col_duration),
            (self.segments, lang.hls().segments),
            (self.reused, lang.downloads().reused),
            (self.size, lang.requests().col_size),
        ] {
            table_rows::paint_right(ui, rect, column, label, &style);
        }
    }

    fn job(&self, ui: &egui::Ui, rect: egui::Rect, job: &Job, lang: Language) -> bool {
        let palette = Palette::of(ui);
        let data = CellStyle {
            font: fonts::data(),
            color: palette.text,
        };
        let status = CellStyle {
            font: fonts::control(),
            color: if super::is_failure(job.status) {
                palette.error
            } else {
                palette.text
            },
        };
        let format = match (&job.file_format, job.hls) {
            (Some(format), _) => format.as_str(),
            (None, true) => "HLS",
            (None, false) => "DASH",
        };
        let name = if job.live && job.file_format.is_none() {
            format!("{format} · {} · {}", lang.downloads().live, job.name)
        } else {
            format!("{format} · {}", job.name)
        };
        let elided = table_rows::paint_left(ui, rect, self.name, &name, &data);
        table_rows::paint_left(ui, rect, self.status, super::status(job, lang), &status);
        table_rows::paint_right(
            ui,
            rect,
            self.size,
            &ByteSize::new(job.bytes).to_string(),
            &data,
        );
        if job.file_format.is_some() {
            for column in [self.quality, self.duration, self.segments, self.reused] {
                table_rows::paint_right(ui, rect, column, lang.shared().not_observed, &data);
            }
            return elided;
        }
        let progress = if job.total == 0 {
            job.completed.to_string()
        } else {
            format!("{}/{}", job.completed, job.total)
        };
        let unknown = || lang.shared().not_observed.to_owned();
        for (column, value) in [
            (
                self.quality,
                job.quality
                    .map_or_else(unknown, |height| format!("{height}p")),
            ),
            (
                self.duration,
                job.duration_secs
                    .map_or_else(unknown, |s| duration_label(s.saturating_mul(1000))),
            ),
            (self.segments, progress),
            (self.reused, job.reused.to_string()),
        ] {
            table_rows::paint_right(ui, rect, column, &value, &data);
        }
        elided
    }
}
