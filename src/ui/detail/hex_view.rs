//! Hexadecimal view of retained body bytes, shared by image bodies and
//! binary bodies that cannot be shown as text.

use eframe::egui;
use http_inspector_app::content::binary;
use http_inspector_app::content::hex::{self, HEX_VIEW_BYTES};
use http_inspector_app::content::view::BodyCapture;
use http_inspector_app::exchange::{BodySide, MediaType, RecordId};

use crate::ui::i18n::{self, Language};
use crate::ui::style::theme::Palette;
use crate::ui::style::tokens::Layout;

/// Draws the first [`HEX_VIEW_BYTES`] of `bytes` as offset, hexadecimal,
/// and ASCII columns. A line above says which bytes they are when the view
/// is cut or the bytes still carry `Content-Encoding`; the section header
/// already gives the size otherwise. `salt` keeps the scroll position of
/// each view apart.
pub(super) fn show(
    ui: &mut egui::Ui,
    bytes: &[u8],
    encoded: bool,
    salt: &'static str,
    lang: Language,
) {
    let (shown, _) = bytes.split_at(bytes.len().min(HEX_VIEW_BYTES));
    if encoded || shown.len() < bytes.len() {
        ui.weak(i18n::detail::hex_view_summary(
            lang,
            shown.len(),
            bytes.len(),
        ));
    }
    let dump = hex::dump(shown);
    let mut text = dump.as_str();
    let font = egui::TextStyle::Monospace.resolve(ui.style());
    let mut layouter = |ui: &egui::Ui, text: &dyn egui::TextBuffer, _: f32| {
        ui.painter()
            .layout_no_wrap(text.as_str().to_owned(), font.clone(), Palette::of(ui).text)
    };
    egui::ScrollArea::both()
        .auto_shrink([false, true])
        .id_salt(salt)
        .max_height(Layout::IMAGE_DISPLAY_HEIGHT)
        .show(ui, |ui| {
            ui.add(
                egui::TextEdit::multiline(&mut text)
                    .frame(egui::Frame::NONE)
                    .font(egui::TextStyle::Monospace)
                    .desired_width(f32::INFINITY)
                    .layouter(&mut layouter),
            );
        });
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
mod tests {
    use http_inspector_app::content::hex;
    use http_inspector_app::content::view::BodyCapture;
    use http_inspector_app::exchange::{BodySide, MediaType, RecordId};

    use super::{BinaryBodies, BodyBytes};

    fn body<'a>(
        side: BodySide,
        bytes: &'a [u8],
        media_type: Option<&'a MediaType>,
        capture: BodyCapture,
    ) -> BodyBytes<'a> {
        BodyBytes {
            record: RecordId::new(7),
            side,
            bytes,
            encodings: &[],
            media_type,
            capture,
        }
    }

    #[test]
    fn known_bytes_dump_as_two_hex_digits_each() {
        let bytes: Vec<u8> = (0..=0x11).collect();
        assert_eq!(
            hex::dump(&bytes),
            "00000000  00 01 02 03 04 05 06 07 08 09 0a 0b 0c 0d 0e 0f  |................|\n\
             00000010  10 11                                            |..|\n"
        );
    }

    #[test]
    fn classifies_mp3_and_sniffed_bodies_once_per_retained_length() {
        let mp3 = MediaType::parse("audio/mpeg");
        let json = MediaType::parse("application/json");
        let mut bodies = BinaryBodies::default();
        let frame = b"\xff\xfb\x90\x64\x00\x00";
        assert!(bodies.is_binary(&body(
            BodySide::Response,
            frame,
            mp3.as_ref(),
            BodyCapture::Whole
        )));
        assert!(!bodies.is_binary(&body(
            BodySide::Request,
            b"{}",
            json.as_ref(),
            BodyCapture::Whole
        )));
        assert!(bodies.is_binary(&body(
            BodySide::Response,
            frame,
            mp3.as_ref(),
            BodyCapture::Whole
        )));
        assert_eq!(bodies.sniffs, 2);
        assert!(bodies.is_binary(&body(
            BodySide::Response,
            b"ID3\x04\x00",
            None,
            BodyCapture::Streaming
        )));
        assert_eq!(bodies.sniffs, 3);
    }
}
