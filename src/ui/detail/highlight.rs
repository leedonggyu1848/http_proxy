//! Theme colors for [`TokenKind`]s and conversion of [`Styled`] text into an
//! egui [`LayoutJob`].

use crate::ui::style::theme::SyntaxPalette;
use crate::ui::style::tokens::TypeScale;
use eframe::egui::{self, Color32, FontId, TextFormat, text::LayoutJob};
use http_inspector_app::content::format::{LineIndent, Styled, TokenKind};
use std::collections::HashMap;

/// Caches measured logical widths of alignment prefixes for one layout build.
struct PrefixWidths<'a> {
    ctx: &'a egui::Context,
    font: &'a FontId,
    cache: HashMap<&'a str, f32>,
}

impl<'a> PrefixWidths<'a> {
    fn new(ctx: &'a egui::Context, font: &'a FontId) -> Self {
        Self {
            ctx,
            font,
            cache: HashMap::new(),
        }
    }

    fn width(&mut self, prefix: &'a str) -> f32 {
        if prefix.is_empty() {
            return 0.0;
        }
        if let Some(&cached) = self.cache.get(prefix) {
            return cached;
        }
        let measured = self.ctx.fonts_mut(|fonts| {
            let galley =
                fonts.layout_no_wrap(prefix.to_owned(), self.font.clone(), Color32::TRANSPARENT);
            galley
                .pos_from_cursor(egui::text::CCursor::new(prefix.chars().count()))
                .min
                .x
        });
        self.cache.insert(prefix, measured);
        measured
    }
}

/// Builds the highlighted layout once; callers cache it per selection.
/// Visual-only continuation indents on `styled` become section `leading_space`
/// so [`LayoutJob::text`] stays free of display padding.
pub(super) fn layout_job(
    ctx: &egui::Context,
    styled: &Styled,
    palette: &SyntaxPalette,
    text_color: Color32,
    font_id: &FontId,
) -> LayoutJob {
    let mut job = LayoutJob::default();
    let indents = styled.indents();
    let mut widths = PrefixWidths::new(ctx, font_id);
    let mut indent_index = 0;
    let full = styled.text();
    for (range, kind) in styled.span_ranges() {
        let format = TextFormat {
            font_id: font_id.clone(),
            color: palette.color(kind, text_color),
            italics: kind == TokenKind::Comment,
            line_height: Some(TypeScale::DATA_LINE_HEIGHT),
            ..TextFormat::default()
        };
        let mut cursor = range.start;
        while let Some(indent) = indents.get(indent_index) {
            if indent.offset < cursor {
                indent_index += 1;
                continue;
            }
            if indent.offset >= range.end {
                break;
            }
            if indent.offset > cursor
                && let Some(piece) = full.get(cursor..indent.offset)
            {
                job.append(piece, 0.0, format.clone());
                cursor = indent.offset;
            }
            let leading = widths.width(&indent.align_to);
            indent_index += 1;
            let next_stop = indents
                .get(indent_index)
                .map_or(range.end, |next| next.offset.min(range.end));
            if let Some(piece) = full.get(cursor..next_stop) {
                job.append(piece, leading, format.clone());
            }
            cursor = next_stop;
        }
        if cursor < range.end
            && let Some(piece) = full.get(cursor..range.end)
        {
            job.append(piece, 0.0, format);
        }
    }
    job
}

/// Builds one layout per line of `styled`, without the line ends, so a
/// view can lay out and draw only the visible lines while preserving visual
/// continuation indentation.
pub(super) fn line_jobs(
    ctx: &egui::Context,
    styled: &Styled,
    palette: &SyntaxPalette,
    text_color: Color32,
    font_id: &FontId,
) -> Vec<LayoutJob> {
    let mut lines = vec![LayoutJob::default()];
    let indents = styled.indents();
    let mut widths = PrefixWidths::new(ctx, font_id);
    let mut indent_index = 0;
    let mut pending_indent = 0.0_f32;
    let full = styled.text();
    for (range, kind) in styled.span_ranges() {
        let Some(piece) = full.get(range.clone()) else {
            continue;
        };
        let format = TextFormat {
            font_id: font_id.clone(),
            color: palette.color(kind, text_color),
            italics: kind == TokenKind::Comment,
            line_height: Some(TypeScale::DATA_LINE_HEIGHT),
            ..TextFormat::default()
        };
        let mut pos = range.start;
        for (index, part) in piece.split('\n').enumerate() {
            if index > 0 {
                lines.push(LayoutJob::default());
                pending_indent = indent_at(indents, &mut indent_index, pos, &mut widths);
            }
            let clean = part.strip_suffix('\r').unwrap_or(part);
            if let Some(line) = lines.last_mut()
                && !clean.is_empty()
            {
                let leading = std::mem::take(&mut pending_indent);
                line.append(clean, leading, format.clone());
            }
            pos = pos.saturating_add(part.len()).saturating_add(1);
        }
    }
    lines
}

fn indent_at<'a>(
    indents: &'a [LineIndent],
    indent_index: &mut usize,
    offset: usize,
    widths: &mut PrefixWidths<'a>,
) -> f32 {
    while let Some(indent) = indents.get(*indent_index) {
        match indent.offset.cmp(&offset) {
            std::cmp::Ordering::Less => *indent_index += 1,
            std::cmp::Ordering::Equal => {
                *indent_index += 1;
                return widths.width(&indent.align_to);
            }
            std::cmp::Ordering::Greater => break,
        }
    }
    0.0
}

#[cfg(test)]
mod tests;
