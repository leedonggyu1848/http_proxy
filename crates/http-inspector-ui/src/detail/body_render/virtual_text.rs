//! Compact visual-row index and lazy visible-row layout for large or
//! line-numbered text bodies.
//!
//! Built off the UI thread from [`Styled`], a [`VirtualText`] stores one 8-byte
//! [`VisualRow`] per visual line and builds [`LayoutJob`]s only for the rows
//! currently scrolled into view. Very long logical lines (such as multi-megabyte
//! minified JSON or HTML) are broken into continuation rows of at most
//! [`MAX_VISUAL_ROW_BYTES`] bytes at UTF-8 character boundaries so no single row
//! can stall frame layout.

use std::collections::HashMap;
use std::ops::Range;

use eframe::egui::{self, Color32, FontId, TextFormat, text::LayoutJob};
use http_inspector_app::content::format::{LineIndent, Styled, TokenKind};

use crate::style::theme::SyntaxPalette;
use crate::style::tokens::TypeScale;

/// Maximum byte length of a single visual row before a long logical line is
/// split into continuation rows.
///
/// 512 bytes keeps normal source lines unbroken while bounding worst-case
/// per-row glyph shaping (~28 visible rows * <= 512 bytes) on multi-megabyte
/// minified payloads to well under a millisecond per frame.
pub(in crate::detail) const MAX_VISUAL_ROW_BYTES: usize = 512;

/// Bodies larger than this many bytes switch from the inline `TextEdit` to the
/// virtualized row renderer.
pub(in crate::detail) const VIRTUALIZE_THRESHOLD_BYTES: usize = 16 * 1024;

/// Bodies with more logical lines than this switch from the inline `TextEdit`
/// to the virtualized row renderer.
pub(in crate::detail) const VIRTUALIZE_THRESHOLD_LINES: usize = 256;

/// Backward search window (in bytes) when looking for a clean visual-wrap break
/// character near the end of a long logical line chunk.
const SOFT_WRAP_LOOKBACK_BYTES: usize = 64;

const CONTINUATION_BIT: u32 = 1 << 31;
const LINE_NUMBER_MASK: u32 = !CONTINUATION_BIT;

/// Compact 8-byte descriptor for one visual row inside [`VirtualText`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::detail) struct VisualRow {
    /// Start byte offset in `styled.text()`.
    start: u32,
    /// Bit 31 is set when this row is a wrapped continuation of the previous
    /// visual row; the lower 31 bits hold the 1-based logical line number.
    line_and_flags: u32,
}

impl VisualRow {
    fn new(start: usize, source_line: usize, continuation: bool) -> Self {
        let start = u32::try_from(start).unwrap_or(u32::MAX);
        let line = u32::try_from(source_line).unwrap_or(LINE_NUMBER_MASK) & LINE_NUMBER_MASK;
        let line_and_flags = if continuation {
            line | CONTINUATION_BIT
        } else {
            line
        };
        Self {
            start,
            line_and_flags,
        }
    }

    pub(in crate::detail) const fn start(self) -> usize {
        self.start as usize
    }

    pub(in crate::detail) const fn source_line(self) -> usize {
        (self.line_and_flags & LINE_NUMBER_MASK) as usize
    }

    pub(in crate::detail) const fn is_continuation(self) -> bool {
        (self.line_and_flags & CONTINUATION_BIT) != 0
    }
}

/// What a row is drawn with: the theme's syntax colors and text color, the
/// monospace font, and the measured widths of continuation indent prefixes.
pub(in crate::detail) struct RowPaint<'a> {
    pub(in crate::detail) ctx: &'a egui::Context,
    pub(in crate::detail) palette: &'a SyntaxPalette,
    pub(in crate::detail) text_color: Color32,
    pub(in crate::detail) font_id: &'a FontId,
    pub(in crate::detail) prefix_widths: &'a mut HashMap<String, f32>,
}

/// Prepared body text paired with a background-built visual-row index when the
/// body should render through the virtualized line viewer.
#[derive(Debug)]
pub(in crate::detail) struct VirtualText {
    styled: Styled,
    /// Non-empty when this body renders through the virtualized row viewer.
    rows: Vec<VisualRow>,
    /// Total number of logical source lines (for gutter width calculation).
    source_lines: usize,
    /// Copied syntax spans when `styled` carries syntax highlighting (> 1 span),
    /// allowing O(log S) span lookup per visible row. Empty for plain/raw text.
    spans: Vec<(Range<usize>, TokenKind)>,
}

impl VirtualText {
    /// Builds a [`VirtualText`] from `styled`.
    ///
    /// When `styled` exceeds the byte, line, or single-line length thresholds,
    /// computes the visual-row index and span table immediately (intended to
    /// run on the background loader thread). Smaller bodies stay inline
    /// without allocating a row table.
    pub(in crate::detail) fn build(styled: Styled) -> Self {
        let text = styled.text();
        let needs_virtual =
            text.len() > VIRTUALIZE_THRESHOLD_BYTES || exceeds_inline_line_limits(text);
        if !needs_virtual {
            return Self {
                styled,
                rows: Vec::new(),
                source_lines: 0,
                spans: Vec::new(),
            };
        }
        Self::indexed(styled)
    }

    /// Builds the visual-row index and span table for `styled` regardless of
    /// its size.
    fn indexed(styled: Styled) -> Self {
        let (rows, source_lines) = index_visual_rows(styled.text(), MAX_VISUAL_ROW_BYTES);
        let spans = collect_multi_spans(&styled);
        Self {
            styled,
            rows,
            source_lines,
            spans,
        }
    }

    pub(in crate::detail) const fn styled(&self) -> &Styled {
        &self.styled
    }

    #[cfg(test)]
    pub(in crate::detail) fn text(&self) -> &str {
        self.styled.text()
    }

    pub(in crate::detail) const fn is_virtual(&self) -> bool {
        !self.rows.is_empty()
    }

    pub(in crate::detail) const fn row_count(&self) -> usize {
        self.rows.len()
    }

    pub(in crate::detail) const fn source_lines(&self) -> usize {
        self.source_lines
    }

    pub(in crate::detail) fn row(&self, index: usize) -> VisualRow {
        self.rows
            .get(index)
            .copied()
            .unwrap_or_else(|| VisualRow::new(0, 1, false))
    }

    /// Byte range inside [`Self::text`] displayed on visual row `index`
    /// (excluding the terminating `\r`/`\n` of a logical line).
    pub(in crate::detail) fn row_byte_range(&self, index: usize) -> Range<usize> {
        let Some(&row) = self.rows.get(index) else {
            return 0..0;
        };
        let text = self.styled.text();
        let start = row.start().min(text.len());
        let next = self.rows.get(index + 1).copied();
        let raw_end = next.map_or(text.len(), |n| n.start().min(text.len()));
        if raw_end <= start {
            return start..start;
        }
        if next.is_some_and(VisualRow::is_continuation) {
            return start..raw_end;
        }
        let mut end = raw_end;
        let bytes = text.as_bytes();
        if next.is_some() && bytes.get(end - 1) == Some(&b'\n') {
            end -= 1;
        }
        if end > start && bytes.get(end - 1) == Some(&b'\r') {
            end -= 1;
        }
        start..end
    }

    /// Slice of [`Self::text`] displayed on visual row `index`.
    pub(in crate::detail) fn row_text(&self, index: usize) -> &str {
        let range = self.row_byte_range(index);
        self.styled.text().get(range).unwrap_or_default()
    }

    /// Builds a single highlighted [`LayoutJob`] for visible visual row `index`.
    pub(in crate::detail) fn row_layout_job(
        &self,
        index: usize,
        paint: &mut RowPaint<'_>,
    ) -> LayoutJob {
        let range = self.row_byte_range(index);
        if range.is_empty() {
            return LayoutJob::default();
        }
        let text = self.styled.text();
        let Some(slice) = text.get(range.clone()) else {
            return LayoutJob::default();
        };
        let row = self.row(index);
        let mut leading = if row.is_continuation() {
            0.0
        } else {
            indent_width(
                self.styled.indents(),
                range.start,
                paint.ctx,
                paint.font_id,
                paint.prefix_widths,
            )
        };

        let mut job = LayoutJob::default();
        if self.spans.is_empty() {
            let kind = self
                .styled
                .span_ranges()
                .next()
                .map_or(TokenKind::Text, |(_, kind)| kind);
            job.append(slice, leading, text_format(paint, kind));
            return job;
        }

        let first_span = self
            .spans
            .partition_point(|(span, _)| span.end <= range.start);
        for (span, kind) in self.spans.get(first_span..).unwrap_or_default() {
            if span.start >= range.end {
                break;
            }
            let from = span.start.max(range.start);
            let to = span.end.min(range.end);
            if from < to
                && let Some(piece) = text.get(from..to)
            {
                let indent = std::mem::take(&mut leading);
                job.append(piece, indent, text_format(paint, *kind));
            }
        }
        job
    }
}

fn text_format(paint: &RowPaint<'_>, kind: TokenKind) -> TextFormat {
    TextFormat {
        font_id: paint.font_id.clone(),
        color: paint.palette.color(kind, paint.text_color),
        italics: kind == TokenKind::Comment,
        line_height: Some(TypeScale::DATA_LINE_HEIGHT),
        ..TextFormat::default()
    }
}

fn indent_width(
    indents: &[LineIndent],
    offset: usize,
    ctx: &egui::Context,
    font_id: &FontId,
    cache: &mut HashMap<String, f32>,
) -> f32 {
    let Ok(idx) = indents.binary_search_by_key(&offset, |indent| indent.offset) else {
        return 0.0;
    };
    let Some(prefix) = indents.get(idx).map(|indent| indent.align_to.as_str()) else {
        return 0.0;
    };
    if prefix.is_empty() {
        return 0.0;
    }
    if let Some(&width) = cache.get(prefix) {
        return width;
    }
    let measured = ctx.fonts_mut(|fonts| {
        let galley = fonts.layout_no_wrap(prefix.to_owned(), font_id.clone(), Color32::TRANSPARENT);
        galley
            .pos_from_cursor(egui::text::CCursor::new(prefix.chars().count()))
            .min
            .x
    });
    cache.insert(prefix.to_owned(), measured);
    measured
}

fn collect_multi_spans(styled: &Styled) -> Vec<(Range<usize>, TokenKind)> {
    let mut iter = styled.span_ranges();
    let Some(first) = iter.next() else {
        return Vec::new();
    };
    let Some(second) = iter.next() else {
        // Single uniform span (e.g. Raw / plain text): avoid allocating a span table.
        return Vec::new();
    };
    let mut spans = Vec::with_capacity(2 + iter.size_hint().0);
    spans.push(first);
    spans.push(second);
    spans.extend(iter);
    spans
}

/// Checks quickly whether a small (`<= VIRTUALIZE_THRESHOLD_BYTES`) text still
/// needs virtualization because it has too many lines or a single line longer
/// than [`MAX_VISUAL_ROW_BYTES`].
fn exceeds_inline_line_limits(text: &str) -> bool {
    let bytes = text.as_bytes();
    let mut lines = 1_usize;
    let mut line_start = 0_usize;
    for (idx, &byte) in bytes.iter().enumerate() {
        if byte == b'\n' {
            let line_len = idx - line_start;
            if line_len > MAX_VISUAL_ROW_BYTES {
                return true;
            }
            lines += 1;
            if lines > VIRTUALIZE_THRESHOLD_LINES {
                return true;
            }
            line_start = idx + 1;
        }
    }
    bytes.len().saturating_sub(line_start) > MAX_VISUAL_ROW_BYTES
}

/// Splits `text` into [`VisualRow`]s in a single linear pass, breaking any
/// logical line longer than `max_row_bytes` at UTF-8 character boundaries.
pub(in crate::detail) fn index_visual_rows(
    text: &str,
    max_row_bytes: usize,
) -> (Vec<VisualRow>, usize) {
    let bytes = text.as_bytes();
    let estimated_rows = (bytes.len() / 64).clamp(1, 2_500_000);
    let mut rows = Vec::with_capacity(estimated_rows);
    let mut source_line = 0_usize;
    let mut cursor = 0_usize;

    loop {
        source_line += 1;
        let line_end = bytes
            .get(cursor..)
            .and_then(|rest| rest.iter().position(|&b| b == b'\n'))
            .map_or(bytes.len(), |rel| cursor + rel);
        let content_end = if line_end > cursor && bytes.get(line_end - 1) == Some(&b'\r') {
            line_end - 1
        } else {
            line_end
        };

        if content_end - cursor <= max_row_bytes {
            rows.push(VisualRow::new(cursor, source_line, false));
        } else {
            let mut pos = cursor;
            let mut continuation = false;
            while pos < content_end {
                rows.push(VisualRow::new(pos, source_line, continuation));
                continuation = true;
                if content_end - pos <= max_row_bytes {
                    break;
                }
                pos = next_chunk_start(text, pos, content_end, max_row_bytes);
            }
        }

        if line_end == bytes.len() {
            break;
        }
        cursor = line_end + 1;
    }

    (rows, source_line)
}

/// Picks the next visual-row start offset inside `text[pos..content_end]`,
/// always advancing by at least one UTF-8 scalar value and preferring a clean
/// delimiter within the last [`SOFT_WRAP_LOOKBACK_BYTES`] of the chunk.
fn next_chunk_start(text: &str, pos: usize, content_end: usize, max_row_bytes: usize) -> usize {
    let target = (pos + max_row_bytes).min(content_end);
    let mut hard_end = text.floor_char_boundary(target);
    if hard_end <= pos {
        hard_end = text
            .get(pos..content_end)
            .and_then(|rest| rest.chars().next())
            .map_or(content_end, |ch| pos + ch.len_utf8());
        return hard_end;
    }

    let lookback_floor = pos + max_row_bytes / 2;
    let search_start = hard_end
        .saturating_sub(SOFT_WRAP_LOOKBACK_BYTES)
        .max(lookback_floor);
    let bytes = text.as_bytes();
    for idx in (search_start..hard_end).rev() {
        if matches!(
            bytes.get(idx),
            Some(b' ' | b'\t' | b',' | b';' | b'}' | b']' | b'>')
        ) {
            let split = idx + 1;
            if split > pos && text.is_char_boundary(split) {
                return split;
            }
        }
    }
    hard_end
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fmt::Write as _;

    #[test]
    fn indexes_empty_multiline_and_crlf_matching_split_newlines() {
        let (empty_rows, empty_lines) = index_visual_rows("", MAX_VISUAL_ROW_BYTES);
        assert_eq!(empty_rows.len(), 1);
        assert_eq!(empty_lines, 1);

        let mut styled = Styled::default();
        styled.push("/* a\r\nb */\n\nc", TokenKind::Comment);
        let vt = VirtualText::indexed(styled);
        assert_eq!(vt.source_lines(), 4);
        assert_eq!(vt.row_count(), 4);
        let texts: Vec<_> = (0..vt.row_count()).map(|i| vt.row_text(i)).collect();
        assert_eq!(texts, ["/* a", "b */", "", "c"]);
        for i in 0..vt.row_count() {
            assert!(!vt.row(i).is_continuation());
            assert_eq!(vt.row(i).source_line(), i + 1);
        }
    }

    #[test]
    fn wraps_long_single_line_at_utf8_boundaries_without_losing_bytes() {
        let mut line = String::new();
        for i in 0..200 {
            let _ = write!(line, "항목{i:03},");
        }
        assert!(line.len() > MAX_VISUAL_ROW_BYTES * 3);

        let mut styled = Styled::default();
        styled.push(&line, TokenKind::Text);
        let vt = VirtualText::build(styled);
        assert!(vt.is_virtual());
        assert_eq!(vt.source_lines(), 1);
        assert!(vt.row_count() >= 4);
        assert!(!vt.row(0).is_continuation());
        assert_eq!(vt.row(0).source_line(), 1);
        for i in 1..vt.row_count() {
            assert!(vt.row(i).is_continuation());
            assert_eq!(vt.row(i).source_line(), 1);
            assert!(vt.row_text(i).len() <= MAX_VISUAL_ROW_BYTES);
        }

        let rejoined: String = (0..vt.row_count()).map(|i| vt.row_text(i)).collect();
        assert_eq!(rejoined, line);
    }

    #[test]
    fn keeps_small_plain_body_inline_and_virtualizes_large_body() {
        let mut small = Styled::default();
        small.push("{\"a\":1}\n", TokenKind::Text);
        let small_vt = VirtualText::build(small);
        assert!(!small_vt.is_virtual());

        let mut big = Styled::default();
        big.push(&"line 0123456789\n".repeat(300), TokenKind::Text);
        let big_vt = VirtualText::build(big);
        assert!(big_vt.is_virtual());
        assert_eq!(big_vt.source_lines(), 301);
        assert!(
            big_vt.spans.is_empty(),
            "single-span raw body keeps zero span table"
        );
    }
}
