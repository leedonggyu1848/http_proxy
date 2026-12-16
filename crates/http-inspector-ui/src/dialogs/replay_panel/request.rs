//! Editable request tabs. The method and URL remain visible while rows scroll.
use super::pairs::{PairSyntax, PairTable, edit_query};
use super::{EDITABLE_BODY_BYTES, PairKind, ReplayAction, ReplayPanel, RequestTab, fields};
use crate::AppAction;
use crate::i18n::{self, Language};
use crate::style::{
    fonts,
    theme::Palette,
    tokens::{Layout, Space},
};
use crate::workbench::{
    chrome, controls,
    field::{self as input, Field},
};
use eframe::egui;
use http_inspector_app::content::{detect, format::BodyFormat};
use http_inspector_app::exchange::MediaType;
use http_inspector_app::replay::ReplayField;

impl ReplayPanel {
    pub(super) fn request_ui(
        &mut self,
        ui: &mut egui::Ui,
        lang: Language,
        actions: &mut Vec<AppAction>,
    ) {
        let text = lang.replay();
        egui::Frame::new()
            .inner_margin(Layout::PANE_ROW_MARGIN)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    egui::ComboBox::from_id_salt("replay-method")
                        .selected_text(egui::RichText::new(&self.draft.method).font(fonts::data()))
                        .show_ui(ui, |ui| {
                            for method in
                                ["GET", "HEAD", "POST", "PUT", "PATCH", "DELETE", "OPTIONS"]
                            {
                                ui.selectable_value(
                                    &mut self.draft.method,
                                    method.to_owned(),
                                    method,
                                );
                            }
                        });
                    let width = Layout::REPLAY_URL_WIDTH.fit(ui.available_width());
                    let _ = input::single_line(
                        ui,
                        &mut self.draft.url,
                        Field::new(width).hint("URL").monospace(),
                        |_| {},
                    )
                    .accessible_name("URL");
                });
            });
        chrome::pane_header(ui, "replay-request-tabs", |ui| {
            controls::tab_list(ui, lang.shared().request, |ui| {
                for (tab, label) in [
                    (RequestTab::Headers, text.headers),
                    (RequestTab::Query, lang.detail().query),
                    (RequestTab::Cookies, text.cookies),
                    (RequestTab::Body, text.body),
                ] {
                    let mut response = controls::text_tab(ui, self.request_tab == tab, label);
                    if tab == RequestTab::Query {
                        response = response.on_hover_text(text.query_params);
                    } else if tab == RequestTab::Headers {
                        response = response.on_hover_text(text.tooltips.headers_hint);
                    }
                    if response.clicked() {
                        self.request_tab = tab;
                    }
                }
            });
        });
        egui::ScrollArea::vertical()
            .id_salt(("replay-request", self.request_tab))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                egui::Frame::new()
                    .inner_margin(Layout::REQUEST_LINE_MARGIN)
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = Space::XS;
                        match self.request_tab {
                            RequestTab::Headers => {
                                ui.checkbox(
                                    &mut self.draft.automatic_host,
                                    text.update_host_from_url,
                                );
                                fields(ui, &mut self.draft.headers, lang);
                            }
                            RequestTab::Query => edit_query(&mut self.draft.url, |query| {
                                self.query.show(
                                    ui,
                                    query,
                                    PairSyntax::UrlEncoded,
                                    PairKind::Query,
                                    lang,
                                )
                            }),
                            RequestTab::Cookies => self.cookies_ui(ui, lang),
                            RequestTab::Body => self.body_ui(ui, lang, actions),
                        }
                    });
            });
    }

    fn cookies_ui(&mut self, ui: &mut egui::Ui, lang: Language) {
        let is_cookie = |field: &ReplayField| field.name.eq_ignore_ascii_case("cookie");
        let count = self.draft.headers.iter().filter(|f| is_cookie(f)).count();
        self.cookies.resize_with(count, PairTable::default);
        let cookies = self.draft.headers.iter_mut().filter(|f| is_cookie(f));
        for (index, (field, table)) in cookies.zip(&mut self.cookies).enumerate() {
            ui.push_id(("cookie", index), |ui| {
                table.show(
                    ui,
                    &mut field.value,
                    PairSyntax::Cookie,
                    PairKind::Cookie,
                    lang,
                );
            });
        }
        if ui.button(lang.replay().add_cookie_header).clicked() {
            self.draft.headers.push(ReplayField {
                enabled: true,
                name: "cookie".to_owned(),
                value: String::new(),
            });
        }
    }

    pub(super) fn body_ui(
        &mut self,
        ui: &mut egui::Ui,
        lang: Language,
        actions: &mut Vec<AppAction>,
    ) {
        let text = lang.replay();
        let body_format = self
            .draft
            .headers
            .iter()
            .find(|field| field.enabled && field.name.eq_ignore_ascii_case("content-type"))
            .and_then(|field| MediaType::parse(&field.value))
            .and_then(|media_type| detect::from_content_type(Some(&media_type)))
            .map(|detection| detection.format);
        if body_format == Some(BodyFormat::Json) {
            match self.body.json_error(&self.draft.body) {
                None => {
                    ui.label(text.valid_json);
                }
                Some(error) => {
                    ui.colored_label(Palette::of(ui).warning, error);
                }
            }
        }
        let mut edited = false;
        if let Some(body_text) = &mut self.body.text {
            if body_format == Some(BodyFormat::Form) {
                ui.collapsing(text.form_fields, |ui| {
                    edited |=
                        self.form
                            .show(ui, body_text, PairSyntax::UrlEncoded, PairKind::Form, lang);
                });
            }
            edited |= input::multi_line(ui, body_text, 6).changed();
        } else {
            ui.label(self.non_editable_body_note(lang));
        }
        if edited && let Some(body_text) = &self.body.text {
            self.draft.body = body_text.clone().into();
            self.body.json = None;
            self.body_source = None;
        }
        ui.horizontal_wrapped(|ui| {
            let file_width = Layout::REPLAY_FILE_WIDTH.fit(ui.available_width());
            let _ = input::single_line(
                ui,
                &mut self.file,
                Field::new(file_width).hint(text.body_file_hint).monospace(),
                |_| {},
            );
            if ui.button(text.load_complete_body_file).clicked() {
                actions.push(AppAction::Replay(ReplayAction::LoadBody));
            }
        });
        if self.draft.body_missing {
            ui.colored_label(Palette::of(ui).warning, text.capture_incomplete_warning);
        }
    }

    fn non_editable_body_note(&self, lang: Language) -> String {
        i18n::dialogs::replay::body_summary(
            lang,
            self.draft.body.len(),
            EDITABLE_BODY_BYTES,
            self.body_source.as_deref(),
        )
    }
}
