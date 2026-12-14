//! Draws prepared body text and trees and manages widget selection and scrolling.

mod autoscroll;
mod gutter;
mod layout;
mod loader;
mod view_cache;
pub(in crate::detail) mod virtual_text;

#[cfg(test)]
mod tests;

use std::sync::Arc;

use eframe::egui::{self, Galley, text::LayoutJob};
use http_inspector_app::content::format::{BodyFormat, Notice, NoticeLevel, ViewMode};
use http_inspector_app::exchange::BodySide;

#[cfg(test)]
use crate::detail::body_cache::BodySource;
use crate::detail::body_matches::Hit;
use crate::detail::tree_view::TreeView;
use crate::i18n::Language;
use crate::style::theme::{self, Palette, SyntaxPalette};
use crate::style::tokens::{Layout, TypeScale};

pub(super) use loader::ExchangeBody;
pub(crate) use view_cache::BodyViewCache;
use view_cache::{Content, RenderStyle, RowsView};
use virtual_text::{RowPaint, VirtualText};

impl BodyViewCache {
    /// Prepares and draws the body of `source`, as [`Self::prepare`] and
    /// [`Self::render`] do one after the other.
    #[cfg(test)]
    pub(super) fn show(
        &mut self,
        ui: &mut egui::Ui,
        source: &BodySource<'_>,
        mode: ViewMode,
        lang: Language,
    ) -> Option<String> {
        let _ = self.prepare(ui, source, mode, lang);
        self.render(ui, source.side, mode, lang)
    }

    /// Builds the view of `source` again when its bytes, mode, search, or
    /// style changed, and returns the format it was read as, if any.
    #[cfg(test)]
    pub(super) fn prepare(
        &mut self,
        ui: &egui::Ui,
        source: &BodySource<'_>,
        mode: ViewMode,
        lang: Language,
    ) -> Option<BodyFormat> {
        let style = RenderStyle::of(ui, lang);
        let side = self.side(source.side);
        if side.update(ui.ctx(), source, mode, &style) {
            reset_text_selection(ui, source.side);
        }
        shown_format(side.shown.as_ref())
    }

    /// Prepares one exchange body for display, loading full stored or encoded
    /// bodies on a background thread and returning the settled format, if any.
    pub(super) fn prepare_exchange(
        &mut self,
        ui: &egui::Ui,
        body: &ExchangeBody<'_>,
        mode: ViewMode,
        lang: Language,
    ) -> Option<BodyFormat> {
        let style = RenderStyle::of(ui, lang);
        let side = self.side(body.side);
        if side.update_exchange(ui.ctx(), body, mode, &style) {
            reset_text_selection(ui, body.side);
        }
        shown_format(side.shown.as_ref())
    }

    /// Releases cached state and cancels any pending load for `side`.
    pub(super) fn clear_side(&mut self, side: BodySide) {
        self.side(side).clear();
    }

    /// Draws the view prepared for `side`. Returns text the user chose to copy.
    pub(super) fn render(
        &mut self,
        ui: &mut egui::Ui,
        side: BodySide,
        _mode: ViewMode,
        lang: Language,
    ) -> Option<String> {
        let style = RenderStyle::of(ui, lang);
        let view = self.side(side);
        let pane = Pane {
            side,
            record: view.record,
            opened: view.drawn_record.replace(view.record) != Some(view.record),
        };
        render(
            ui,
            view.shown.as_mut(),
            view.is_loading,
            pane,
            &style,
            view.tree.as_mut(),
        )
    }
}

const fn shown_format(content: Option<&Content>) -> Option<BodyFormat> {
    match content {
        Some(Content::Tree { format, .. } | Content::Ready { format, .. }) => Some(*format),
        Some(Content::Rows(rows)) => Some(rows.format),
        Some(Content::Unavailable(_)) | None => None,
    }
}

/// One side's body pane and the record it shows.
///
/// Scroll positions are kept per pane: another record or the other side
/// opens at the top, while a mode or language switch of the same body keeps
/// its position.
#[derive(Clone, Copy)]
struct Pane {
    side: BodySide,
    record: u64,
    /// This frame is the first to draw `record` since another was drawn.
    opened: bool,
}

impl Pane {
    /// Salt of the pane's scroll area, distinct for each record and side.
    const fn scroll_id(self, kind: &'static str) -> (&'static str, BodySide, u64) {
        (kind, self.side, self.record)
    }

    /// A row scroll area for this pane, at the top when the record was just
    /// opened, even if it was scrolled when last shown.
    fn rows_area(self) -> egui::ScrollArea {
        let area = egui::ScrollArea::both()
            .id_salt(self.scroll_id("body-lines"))
            .max_height(Layout::BODY_LINE_VIEW_HEIGHT)
            .auto_shrink([false, true]);
        if self.opened {
            area.scroll_offset(egui::Vec2::ZERO)
        } else {
            area
        }
    }
}

fn render(
    ui: &mut egui::Ui,
    content: Option<&mut Content>,
    loading: bool,
    pane: Pane,
    style: &RenderStyle,
    tree: Option<&mut TreeView>,
) -> Option<String> {
    let lang = style.language;
    let side = pane.side;
    let Some(content) = content else {
        if loading {
            padded(ui, |ui| {
                ui.weak(lang.detail().body_loading);
            });
        }
        return None;
    };
    let (notices, job, lines, matches, galley) = match content {
        Content::Unavailable(message) => {
            padded(ui, |ui| {
                if loading {
                    ui.weak(lang.detail().body_loading);
                }
                ui.colored_label(Palette::of(ui).warning, message.as_str());
            });
            return None;
        }
        Content::Tree { notices, .. } => {
            render_notices(ui, loading, notices, lang);
            return ui
                .push_id(pane.scroll_id("body-tree"), |ui| {
                    tree.and_then(|view| view.show(ui, style.theme, &style.font, lang))
                })
                .inner;
        }
        Content::Ready {
            notices,
            job,
            lines,
            matches,
            galley,
            ..
        } => (&*notices, job, lines, matches, galley),
        Content::Rows(rows) => {
            render_notices(ui, loading, &rows.notices, lang);
            render_rows(ui, rows, pane, style);
            return None;
        }
    };
    render_notices(ui, loading, notices, lang);
    let scroll = matches.as_mut().and_then(|marked| {
        if padded(ui, |ui| marked.matches.controls(ui, lang)) {
            (*job, *lines) = marked.matches.mark(&marked.job, marked.lines.as_deref());
            *galley = None;
        }
        marked.matches.take_scroll()
    });
    if let Some(lines) = lines {
        render_numbered_lines(ui, lines, pane, scroll.map(|hit| hit.line));
        return None;
    }
    render_inline(ui, job, galley, side, lang, scroll.as_ref());
    None
}

/// Draws a small body as one read-only text edit beside a line number
/// gutter, laying it out again only when the wrap width changes.
fn render_inline(
    ui: &mut egui::Ui,
    job: &LayoutJob,
    galley: &mut Option<(u32, Arc<Galley>)>,
    side: BodySide,
    lang: Language,
    scroll: Option<&Hit>,
) {
    let mut text = job.text.as_str();
    let mut layouter = |ui: &egui::Ui, _: &dyn egui::TextBuffer, wrap_width: f32| {
        let width = wrap_width.to_bits();
        match galley {
            Some((cached, galley)) if *cached == width => Arc::clone(galley),
            _ => {
                let laid_out = layout::wrapped_galley(job, wrap_width, |wrapped| {
                    ui.ctx().fonts_mut(|fonts| fonts.layout_job(wrapped))
                });
                *galley = Some((width, Arc::clone(&laid_out)));
                laid_out
            }
        }
    };
    let id = body_text_id(ui, side);
    let lines_in_text = job.text.lines().count().max(1);
    let output = gutter::beside_text(ui, lines_in_text, |ui| {
        egui::TextEdit::multiline(&mut text)
            .id(id)
            .font(egui::TextStyle::Monospace)
            .frame(egui::Frame::NONE)
            .desired_rows(1)
            .desired_width(f32::INFINITY)
            .layouter(&mut layouter)
            .show(ui)
    });
    // Screen readers and the AT-SPI driver read the text from this node;
    // nothing visible inside the pane names it.
    egui::Response::clone(&output.response).accessible_name(side_title(side, lang));
    autoscroll::follow_drag(
        ui,
        ui.clip_rect(),
        output.response.dragged(),
        egui::Vec2b::new(false, true),
        output.response.rect,
    );
    if let Some(hit) = scroll {
        scroll_to_hit(ui, &output, &job.text, hit);
    }
}

/// "Request body" or "Response body": the pane header, and the accessible
/// name of the text inside it.
pub(crate) const fn side_title(side: BodySide, lang: Language) -> &'static str {
    match side {
        BodySide::Request => lang.detail().request_body,
        BodySide::Response => lang.detail().response_body,
    }
}

/// Runs `add` inside the padding of a one-line pane row.
fn padded<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    egui::Frame::new()
        .inner_margin(Layout::PANE_ROW_MARGIN)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner
}

/// Persistent widget id for one side's non-numbered read-only body text view.
fn body_text_id(ui: &egui::Ui, side: BodySide) -> egui::Id {
    ui.make_persistent_id(("body-text", side))
}

/// Clears cached selection state and focus for `side` so switching records or
/// view modes never carries stale cursor offsets into different text.
fn reset_text_selection(ui: &egui::Ui, side: BodySide) {
    let id = body_text_id(ui, side);
    ui.ctx().data_mut(|data| {
        data.remove::<egui::text_edit::TextEditState>(id);
    });
    ui.memory_mut(|memory| {
        if memory.has_focus(id) {
            memory.surrender_focus(id);
        }
    });
}

/// Scrolls the enclosing scroll area so the match `hit` in `text` is in view.
fn scroll_to_hit(ui: &egui::Ui, output: &egui::text_edit::TextEditOutput, text: &str, hit: &Hit) {
    let characters = text
        .get(..hit.range.start)
        .map_or(0, |prefix| prefix.chars().count());
    let rect = output
        .galley
        .pos_from_cursor(egui::text::CCursor::new(characters))
        .translate(output.galley_pos.to_vec2());
    ui.scroll_to_rect(rect, Some(egui::Align::Center));
}

/// Each notice of the view, in order: loading indicator, why the view ends
/// early, how the body was decoded, or why another view was shown instead.
fn render_notices(ui: &mut egui::Ui, loading: bool, notices: &[Notice], lang: Language) {
    if !loading && notices.is_empty() {
        return;
    }
    padded(ui, |ui| {
        if loading {
            ui.weak(lang.detail().body_loading);
        }
        for notice in notices {
            match notice.level {
                NoticeLevel::Info => {
                    ui.weak(notice.text.as_str());
                }
                NoticeLevel::Warning => {
                    ui.colored_label(Palette::of(ui).warning, notice.text.as_str());
                }
            }
        }
    });
}

/// Vertical scroll offset that centers row `row` in a row view.
fn centered_row_offset(ui: &egui::Ui, row: usize) -> f32 {
    // `show_rows` places rows `row_height` plus item spacing apart.
    let spacing = ui.spacing().item_spacing.y;
    #[expect(
        clippy::cast_precision_loss,
        reason = "row offsets past f32 precision are off by under a row"
    )]
    let top = row as f32 * (TypeScale::DATA_LINE_HEIGHT + spacing);
    (top - Layout::BODY_LINE_VIEW_HEIGHT / 2.0).max(0.0)
}

/// Draws a large body with a line number gutter, laying out only the visual
/// rows scrolled into view. A wrapped long line numbers its first row only;
/// rows scroll sideways instead of wrapping to the pane.
fn render_rows(ui: &mut egui::Ui, view: &mut RowsView, pane: Pane, style: &RenderStyle) {
    let lang = style.language;
    let scroll_to = view.matches.as_mut().and_then(|matches| {
        let _ = padded(ui, |ui| matches.controls(ui, lang));
        matches.take_scroll().map(|hit| hit.line)
    });
    let mut area = pane.rows_area();
    if let Some(row) = scroll_to {
        area = area.vertical_scroll_offset(centered_row_offset(ui, row));
    }
    let gutter_width = gutter::width(ui, view.text.source_lines());
    let text = Arc::clone(&view.text);
    // Screen readers and the AT-SPI driver find the body by this name, as
    // they do the text edit of a small body; the rows inside are its text.
    let named = egui::UiBuilder::new()
        .accessibility_label(side_title(pane.side, lang))
        .accessibility_role(egui::accesskit::Role::Document);
    ui.scope_builder(named, |ui| {
        render_visible_rows(ui, area, view, &text, style, gutter_width);
    });
}

/// Draws the rows of `text` that `area` scrolls into view.
fn render_visible_rows(
    ui: &mut egui::Ui,
    area: egui::ScrollArea,
    view: &mut RowsView,
    text: &VirtualText,
    style: &RenderStyle,
    gutter_width: f32,
) {
    let row_height = TypeScale::DATA_LINE_HEIGHT;
    let text_color = theme::text_in_theme(ui.ctx(), style.theme);
    let palette = SyntaxPalette::for_theme(style.theme);
    area.show_rows(ui, row_height, text.row_count(), |ui, rows| {
        let first_row = rows.start;
        #[cfg(test)]
        {
            view.laid_out_rows = rows.clone();
        }
        let top = ui.cursor().top();
        let mut bottom = top;
        let mut dragging_text = false;
        for index in rows {
            let mut job = text.row_layout_job(
                index,
                &mut RowPaint {
                    ctx: ui.ctx(),
                    palette: &palette,
                    text_color,
                    font_id: &style.font,
                    prefix_widths: &mut view.prefix_widths,
                },
            );
            if let Some(matches) = &view.matches {
                matches.mark_line(&mut job, index);
            }
            let row = text.row(index);
            let row_size = egui::vec2(ui.available_width(), row_height);
            let layout = egui::Layout::left_to_right(egui::Align::Min);
            let drawn = ui.allocate_ui_with_layout(row_size, layout, |ui| {
                if row.is_continuation() {
                    gutter::blank(ui, gutter_width, row_height);
                } else {
                    gutter::number(ui, row.source_line(), gutter_width, row_height);
                }
                dragging_text |= ui
                    .add(egui::Label::new(job).wrap_mode(egui::TextWrapMode::Extend))
                    .dragged();
            });
            bottom = drawn.response.rect.bottom();
        }
        gutter::paint_edge(
            ui,
            ui.max_rect().left() + gutter_width,
            egui::Rangef::new(top, bottom),
        );
        follow_rows_drag(ui, first_row, text.row_count(), row_height, dragging_text);
    });
}

/// Draws `lines` with a line number gutter, laying out only the rows that
/// are scrolled into view. Long lines scroll sideways instead of wrapping so
/// each row is one source line.
fn render_numbered_lines(
    ui: &mut egui::Ui,
    lines: &[LayoutJob],
    pane: Pane,
    scroll_to: Option<usize>,
) -> egui::scroll_area::ScrollAreaOutput<()> {
    let row_height = TypeScale::DATA_LINE_HEIGHT;
    let mut area = pane.rows_area();
    if let Some(line) = scroll_to {
        area = area.vertical_scroll_offset(centered_row_offset(ui, line));
    }
    let gutter_width = gutter::width(ui, lines.len());
    area.show_rows(ui, row_height, lines.len(), |ui, rows| {
        let first_row = rows.start;
        let top = ui.cursor().top();
        let mut bottom = top;
        let mut dragging_text = false;
        for number in rows {
            let Some(line) = lines.get(number) else {
                break;
            };
            // `horizontal` would pad rows to the button height and break
            // the fixed row height `show_rows` relies on.
            let row_size = egui::vec2(ui.available_width(), row_height);
            let layout = egui::Layout::left_to_right(egui::Align::Min);
            let row = ui.allocate_ui_with_layout(row_size, layout, |ui| {
                gutter::number(ui, number + 1, gutter_width, row_height);
                dragging_text |= ui
                    .add(egui::Label::new(line.clone()).wrap_mode(egui::TextWrapMode::Extend))
                    .dragged();
            });
            bottom = row.response.rect.bottom();
        }
        gutter::paint_edge(
            ui,
            ui.max_rect().left() + gutter_width,
            egui::Rangef::new(top, bottom),
        );
        follow_rows_drag(ui, first_row, lines.len(), row_height, dragging_text);
    })
}

#[expect(
    clippy::cast_precision_loss,
    reason = "row offsets beyond f32 precision differ by less than one row"
)]
fn follow_rows_drag(
    ui: &egui::Ui,
    first_row: usize,
    total_rows: usize,
    row_height: f32,
    dragging: bool,
) {
    let viewport = ui.clip_rect();
    let row_stride = row_height + ui.spacing().item_spacing.y;
    let content_top = (first_row as f32).mul_add(-row_stride, ui.max_rect().top());
    let content_bottom =
        (total_rows as f32).mul_add(row_stride, content_top) - ui.spacing().item_spacing.y;
    let content = egui::Rect::from_min_max(
        egui::pos2(ui.min_rect().left(), content_top),
        egui::pos2(ui.min_rect().right(), content_bottom),
    );
    autoscroll::follow_drag(ui, viewport, dragging, egui::Vec2b::TRUE, content);
}
