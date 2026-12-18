//! The Body tab: the view mode, then one section per body with a chrome
//! header (name, format, size, and its Save menu) over the raw viewer.

use eframe::egui;
use http_inspector_app::content::audio::{self, AudioFormat};
use http_inspector_app::content::detect;
use http_inspector_app::content::format::{BodyFormat, ViewMode};
use http_inspector_app::exchange::{
    BodyPreview, BodyRetention, BodySide, BodySnapshot, ByteSize, Exchange, HeaderPreview,
    ImageFormat, MediaType, Outcome, RecordId,
};

use crate::AppAction;
use crate::detail::body_cache::Capture;
use crate::detail::body_render::{self, BodyViewCache, ExchangeBody};
use crate::detail::search::Query;
use crate::detail::{audio_view, hex_view, image_view};
use crate::dialogs::body_saving::BodySaving;
use crate::dialogs::save::SaveControls;
use crate::i18n::{Language, domain};
use crate::style::fonts;
use crate::style::indicator;
use crate::style::theme::Palette;
use crate::style::tokens::{Layout, Space, StrokeWidth, Tone};
use crate::workbench::{chrome, controls};

/// Where and how the bodies of the selected exchange are shown.
pub(super) struct BodyPanel<'a> {
    pub(super) record: RecordId,
    pub(super) cache: &'a mut BodyViewCache,
    pub(super) image: &'a mut image_view::ImagePanel,
    pub(super) binary: &'a mut hex_view::BinaryBodies,
    pub(super) hex: &'a mut hex_view::HexPanel,
    pub(super) audio: &'a mut audio_view::AudioPanel,
    pub(super) file_hex: &'a mut bool,
    pub(super) saving: &'a BodySaving,
    pub(super) save: &'a SaveControls,
    /// How text bodies are shown.
    pub(super) mode: ViewMode,
    /// The active search, whose matches are marked.
    pub(super) search: Option<&'a Query>,
    /// Text the user chose to copy from a tree.
    pub(super) copied: Option<String>,
    pub(super) lang: Language,
}

#[derive(Clone, Copy)]
pub(super) enum Scope {
    Exchange,
    Response,
}

pub(super) fn show(
    ui: &mut egui::Ui,
    record: &Exchange,
    scope: Scope,
    panel: &mut BodyPanel<'_>,
    actions: &mut Vec<AppAction>,
) {
    let request = record.request();
    let request_body = match scope {
        Scope::Exchange => request.body().map(|body| {
            Body::new(
                panel,
                BodySide::Request,
                body,
                request.headers(),
                request.media_type(),
            )
        }),
        Scope::Response => None,
    };
    let response = match record.outcome() {
        Outcome::Response(response) => Some(response),
        _ => None,
    };
    let response_body = response.map(|response| {
        Body::new(
            panel,
            BodySide::Response,
            response.body(),
            response.headers(),
            response.media_type(),
        )
    });
    let mode_bodies: Vec<&Body<'_>> = [request_body.as_ref(), response_body.as_ref()]
        .into_iter()
        .flatten()
        .filter(|body| body.shown == Shown::Text)
        .collect();
    if !mode_bodies.is_empty() {
        let has_tree = mode_bodies.iter().any(|body| has_tree(body.media_type));
        view_mode_row(ui, &mut panel.mode, has_tree, panel.lang);
    }
    if matches!(scope, Scope::Exchange) {
        actions.extend(section(
            ui,
            record,
            panel,
            BodySide::Request,
            request_body.as_ref(),
        ));
    }
    if response.is_some() {
        actions.extend(section(
            ui,
            record,
            panel,
            BodySide::Response,
            response_body.as_ref(),
        ));
    }
}

/// One body as captured.
struct Body<'a> {
    snapshot: Option<BodySnapshot>,
    media_type: Option<&'a MediaType>,
    /// `Content-Encoding` tokens in the order they were applied.
    encodings: Vec<&'a str>,
    shown: Shown,
}

impl<'a> Body<'a> {
    fn new(
        panel: &mut BodyPanel<'_>,
        side: BodySide,
        body: &BodyPreview,
        headers: &'a HeaderPreview,
        media_type: Option<&'a MediaType>,
    ) -> Self {
        let snapshot = body.snapshot();
        let encodings: Vec<&str> = headers.content_encoding_values().collect();
        let image = media_type.and_then(ImageFormat::from_media_type);
        // Only responses get the player: one panel serves the selected record.
        let audio = side == BodySide::Response && media_type.is_some_and(audio::is_audio);
        let shown = Shown::of(snapshot.as_ref(), image, audio, |snapshot| {
            panel.binary.is_binary(&hex_view::BodyBytes {
                record: panel.record,
                side,
                bytes: snapshot.bytes(),
                encodings: &encodings,
                media_type,
                capture: Capture::of(snapshot),
            })
        });
        Self {
            snapshot,
            media_type,
            encodings,
            shown,
        }
    }
}

/// How the retained bytes of one body are shown under its header.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Shown {
    /// No snapshot yet, or no bytes kept; the header says which.
    Nothing,
    /// No bytes retained; the state line says whether more may come.
    Empty(Capture),
    /// An audio response, played from the whole stored file, with a
    /// hexadecimal view of the kept bytes.
    Audio,
    /// An image with image, source, and hexadecimal views.
    Image(ImageFormat),
    /// Binary data that would be garbled as text.
    Hex,
    /// Text in the selected view mode.
    Text,
}

impl Shown {
    /// `binary` is asked only for a non-empty, non-image, non-audio body.
    fn of(
        snapshot: Option<&BodySnapshot>,
        image: Option<ImageFormat>,
        audio: bool,
        binary: impl FnOnce(&BodySnapshot) -> bool,
    ) -> Self {
        let Some(snapshot) = snapshot else {
            return Self::Nothing;
        };
        // Audio comes before the binary check, which would show it as Hex.
        // The whole file is read from the body store, so it is played even
        // when the in-memory preview kept no bytes.
        if audio && snapshot.observed_bytes() > 0 {
            return Self::Audio;
        }
        if snapshot.retention() == BodyRetention::Omitted {
            return Self::Nothing;
        }
        if snapshot.bytes().is_empty() {
            return Self::Empty(Capture::of(snapshot));
        }
        if let Some(format) = image {
            return Self::Image(format);
        }
        if binary(snapshot) {
            Self::Hex
        } else {
            Self::Text
        }
    }
}

/// The line shown under the header of a body with no retained bytes, and
/// whether it is a warning. A finished empty body needs none: its header
/// reads `0 B`. One still receiving and one that ended early say so.
fn empty_state(capture: Capture, lang: Language) -> Option<(String, bool)> {
    let detail = lang.detail();
    match capture {
        Capture::Whole => None,
        Capture::Streaming => Some((detail.receiving_no_bytes.to_owned(), false)),
        Capture::Ended => Some((detail.ended_no_bytes.to_owned(), true)),
        Capture::Truncated => capture
            .notice()
            .map(|notice| (domain::localize_content_notice(lang, &notice.text), true)),
    }
}

/// Whether a body of `media_type` may be shown as a tree: its `Content-Type`
/// names JSON or XML, or does not name a format and the body may sniff as JSON.
fn has_tree(media_type: Option<&MediaType>) -> bool {
    detect::from_content_type(media_type)
        .is_none_or(|detection| matches!(detection.format, BodyFormat::Json | BodyFormat::Xml))
}

/// Pretty, Raw, and Tree as Ghost toggles. Tree is enabled only when a body
/// may be JSON or XML.
fn view_mode_row(ui: &mut egui::Ui, mode: &mut ViewMode, has_tree: bool, lang: Language) {
    if !has_tree && *mode == ViewMode::Tree {
        *mode = ViewMode::Pretty;
    }
    egui::Frame::new()
        .inner_margin(Layout::PANE_ROW_MARGIN)
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                controls::ghost_style(ui);
                ui.spacing_mut().item_spacing.x = Space::XS;
                for option in ViewMode::ALL {
                    let enabled = option != ViewMode::Tree || has_tree;
                    let response = ui
                        .add_enabled_ui(enabled, |ui| {
                            controls::ghost_toggle(
                                ui,
                                *mode == option,
                                domain::view_mode(lang, option),
                                Layout::PANE_BUTTON_HEIGHT,
                            )
                        })
                        .inner
                        .on_disabled_hover_text(lang.detail().tooltips.tree_unavailable);
                    if response.clicked() {
                        *mode = option;
                    }
                }
            });
        });
}

/// The header of one body section and its content under it. Returns the
/// action picked from the section's Save menu.
fn section(
    ui: &mut egui::Ui,
    record: &Exchange,
    panel: &mut BodyPanel<'_>,
    side: BodySide,
    body: Option<&Body<'_>>,
) -> Option<AppAction> {
    let mode = panel.mode;
    let lang = panel.lang;
    let source = body.and_then(|body| {
        let snapshot = body.snapshot.as_ref()?;
        (body.shown == Shown::Text).then_some((snapshot, body))
    });
    let format = if let Some((snapshot, body)) = source {
        panel.cache.prepare_exchange(
            ui,
            &exchange_body(record, panel, side, snapshot, body),
            mode,
            lang,
        )
    } else {
        panel.cache.clear_side(side);
        None
    };
    let action = section_header(ui, record, panel, side, body, format);
    if let Some(body) = body
        && let Some(snapshot) = body.snapshot.as_ref()
    {
        section_content(ui, record, panel, side, body, snapshot);
    }
    action
}

fn section_content(
    ui: &mut egui::Ui,
    record: &Exchange,
    panel: &mut BodyPanel<'_>,
    side: BodySide,
    body: &Body<'_>,
    snapshot: &BodySnapshot,
) {
    let mode = panel.mode;
    let lang = panel.lang;
    match body.shown {
        Shown::Nothing => {}
        Shown::Empty(capture) => {
            let Some((text, warning)) = empty_state(capture, lang) else {
                return;
            };
            row(ui, |ui| {
                if warning {
                    ui.colored_label(Palette::of(ui).warning, text);
                } else {
                    ui.weak(text);
                }
            });
        }
        Shown::Audio => row(ui, |ui| {
            panel.audio.show(
                ui,
                &audio_view::AudioBody {
                    record,
                    snapshot,
                    declared: body.media_type.and_then(AudioFormat::from_media_type),
                    storage: panel.saving.storage(),
                    encoded: !body.encodings.is_empty(),
                },
                panel.file_hex,
                lang,
            );
        }),
        Shown::Image(format) => row(ui, |ui| {
            panel.image.show(
                ui,
                &image_view::ImageBody {
                    record,
                    snapshot,
                    encodings: &body.encodings,
                    declared: format,
                    storage: panel.saving.storage(),
                },
                panel.file_hex,
                lang,
            );
        }),
        Shown::Hex => row(ui, |ui| {
            panel.hex.show(
                ui,
                &hex_view::HexBody {
                    record,
                    side,
                    snapshot,
                    storage: panel.saving.storage(),
                    encoded: !body.encodings.is_empty(),
                },
                hex_salt(side),
                lang,
            );
        }),
        Shown::Text => {
            if let Some(text) = panel.cache.render(ui, side, mode, lang) {
                panel.copied = Some(text);
            }
        }
    }
}

/// Content under a section header, inset like the other pane rows.
fn row(ui: &mut egui::Ui, content: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new()
        .inner_margin(Layout::PANE_ROW_MARGIN)
        .show(ui, content);
}

fn exchange_body<'a>(
    record: &'a Exchange,
    panel: &BodyPanel<'a>,
    side: BodySide,
    snapshot: &'a BodySnapshot,
    body: &'a Body<'a>,
) -> ExchangeBody<'a> {
    ExchangeBody {
        record,
        side,
        snapshot,
        encodings: &body.encodings,
        media_type: body.media_type,
        storage: panel.saving.storage(),
        search: panel.search.filter(|query| query.scope.covers_body(side)),
    }
}

/// A 28pt chrome band: the section name, then its format and size in
/// monospace `text.secondary`, and the Save menu at the right (D22).
fn section_header(
    ui: &mut egui::Ui,
    record: &Exchange,
    panel: &BodyPanel<'_>,
    side: BodySide,
    body: Option<&Body<'_>>,
    format: Option<BodyFormat>,
) -> Option<AppAction> {
    let lang = panel.lang;
    let title = body_render::side_title(side, lang);
    let top = ui.cursor().top();
    let action = chrome::pane_header(ui, side_salt(side), |ui| {
        ui.label(
            egui::RichText::new(title)
                .font(fonts::panel_title())
                .color(Palette::of(ui).text),
        );
        meta(ui, body, format, lang);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            panel.saving.menu(ui, record, side, panel.save, lang)
        })
        .inner
    });
    // The band above it is the view mode row or another section.
    ui.painter().hline(
        ui.max_rect().x_range(),
        top + StrokeWidth::STRUCTURAL / 2.0,
        egui::Stroke::new(StrokeWidth::STRUCTURAL, Palette::of(ui).borders.structural),
    );
    action
}

const fn side_salt(side: BodySide) -> &'static str {
    match side {
        BodySide::Request => "body-section-request",
        BodySide::Response => "body-section-response",
    }
}

const fn hex_salt(side: BodySide) -> &'static str {
    match side {
        BodySide::Request => "body-hex-request",
        BodySide::Response => "body-hex-response",
    }
}

/// The format (the `Content-Type` of a binary body) and size of a body, or
/// why there is nothing to show.
fn meta(ui: &mut egui::Ui, body: Option<&Body<'_>>, format: Option<BodyFormat>, lang: Language) {
    let secondary = Palette::of(ui).secondary;
    let data = |ui: &mut egui::Ui, text: &str| {
        ui.label(
            egui::RichText::new(text)
                .font(fonts::status())
                .color(secondary),
        );
    };
    let Some(body) = body else {
        data(ui, lang.shared().not_observed);
        return;
    };
    let Some(snapshot) = body.snapshot.as_ref() else {
        data(ui, lang.detail().updating);
        return;
    };
    if body.shown == Shown::Hex {
        data(
            ui,
            body.media_type
                .map_or_else(|| lang.detail().binary, MediaType::essence),
        );
    } else if let Some(format) = format {
        data(ui, domain::body_format(lang, format));
    }
    data(ui, &ByteSize::new(snapshot.observed_bytes()).to_string());
    if snapshot.retention() == BodyRetention::Omitted {
        let detail = lang.detail();
        indicator::dot_label(ui, Tone::Warning, detail.preview_omitted)
            .on_hover_text(detail.tooltips.preview_omitted_hint);
    }
}

#[cfg(test)]
mod tests {
    use std::error::Error;

    use http_inspector_app::exchange::{
        BodyLifecycle, BodySnapshot, ImageFormat, body_preview_fixture,
    };

    use super::{Capture, Shown, empty_state};
    use crate::i18n::Language;

    fn snapshot(bytes: &[u8], end: BodyLifecycle) -> Result<BodySnapshot, Box<dyn Error>> {
        Ok(body_preview_fixture(bytes, Some(16), end)
            .snapshot()
            .ok_or("missing snapshot")?)
    }

    fn shown(snapshot: &BodySnapshot, binary: bool) -> Shown {
        Shown::of(Some(snapshot), None, false, |_| binary)
    }

    #[test]
    fn routes_binary_bodies_to_hex_and_images_to_the_image_panel() -> Result<(), Box<dyn Error>> {
        let mp3 = snapshot(b"ID3\x04\x00\x00", BodyLifecycle::Complete)?;
        assert_eq!(shown(&mp3, true), Shown::Hex);
        assert_eq!(shown(&mp3, false), Shown::Text);
        assert_eq!(
            Shown::of(Some(&mp3), Some(ImageFormat::Png), false, |_| true),
            Shown::Image(ImageFormat::Png)
        );
        // Audio is played, never routed to Hex by the binary sniff.
        assert_eq!(Shown::of(Some(&mp3), None, true, |_| true), Shown::Audio);
        Ok(())
    }

    #[test]
    fn tells_empty_receiving_partial_and_unread_bodies_apart() -> Result<(), Box<dyn Error>> {
        let empty = snapshot(&[], BodyLifecycle::Complete)?;
        let receiving = snapshot(&[], BodyLifecycle::Streaming)?;
        let ended = snapshot(&[], BodyLifecycle::Interrupted)?;
        let partial = snapshot(&[0xab; 20], BodyLifecycle::Complete)?;
        let unread = body_preview_fixture(b"\x00\x01", None, BodyLifecycle::Streaming)
            .snapshot()
            .ok_or("missing snapshot")?;
        // A sniff would answer binary, so `Empty` shows it was not asked.
        let never = |_: &BodySnapshot| true;

        assert_eq!(
            Shown::of(Some(&empty), None, false, never),
            Shown::Empty(Capture::Whole)
        );
        assert_eq!(
            Shown::of(Some(&receiving), None, false, never),
            Shown::Empty(Capture::Streaming)
        );
        assert_eq!(
            Shown::of(Some(&ended), None, false, never),
            Shown::Empty(Capture::Ended)
        );
        assert_eq!(Shown::of(Some(&unread), None, false, never), Shown::Nothing);
        assert_eq!(Shown::of(None, None, false, never), Shown::Nothing);
        assert_eq!(shown(&partial, true), Shown::Hex);
        assert_eq!(Capture::of(&partial), Capture::Truncated);
        assert_eq!(partial.bytes(), &[0xab; 16]);

        let lines = [Capture::Whole, Capture::Streaming, Capture::Ended]
            .map(|capture| empty_state(capture, Language::English));
        assert_eq!(
            lines,
            [
                None,
                Some(("Receiving; no bytes yet".to_owned(), false)),
                Some(("Ended before any bytes arrived".to_owned(), true)),
            ]
        );
        assert_eq!(
            empty_state(Capture::Ended, Language::Korean).map(|(text, _)| text),
            Some("바이트를 받기 전에 종료됨".to_owned())
        );
        Ok(())
    }
}
