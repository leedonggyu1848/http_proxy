//! The Body tab: the view mode, then one section per body with a chrome
//! header (name, format, size, and its Save menu) over the raw viewer.

use eframe::egui;
use http_inspector_content::detect;
use http_inspector_content::format::{BodyFormat, ViewMode};
use http_inspector_exchange::{
    BodyPreview, BodyRetention, BodySide, BodySnapshot, ByteSize, Exchange, HeaderPreview,
    ImageFormat, MediaType, Outcome, RecordId,
};

use crate::ui::AppAction;
use crate::ui::detail::body_cache::{BodySource, Capture};
use crate::ui::detail::body_render::{self, BodyViewCache};
use crate::ui::detail::search::Query;
use crate::ui::detail::{hex_view, image_view};
use crate::ui::dialogs::body_saving::BodySaving;
use crate::ui::i18n::{Language, domain};
use crate::ui::style::fonts;
use crate::ui::style::indicator;
use crate::ui::style::theme::Palette;
use crate::ui::style::tokens::{Layout, Space, StrokeWidth, Tone};
use crate::ui::workbench::{chrome, controls};

/// Where and how the bodies of the selected exchange are shown.
pub(super) struct BodyPanel<'a> {
    pub(super) record: RecordId,
    pub(super) cache: &'a mut BodyViewCache,
    pub(super) image: &'a mut image_view::ImagePanel,
    pub(super) binary: &'a mut hex_view::BinaryBodies,
    pub(super) saving: &'a BodySaving,
    /// How text bodies are shown.
    pub(super) mode: ViewMode,
    /// The active search, whose matches are marked.
    pub(super) search: Option<&'a Query>,
    /// Text the user chose to copy from a tree.
    pub(super) copied: Option<String>,
    pub(super) lang: Language,
}

pub(super) fn show(
    ui: &mut egui::Ui,
    record: &Exchange,
    panel: &mut BodyPanel<'_>,
    actions: &mut Vec<AppAction>,
) {
    let request = record.request();
    let request_body = request.body().map(|body| {
        Body::new(
            panel,
            BodySide::Request,
            body,
            request.headers(),
            request.media_type(),
        )
    });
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
    actions.extend(section(
        ui,
        record,
        panel,
        BodySide::Request,
        request_body.as_ref(),
    ));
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
        let encodings: Vec<&str> = headers.get("content-encoding").collect();
        let image = media_type.and_then(ImageFormat::from_media_type);
        let shown = Shown::of(snapshot.as_ref(), image, |snapshot| {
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
    /// An image with image, source, and hexadecimal views.
    Image(ImageFormat),
    /// Binary data that would be garbled as text.
    Hex,
    /// Text in the selected view mode.
    Text,
}

impl Shown {
    /// `binary` is asked only for a non-empty, non-image body.
    fn of(
        snapshot: Option<&BodySnapshot>,
        image: Option<ImageFormat>,
        binary: impl FnOnce(&BodySnapshot) -> bool,
    ) -> Self {
        let Some(snapshot) = snapshot else {
            return Self::Nothing;
        };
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
    let format = source.and_then(|(snapshot, body)| {
        panel
            .cache
            .prepare(ui, &body_source(panel, side, snapshot, body), mode, lang)
    });
    let action = section_header(ui, record, panel, side, body, format);
    let Some(body) = body else {
        return action;
    };
    let Some(snapshot) = body.snapshot.as_ref() else {
        return action;
    };
    match body.shown {
        Shown::Nothing => {}
        Shown::Empty(capture) => {
            let Some((text, warning)) = empty_state(capture, lang) else {
                return action;
            };
            row(ui, |ui| {
                if warning {
                    ui.colored_label(Palette::of(ui).warning, text);
                } else {
                    ui.weak(text);
                }
            });
        }
        Shown::Image(format) => row(ui, |ui| {
            panel.image.show(
                ui,
                &image_view::ImageBody {
                    record: panel.record,
                    snapshot,
                    encodings: &body.encodings,
                    declared: format,
                },
                lang,
            );
        }),
        Shown::Hex => row(ui, |ui| {
            if let Some(notice) = Capture::of(snapshot).notice() {
                ui.colored_label(
                    Palette::of(ui).warning,
                    domain::localize_content_notice(lang, &notice.text),
                );
            }
            hex_view::show(
                ui,
                snapshot.bytes(),
                !body.encodings.is_empty(),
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
    action
}

/// Content under a section header, inset like the other pane rows.
fn row(ui: &mut egui::Ui, content: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new()
        .inner_margin(Layout::PANE_ROW_MARGIN)
        .show(ui, content);
}

fn body_source<'a>(
    panel: &BodyPanel<'a>,
    side: BodySide,
    snapshot: &'a BodySnapshot,
    body: &'a Body<'a>,
) -> BodySource<'a> {
    BodySource {
        record: panel.record.value(),
        side,
        bytes: snapshot.bytes(),
        encodings: &body.encodings,
        media_type: body.media_type,
        capture: Capture::of(snapshot),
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
            panel.saving.menu(ui, record, side, lang)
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

    use http_inspector_exchange::{BodyPreviewWriter, BodySnapshot, ImageFormat};

    use super::{Capture, Shown, empty_state};
    use crate::ui::i18n::Language;

    fn snapshot(write: impl FnOnce(&BodyPreviewWriter)) -> Result<BodySnapshot, Box<dyn Error>> {
        let writer = BodyPreviewWriter::new(16);
        write(&writer);
        Ok(writer.preview().snapshot().ok_or("missing snapshot")?)
    }

    fn shown(snapshot: &BodySnapshot, binary: bool) -> Shown {
        Shown::of(Some(snapshot), None, |_| binary)
    }

    #[test]
    fn routes_binary_bodies_to_hex_and_images_to_the_image_panel() -> Result<(), Box<dyn Error>> {
        let mp3 = snapshot(|body| {
            body.observe(b"ID3\x04\x00\x00");
            body.complete();
        })?;
        assert_eq!(shown(&mp3, true), Shown::Hex);
        assert_eq!(shown(&mp3, false), Shown::Text);
        assert_eq!(
            Shown::of(Some(&mp3), Some(ImageFormat::Png), |_| true),
            Shown::Image(ImageFormat::Png)
        );
        Ok(())
    }

    #[test]
    fn tells_empty_receiving_partial_and_unread_bodies_apart() -> Result<(), Box<dyn Error>> {
        let empty = snapshot(BodyPreviewWriter::complete)?;
        let receiving = snapshot(|_| {})?;
        let ended = snapshot(BodyPreviewWriter::interrupt)?;
        let partial = snapshot(|body| {
            body.observe(&[0xab; 20]);
            body.complete();
        })?;
        let unread = {
            let writer = BodyPreviewWriter::new(16);
            let preview = writer.preview();
            preview.with_locked_prefix_for_test(|| writer.observe(b"\x00\x01"));
            preview.snapshot().ok_or("missing snapshot")?
        };
        // A sniff would answer binary, so `Empty` shows it was not asked.
        let never = |_: &BodySnapshot| true;

        assert_eq!(
            Shown::of(Some(&empty), None, never),
            Shown::Empty(Capture::Whole)
        );
        assert_eq!(
            Shown::of(Some(&receiving), None, never),
            Shown::Empty(Capture::Streaming)
        );
        assert_eq!(
            Shown::of(Some(&ended), None, never),
            Shown::Empty(Capture::Ended)
        );
        assert_eq!(Shown::of(Some(&unread), None, never), Shown::Nothing);
        assert_eq!(Shown::of(None, None, never), Shown::Nothing);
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

    /// Renders the real Body tab headlessly with `egui_kittest` and reads
    /// what it shows from the AccessKit tree, so the check needs no display
    /// or screenshot.
    mod rendered {
        use std::error::Error;

        use egui_kittest::Harness;
        use egui_kittest::kittest::Queryable;
        use http::header::CONTENT_TYPE;
        use http::{HeaderValue, Method, StatusCode};
        use http_inspector_content::format::ViewMode;
        use http_inspector_exchange::{BodyLifecycle, Exchange, ExchangeBuilder, ResponseFixture};

        use super::super::{BodyPanel, show};
        use crate::ui::detail::body_render::BodyViewCache;
        use crate::ui::detail::{hex_view, image_view};
        use crate::ui::dialogs::body_saving::BodySaving;
        use crate::ui::i18n::Language;
        use crate::ui::style::fonts;

        fn response(
            content_type: &'static str,
            body: &[u8],
            end: BodyLifecycle,
        ) -> Result<Exchange, Box<dyn Error>> {
            Ok(
                ExchangeBuilder::http(Method::GET, "http://fixture.test/body")?.respond(
                    ResponseFixture::new(StatusCode::OK)
                        .header(CONTENT_TYPE, HeaderValue::from_static(content_type))
                        .body(body.to_vec(), end),
                )?,
            )
        }

        /// Draws the Body tab of `record` for a few frames.
        fn harness(record: &Exchange) -> Harness<'_> {
            let mut cache = BodyViewCache::default();
            let mut image = image_view::ImagePanel::default();
            let mut binary = hex_view::BinaryBodies::default();
            let saving = BodySaving::without_store();
            let mut harness = Harness::builder()
                // `▼` in the Save menu comes only from a system CJK font.
                .allow_missing_glyphs()
                .with_context_setup(fonts::configure_fonts)
                .build_ui(move |ui| {
                    let mut panel = BodyPanel {
                        record: record.id(),
                        cache: &mut cache,
                        image: &mut image,
                        binary: &mut binary,
                        saving: &saving,
                        mode: ViewMode::default(),
                        search: None,
                        copied: None,
                        lang: Language::English,
                    };
                    show(ui, record, &mut panel, &mut Vec::new());
                });
            harness.run();
            harness
        }

        #[test]
        fn shows_an_mp3_body_as_hex_with_its_content_type() -> Result<(), Box<dyn Error>> {
            let record = response(
                "audio/mpeg",
                b"ID3\x04\x00\x00\x00\x00\x00\x23",
                BodyLifecycle::Complete,
            )?;
            let harness = harness(&record);

            let hex = "49 44 33 04 00 00 00 00 00 23";
            assert!(
                harness
                    .query_all_by(|node| node.value().is_some_and(|value| value.contains(hex)))
                    .next()
                    .is_some(),
                "the captured bytes appear as two-digit hex"
            );
            assert!(harness.query_by_label_contains("audio/mpeg").is_some());
            assert!(
                harness.query_by_label("Raw").is_none(),
                "no text view modes"
            );
            Ok(())
        }

        #[test]
        fn says_a_body_is_still_arriving_instead_of_showing_nothing() -> Result<(), Box<dyn Error>>
        {
            let record = response("application/octet-stream", b"", BodyLifecycle::Streaming)?;
            let harness = harness(&record);

            assert!(harness.query_by_label("Receiving; no bytes yet").is_some());
            Ok(())
        }
    }
}
