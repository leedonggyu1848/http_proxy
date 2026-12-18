//! The inspector pane: tabs, the request line, and the tab the user picked.

use std::collections::HashSet;

use crate::AppAction;
use crate::app::state::MediaKind;
use crate::detail::body_render::BodyViewCache;
use crate::detail::body_tab::{self, BodyPanel};
use crate::detail::detail_tabs::{self, DetailTab};
use crate::detail::search::{Query, highlight};
use crate::detail::{
    audio_view, headers_tab, hex_view, image_view, process_tab, timing_tab, websocket_tab,
};
use crate::dialogs::{body_saving::BodySaving, copy_curl, save::SaveControls};
use crate::i18n::{self, Language, domain};
use crate::requests::outcome_view;
use crate::style::fonts;
use crate::style::theme::{MatchColors, Palette};
use crate::style::tokens::{Layout, Space, StrokeWidth};
use crate::workbench::{chrome, controls};
use eframe::egui;
use http_inspector_app::content::format::ViewMode;
use http_inspector_app::exchange::credentials::CredentialVault;
use http_inspector_app::exchange::{CaptureSource, Exchange, RecordId};
use http_inspector_app::replay::ReplayError;

#[derive(Default)]
pub(crate) struct DetailWidgets {
    body: BodyViewCache,
    image: image_view::ImagePanel,
    audio: audio_view::AudioPanel,
    binary: hex_view::BinaryBodies,
    hex: hex_view::HexPanel,
    /// Keeps image and audio bodies in Hex view across selection changes.
    file_hex: bool,
    process: process_tab::ProcessPanel,
    websocket: websocket_tab::WebSocketPanel,
}

#[derive(Clone, Copy)]
pub(crate) struct BodyControls<'a> {
    pub(crate) saving: &'a BodySaving,
    pub(crate) save: &'a SaveControls,
}

impl DetailWidgets {
    pub(super) const fn body_panel<'a>(
        &'a mut self,
        record: RecordId,
        controls: BodyControls<'a>,
        mode: ViewMode,
        search: Option<&'a Query>,
        lang: Language,
    ) -> BodyPanel<'a> {
        BodyPanel {
            record,
            cache: &mut self.body,
            image: &mut self.image,
            audio: &mut self.audio,
            binary: &mut self.binary,
            hex: &mut self.hex,
            file_hex: &mut self.file_hex,
            saving: controls.saving,
            save: controls.save,
            mode,
            search,
            copied: None,
            lang,
        }
    }

    /// Whether the WebSocket frames table currently holds keyboard focus.
    pub(crate) fn websocket_has_focus(&self, ctx: &egui::Context) -> bool {
        self.websocket.has_focus(ctx)
    }

    /// Ends a frame: stops audio and drops loaded Hex buffers when not shown.
    pub(crate) fn finish_frame(&mut self) {
        self.audio.finish_frame();
        self.image.finish_frame();
        self.hex.finish_frame();
    }

    /// Stops audio playback, for example when the app closes.
    pub(crate) fn stop_audio(&mut self) {
        self.audio.stop();
    }

    /// Drops cached detail widget state owned by any deleted record while
    /// keeping caches for unrelated records intact.
    pub(crate) fn records_removed(&mut self, removed: &HashSet<RecordId>) {
        self.body.records_removed(removed);
        self.image.records_removed(removed);
        self.audio.records_removed(removed);
        self.binary.records_removed(removed);
        self.hex.records_removed(removed);
        self.process.records_removed(removed);
        self.websocket.records_removed(removed);
    }

    #[cfg(test)]
    pub(crate) const fn holds_audio(&self) -> bool {
        self.audio.holds_clip()
    }
}

pub(crate) struct DetailView<'a> {
    pub(crate) record: Option<&'a Exchange>,
    pub(crate) show_selection_hint: bool,
    pub(crate) back_to_requests: Option<&'static str>,
    pub(crate) search: Option<&'a Query>,
    pub(crate) tab: DetailTab,
    pub(crate) body_mode: ViewMode,
    /// Header rows offer filter terms in their context menu.
    pub(crate) field_menu_enabled: bool,
    /// Original credential values, present while they are shown.
    pub(crate) credentials: Option<&'a CredentialVault>,
    pub(crate) process_filter_active: bool,
    pub(crate) body_saving: &'a BodySaving,
    pub(crate) save: &'a SaveControls,
    pub(crate) lang: Language,
}

impl DetailView<'_> {
    pub(crate) fn show(
        &self,
        ui: &mut egui::Ui,
        widgets: &mut DetailWidgets,
        shortcuts_allowed: bool,
        actions: &mut Vec<AppAction>,
    ) {
        let lang = self.lang;
        let mut tab = self.tab;
        let Some(record) = self.record else {
            if tab == DetailTab::WebSocket {
                tab = DetailTab::Headers;
            }
            chrome::pane_header(ui, "details-header", |ui| {
                detail_tabs::show(ui, &mut tab, lang, false)
            });
            if self.show_selection_hint {
                ui.centered_and_justified(|ui| {
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(lang.detail().no_request_selected).weak(),
                        )
                        .wrap(),
                    );
                });
            }
            if tab != self.tab {
                actions.push(AppAction::DetailTab(tab));
            }
            return;
        };
        let has_websocket = websocket_tab::has_websocket(record);
        if !has_websocket && tab == DetailTab::WebSocket {
            tab = DetailTab::Headers;
        }
        if shortcuts_allowed {
            detail_tabs::apply_shortcuts(ui, &mut tab, has_websocket);
        }
        self.header(ui, record, &mut tab, has_websocket, actions);
        if tab != self.tab {
            actions.push(AppAction::DetailTab(tab));
        }

        if tab == DetailTab::WebSocket {
            let copied = widgets.websocket.show(ui, record, shortcuts_allowed, lang);
            actions.extend(copied.map(AppAction::CopyText));
            return;
        }
        self.show_scrolled_tab(ui, record, tab, widgets, actions);
    }

    fn show_scrolled_tab(
        &self,
        ui: &mut egui::Ui,
        record: &Exchange,
        tab: DetailTab,
        widgets: &mut DetailWidgets,
        actions: &mut Vec<AppAction>,
    ) {
        let lang = self.lang;
        let search = self.search;
        let mut body_mode = self.body_mode;
        let (copied, filter) = egui::ScrollArea::vertical()
            .id_salt(("details-scroll", tab))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                match tab {
                    DetailTab::Headers => {
                        let filter = headers_tab::show(
                            ui,
                            record,
                            search.filter(|query| query.scope.covers_headers()),
                            self.field_menu_enabled,
                            self.credentials,
                            lang,
                        );
                        (None, filter)
                    }
                    DetailTab::Body => {
                        let mut panel = widgets.body_panel(
                            record.id(),
                            BodyControls {
                                saving: self.body_saving,
                                save: self.save,
                            },
                            body_mode,
                            search,
                            lang,
                        );
                        body_tab::show(ui, record, body_tab::Scope::Exchange, &mut panel, actions);
                        body_mode = panel.mode;
                        (panel.copied, None)
                    }
                    DetailTab::Timing => {
                        timing_tab::show(ui, record, lang);
                        (None, None)
                    }
                    DetailTab::Process => {
                        widgets
                            .process
                            .show(ui, record, self.process_filter_active, lang, actions);
                        (None, None)
                    }
                    DetailTab::WebSocket => unreachable!("handled above outside details-scroll"),
                }
            })
            .inner;
        actions.extend(copied.map(AppAction::CopyText));
        actions.extend(filter);
        if body_mode != self.body_mode {
            actions.push(AppAction::BodyMode(body_mode));
        }
    }

    /// The pane header with the tabs and, when they fit, the record actions,
    /// then the request line and outcome of `record` under it.
    fn header(
        &self,
        ui: &mut egui::Ui,
        record: &Exchange,
        tab: &mut DetailTab,
        has_websocket: bool,
        actions: &mut Vec<AppAction>,
    ) {
        let lang = self.lang;
        let actions_in_header = chrome::pane_header(ui, "details-header", |ui| {
            if let Some(label) = self.back_to_requests {
                controls::ghost_scope(ui, |ui| {
                    if ui
                        .add(controls::ghost(label, Layout::PANE_BUTTON_HEIGHT))
                        .clicked()
                    {
                        actions.push(AppAction::BackToRequests);
                    }
                });
            }
            detail_tabs::show(ui, tab, lang, has_websocket);
            let full_width = header_actions_width(ui, record, lang, false);
            let compact_width = header_actions_width(ui, record, lang, true);
            let placement = decide_header_actions_layout(
                ui.available_width(),
                full_width,
                compact_width,
                Space::LG,
            );
            match placement {
                HeaderActionsLayout::HeaderFull | HeaderActionsLayout::HeaderCompact => {
                    let compact = placement == HeaderActionsLayout::HeaderCompact;
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        header_actions(ui, record, lang, compact, actions);
                    });
                    true
                }
                HeaderActionsLayout::BelowHeader => false,
            }
        });
        let title = egui::Frame::new()
            .inner_margin(Layout::REQUEST_LINE_MARGIN)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = Space::XS;
                let max_height = Layout::REQUEST_LINE_MAX_HEIGHT
                    .min(ui.available_height() * Layout::REQUEST_LINE_HEIGHT_FRACTION);
                egui::ScrollArea::vertical()
                    .id_salt(("request-line", record.id()))
                    .max_height(max_height)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        request_line(ui, record, self.search, lang, actions);
                    });
                summary_row(ui, record, actions_in_header, lang, actions);
            });
        ui.painter().hline(
            ui.max_rect().x_range(),
            title.response.rect.bottom() - StrokeWidth::STRUCTURAL / 2.0,
            egui::Stroke::new(StrokeWidth::STRUCTURAL, Palette::of(ui).borders.subtle),
        );
    }
}

/// How the detail action buttons are placed relative to the pane header.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum HeaderActionsLayout {
    /// Full labels fit in the pane header.
    HeaderFull,
    /// Short labels fit in the pane header while full labels do not.
    HeaderCompact,
    /// Neither full nor short labels fit in the pane header; place under the request line.
    BelowHeader,
}

/// Decides whether the detail action buttons fit in the pane header with full
/// labels, fit with short labels, or must move below the request line.
fn decide_header_actions_layout(
    available_width: f32,
    full_width: f32,
    compact_width: f32,
    margin: f32,
) -> HeaderActionsLayout {
    if available_width >= full_width + margin {
        HeaderActionsLayout::HeaderFull
    } else if available_width >= compact_width + margin {
        HeaderActionsLayout::HeaderCompact
    } else {
        HeaderActionsLayout::BelowHeader
    }
}

/// Decides whether action buttons placed below the request line should use
/// short labels to stay on one row.
fn use_compact_action_labels(available_width: f32, full_width: f32) -> bool {
    available_width < full_width
}

/// Edit and Resend, Copy as cURL, and (for HLS playlists) HLS media, laid out
/// right to left in the pane header, or left to right under the request line
/// when the header is too narrow. When `compact` is true, short labels are
/// shown while tooltips and accessibility names keep the full labels.
fn header_actions(
    ui: &mut egui::Ui,
    record: &Exchange,
    lang: Language,
    compact: bool,
    actions: &mut Vec<AppAction>,
) {
    controls::ghost_style(ui);
    let resend = |ui: &mut egui::Ui, actions: &mut Vec<AppAction>| {
        let full_label = lang.shared().edit_and_resend;
        let visible_label = if compact {
            lang.shared().edit_and_resend_compact
        } else {
            full_label
        };
        let button = controls::ghost(visible_label, Layout::PANE_BUTTON_HEIGHT);
        let enabled = record.source() != CaptureSource::Connect;
        let response = ui.add_enabled(enabled, button);
        if compact {
            ui.ctx().accesskit_node_builder(response.id, |node| {
                node.set_label(full_label);
            });
        }
        let response = response
            .on_disabled_hover_text(domain::replay_error(lang, &ReplayError::ConnectTunnel));
        let response = if compact {
            response.on_hover_text(full_label)
        } else {
            response
        };
        if response.clicked() {
            actions.push(AppAction::OpenReplay(record.id()));
        }
    };
    let copy = |ui: &mut egui::Ui, actions: &mut Vec<AppAction>| {
        if copy_curl::copy_button_labeled(ui, record, lang, compact).clicked() {
            actions.push(AppAction::CopyCurl(record.id()));
        }
    };
    let hls = |ui: &mut egui::Ui, actions: &mut Vec<AppAction>| {
        if !http_inspector_app::hls::is_hls_playlist_record(record) {
            return;
        }
        if media_action_button(
            ui,
            lang.detail().hls_media,
            lang.detail().hls_media_compact,
            compact,
        ) {
            actions.push(AppAction::OpenMedia(MediaKind::Hls, record.id()));
        }
    };
    let dash = |ui: &mut egui::Ui, actions: &mut Vec<AppAction>| {
        if !http_inspector_app::dash::is_dash_manifest_record(record) {
            return;
        }
        if media_action_button(
            ui,
            lang.detail().dash_media,
            lang.detail().dash_media_compact,
            compact,
        ) {
            actions.push(AppAction::OpenMedia(MediaKind::Dash, record.id()));
        }
    };
    if ui.layout().prefer_right_to_left() {
        dash(ui, actions);
        hls(ui, actions);
        copy(ui, actions);
        resend(ui, actions);
    } else {
        resend(ui, actions);
        copy(ui, actions);
        hls(ui, actions);
        dash(ui, actions);
    }
}

fn media_action_button(
    ui: &mut egui::Ui,
    full_label: &str,
    compact_label: &str,
    compact: bool,
) -> bool {
    let visible_label = if compact { compact_label } else { full_label };
    let response = ui.add(controls::ghost(visible_label, Layout::PANE_BUTTON_HEIGHT));
    if compact {
        ui.ctx().accesskit_node_builder(response.id, |node| {
            node.set_label(full_label);
        });
    }
    let response = if compact {
        response.on_hover_text(full_label)
    } else {
        response
    };
    response.clicked()
}

/// Width the header actions need, so the header and summary row can tell
/// whether full or short labels fit.
fn header_actions_width(ui: &egui::Ui, record: &Exchange, lang: Language, compact: bool) -> f32 {
    let resend_label = if compact {
        lang.shared().edit_and_resend_compact
    } else {
        lang.shared().edit_and_resend
    };
    let copy_label = if compact {
        copy_curl::copy_label_compact(lang)
    } else {
        copy_curl::copy_label(lang)
    };
    let mut width: f32 = [resend_label, copy_label]
        .iter()
        .map(|label| controls::button_width(ui, label) + ui.spacing().item_spacing.x)
        .sum();
    if http_inspector_app::hls::is_hls_playlist_record(record) {
        let hls_label = if compact {
            lang.detail().hls_media_compact
        } else {
            lang.detail().hls_media
        };
        width += controls::button_width(ui, hls_label) + ui.spacing().item_spacing.x;
    }
    if http_inspector_app::dash::is_dash_manifest_record(record) {
        let dash_label = if compact {
            lang.detail().dash_media_compact
        } else {
            lang.detail().dash_media
        };
        width += controls::button_width(ui, dash_label) + ui.spacing().item_spacing.x;
    }
    width
}

/// The outcome and, for a resent request, a link to the original. Holds the
/// header actions too when the header has no room for them.
fn summary_row(
    ui: &mut egui::Ui,
    record: &Exchange,
    actions_in_header: bool,
    lang: Language,
    actions: &mut Vec<AppAction>,
) {
    ui.horizontal_wrapped(|ui| {
        let (status, tone) = outcome_view::detail_status(record, lang);
        ui.label(
            egui::RichText::new(status)
                .font(fonts::data())
                .color(Palette::of(ui).status(tone)),
        );
        if !actions_in_header {
            let full_width = header_actions_width(ui, record, lang, false);
            let remaining = ui.available_rect_before_wrap().width();
            let compact = use_compact_action_labels(remaining, full_width);
            if compact && remaining < header_actions_width(ui, record, lang, true) {
                ui.end_row();
            }
            header_actions(ui, record, lang, compact, actions);
        }
        if let Some(original) = record.replay_of()
            && ui.link(replay_link(original, lang)).clicked()
        {
            actions.push(AppAction::OpenOriginal(original));
        }
    });
}

/// The method in `text.secondary` and the URL in monospace `text.primary`,
/// with URL matches of the active search marked.
fn request_line(
    ui: &mut egui::Ui,
    record: &Exchange,
    search: Option<&Query>,
    lang: Language,
    actions: &mut Vec<AppAction>,
) {
    let request = record.request();
    let palette = Palette::of(ui);
    let font = fonts::data();
    let mut job = egui::text::LayoutJob::default();
    job.append(
        request.method().as_str(),
        0.0,
        egui::TextFormat::simple(font.clone(), palette.secondary),
    );
    let target = match search.filter(|query| query.scope.covers_url()) {
        Some(query) => highlight::plain(
            request.target(),
            &query.terms,
            font,
            palette.text,
            MatchColors::for_theme(ui.ctx().theme()),
        ),
        None => egui::text::LayoutJob::simple_singleline(
            request.target().to_owned(),
            font,
            palette.text,
        ),
    };
    let offset = job.text.len();
    job.text.push_str(&target.text);
    for (index, mut section) in target.sections.into_iter().enumerate() {
        section.byte_range = egui::text::ByteIndex(section.byte_range.start.0 + offset)
            ..egui::text::ByteIndex(section.byte_range.end.0 + offset);
        if index == 0 {
            section.leading_space = Space::SM;
        }
        job.sections.push(section);
    }
    job.wrap.max_width = ui.available_width();
    ui.add(egui::Label::new(job).wrap().sense(egui::Sense::click()))
        .context_menu(|ui| {
            if ui.button(lang.detail().copy_url).clicked() {
                actions.push(AppAction::CopyText(request.target().to_owned()));
                ui.close();
            }
        });
}

/// Link to the request a replay was sent from. Links keep the text color
/// and are told apart by their underline.
fn replay_link(original: RecordId, lang: Language) -> egui::RichText {
    egui::RichText::new(i18n::detail::replay_of(lang, original.value())).underline()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_actions_layout_boundary_values() {
        let full = 200.0;
        let compact = 120.0;
        let margin = 16.0;

        assert_eq!(
            decide_header_actions_layout(full + margin, full, compact, margin),
            HeaderActionsLayout::HeaderFull
        );
        assert_eq!(
            decide_header_actions_layout(full + margin - 0.5, full, compact, margin),
            HeaderActionsLayout::HeaderCompact
        );
        assert_eq!(
            decide_header_actions_layout(compact + margin, full, compact, margin),
            HeaderActionsLayout::HeaderCompact
        );
        assert_eq!(
            decide_header_actions_layout(compact + margin - 0.5, full, compact, margin),
            HeaderActionsLayout::BelowHeader
        );
    }

    #[test]
    fn summary_row_compact_boundary_values() {
        let full = 200.0;

        assert!(!use_compact_action_labels(full, full));
        assert!(!use_compact_action_labels(full + 1.0, full));
        assert!(use_compact_action_labels(full - 0.5, full));
        assert!(use_compact_action_labels(0.0, full));
    }
}
