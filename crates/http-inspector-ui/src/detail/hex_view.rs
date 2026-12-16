//! Virtualized hexadecimal view of raw as-received body bytes, shared by
//! binary, image, and audio bodies.

mod loader;

use std::collections::HashSet;

use eframe::egui;
use http_inspector_app::content::binary;
use http_inspector_app::content::hex::{self, HEX_BYTES_PER_LINE};
use http_inspector_app::content::view::BodyCapture;
use http_inspector_app::exchange::{BodySide, MediaType, RecordId};

use crate::i18n::Language;
use crate::style::theme::Palette;
use crate::style::tokens::{Layout, Space, ThemeTokens, TypeScale};

use loader::HexViewData;
pub(in crate::detail) use loader::{HexBody, HexLoader};

/// Holds per-side background Hex loaders for the Body tab's binary sections.
#[derive(Default)]
pub(crate) struct HexPanel {
    request: HexLoader,
    response: HexLoader,
}

impl HexPanel {
    /// Resolves and draws the virtualized hexadecimal view for `body`.
    pub(super) fn show(
        &mut self,
        ui: &mut egui::Ui,
        body: &HexBody<'_>,
        salt: &'static str,
        lang: Language,
    ) {
        self.side_mut(body.side).show(ui, body, salt, lang);
    }

    /// Releases any loaded Hex buffers whose side was not shown this frame.
    pub(crate) fn finish_frame(&mut self) {
        self.request.finish_frame();
        self.response.finish_frame();
    }

    /// Drops cached or in-flight Hex buffers owned by any deleted record.
    pub(crate) fn records_removed(&mut self, removed: &HashSet<RecordId>) {
        self.request.records_removed(removed);
        self.response.records_removed(removed);
    }

    const fn side_mut(&mut self, side: BodySide) -> &mut HexLoader {
        match side {
            BodySide::Request => &mut self.request,
            BodySide::Response => &mut self.response,
        }
    }
}

impl HexLoader {
    /// Resolves and draws the virtualized hexadecimal view for `body`.
    pub(in crate::detail) fn show(
        &mut self,
        ui: &mut egui::Ui,
        body: &HexBody<'_>,
        salt: &'static str,
        lang: Language,
    ) {
        let view = self.resolve(ui.ctx(), body);
        render_view(ui, &view, salt, lang);
    }
}

/// Draws notices (loading, coverage, encoded) followed by virtualized hex rows.
fn render_view(ui: &mut egui::Ui, view: &HexViewData<'_>, salt: &'static str, lang: Language) {
    let notice = view.notice(lang);
    let has_header_lines = view.loading || notice.is_some() || view.encoded;
    if view.loading {
        ui.weak(lang.detail().body_loading);
    }
    if let Some(text) = notice {
        ui.colored_label(Palette::of(ui).warning, text);
    }
    if view.encoded {
        ui.weak(lang.detail().hex_as_received);
    }
    if view.bytes.is_empty() {
        return;
    }
    if has_header_lines {
        ui.add_space(Space::XS);
    }
    let _rendered = render_rows(ui, view.bytes, salt);
}

/// Draws only the rows scrolled into the viewport using [`hex::dump_line`].
/// Returns the number of rows formatted during this frame.
fn render_rows(ui: &mut egui::Ui, bytes: &[u8], salt: &'static str) -> usize {
    let total_rows = bytes.len().div_ceil(HEX_BYTES_PER_LINE);
    if total_rows == 0 {
        return 0;
    }
    let row_height = TypeScale::DATA_LINE_HEIGHT;
    let font = egui::TextStyle::Monospace.resolve(ui.style());
    let palette = Palette::of(ui);
    let muted = ThemeTokens::for_theme(ui.ctx().theme()).text.muted;
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        egui::ScrollArea::both()
            .id_salt(salt)
            .auto_shrink([false, true])
            .max_height(Layout::BODY_LINE_VIEW_HEIGHT)
            .show_rows(ui, row_height, total_rows, |ui, rows| {
                let mut rendered = 0;
                for row in rows {
                    let offset = row.saturating_mul(HEX_BYTES_PER_LINE);
                    let Some(chunk) = bytes.get(offset..) else {
                        break;
                    };
                    let line = hex::dump_line(offset, chunk);
                    let job = hex_line_job(&line, &font, palette.text, muted);
                    ui.add(egui::Label::new(job).wrap_mode(egui::TextWrapMode::Extend));
                    rendered += 1;
                }
                rendered
            })
            .inner
    })
    .inner
}

/// Builds a single-line [`egui::text::LayoutJob`] with the offset column in
/// `text.muted` (D8) and the hex/ASCII columns in `text.primary`.
fn hex_line_job(
    line: &str,
    font: &egui::FontId,
    text: egui::Color32,
    muted: egui::Color32,
) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    let offset_len = line.find(' ').unwrap_or(0);
    let make_format = |color| egui::TextFormat {
        font_id: font.clone(),
        color,
        line_height: Some(TypeScale::DATA_LINE_HEIGHT),
        ..Default::default()
    };
    if let Some((offset, rest)) = line.split_at_checked(offset_len)
        && !offset.is_empty()
    {
        job.append(offset, 0.0, make_format(muted));
        job.append(rest, 0.0, make_format(text));
    } else {
        job.append(line, 0.0, make_format(text));
    }
    job
}

/// A retained body to classify as binary or text.
pub(super) struct BodyBytes<'a> {
    pub(super) record: RecordId,
    pub(super) side: BodySide,
    pub(super) bytes: &'a [u8],
    pub(super) encodings: &'a [&'a str],
    pub(super) media_type: Option<&'a MediaType>,
    pub(super) capture: BodyCapture,
}

/// Previews only grow, so the retained length identifies one record's body bytes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Key {
    record: RecordId,
    retained: usize,
    capture: BodyCapture,
}

/// The last binary-or-text answer for each body side, kept so a body with
/// `Content-Encoding` is not decoded again every frame to sniff it.
#[derive(Default)]
pub(crate) struct BinaryBodies {
    request: Option<(Key, bool)>,
    response: Option<(Key, bool)>,
    #[cfg(test)]
    sniffs: u64,
}

impl BinaryBodies {
    pub(crate) fn records_removed(&mut self, removed: &HashSet<RecordId>) {
        if self
            .request
            .is_some_and(|(key, _)| removed.contains(&key.record))
        {
            self.request = None;
        }
        if self
            .response
            .is_some_and(|(key, _)| removed.contains(&key.record))
        {
            self.response = None;
        }
    }

    /// Whether `body` is binary under [`binary::is_binary_body`].
    pub(super) fn is_binary(&mut self, body: &BodyBytes<'_>) -> bool {
        let key = Key {
            record: body.record,
            retained: body.bytes.len(),
            capture: body.capture,
        };
        let slot = match body.side {
            BodySide::Request => &mut self.request,
            BodySide::Response => &mut self.response,
        };
        if let Some((cached, binary)) = *slot
            && cached == key
        {
            return binary;
        }
        #[cfg(test)]
        {
            self.sniffs += 1;
        }
        let binary = binary::is_binary_body(body.bytes, body.encodings, body.media_type);
        *slot = Some((key, binary));
        binary
    }
}

#[cfg(test)]
mod tests;
