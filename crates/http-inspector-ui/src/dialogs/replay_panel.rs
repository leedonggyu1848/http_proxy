//! Manual replay editor. Sensitive inputs live only as long as the editor.
use crate::i18n::{self, Language, domain};
use crate::style::{theme::Palette, tokens::Layout};
use crate::workbench::field::{self as input, Field};
use eframe::egui;
use http_inspector_app::capture::Capture;
use http_inspector_app::content::{detect, format::BodyFormat};
use http_inspector_app::exchange::MediaType;
use http_inspector_app::replay::{
    ReplayBodyFileError, ReplayDraft, ReplayError, ReplayField, ReplayTask,
};

use http_inspector_app::exchange::{Exchange, RecordId, http_semantics::is_sensitive_header};

use std::path::Path;

mod body_view;
mod pairs;
mod summary;

use crate::i18n::dialogs::replay::{PairKind, remove_row_label, send_row_label};
use body_view::BodyView;
use pairs::{PairSyntax, PairTable, edit_query};
use summary::summary;

/// Bodies above this size are summarized instead of laid out in the text editor.
use http_inspector_ui_model::replay::EDITABLE_BODY_BYTES;

#[derive(Clone, Copy)]
pub(crate) enum ReplayAction {
    LoadBody,
    Send,
    Cancel,
    Reset,
    Close,
}

enum ReplayPanelError {
    Replay(ReplayError),
    BodyFile(ReplayBodyFileError),
}

impl ReplayPanelError {
    fn localized(&self, lang: Language) -> String {
        match self {
            Self::Replay(err) => domain::replay_error(lang, err),
            Self::BodyFile(err) => domain::replay_body_file_error(lang, err),
        }
    }
}

pub(crate) struct ReplayPanel {
    draft: ReplayDraft,
    task: Option<ReplayTask>,
    error: Option<ReplayPanelError>,
    confirmed: bool,
    skip_confirmation: bool,
    file: String,
    /// Where the current body came from, when it was loaded from a file.
    body_source: Option<String>,
    body: BodyView,
    compare: bool,
    query: PairTable,
    cookies: Vec<PairTable>,
    form: PairTable,
}

impl ReplayPanel {
    pub(crate) fn new(original: Exchange) -> Result<Self, ReplayError> {
        let draft = ReplayDraft::new(original)?;
        Ok(Self {
            body: BodyView::new(&draft.body),
            draft,
            task: None,
            error: None,
            confirmed: false,
            skip_confirmation: false,
            file: String::new(),
            body_source: None,
            compare: false,
            query: PairTable::default(),
            cookies: Vec::new(),
            form: PairTable::default(),
        })
    }

    pub(crate) fn original_id(&self) -> RecordId {
        self.draft.original.id()
    }

    pub(crate) fn show(
        &mut self,
        context: &egui::Context,
        proxy_running: bool,
        latest: Option<&Exchange>,
        lang: Language,
    ) -> Vec<ReplayAction> {
        let mut actions = Vec::new();
        let mut open = true;
        let viewport = context.content_rect();
        let max_width = Layout::REPLAY_WIDTH.fit(viewport.width());
        let max_height = Layout::REPLAY_HEIGHT.fit(viewport.height());
        egui::Window::new(lang.shared().edit_and_resend)
            .id(egui::Id::unique("edit-and-resend"))
            .open(&mut open)
            .default_width(Layout::REPLAY_DIALOG.x.min(max_width))
            .default_height(Layout::REPLAY_DIALOG.y.min(max_height))
            .max_width(max_width)
            .max_height(max_height)
            .show(context, |ui| {
                ui.spacing_mut().interact_size.y = Layout::PANE_BUTTON_HEIGHT;
                egui::Panel::bottom("replay-actions")
                    .resizable(false)
                    .frame(egui::Frame::NONE.inner_margin(egui::Margin {
                        top: Layout::PANE_ROW_MARGIN.top,
                        ..Default::default()
                    }))
                    .show(ui, |ui| self.send_ui(ui, proxy_running, lang, &mut actions));
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        self.contents(ui, lang, &mut actions);
                        self.comparison_ui(ui, latest, lang);
                    });
            });
        if !open {
            actions.push(ReplayAction::Close);
        }
        actions
    }

    fn contents(&mut self, ui: &mut egui::Ui, lang: Language, actions: &mut Vec<ReplayAction>) {
        let text = lang.replay();
        let orig_id = self.draft.original.id().value();
        ui.label(i18n::dialogs::replay::original_label(lang, orig_id));
        ui.horizontal(|ui| {
            egui::ComboBox::from_id_salt("replay-method")
                .selected_text(&self.draft.method)
                .show_ui(ui, |ui| {
                    for method in ["GET", "HEAD", "POST", "PUT", "PATCH", "DELETE", "OPTIONS"] {
                        ui.selectable_value(&mut self.draft.method, method.to_owned(), method);
                    }
                });
            let url_width = Layout::REPLAY_URL_WIDTH.fit(ui.available_width());
            let _ = input::single_line(
                ui,
                &mut self.draft.url,
                Field::new(url_width).hint("URL").monospace(),
                |_| {},
            );
        });
        self.query_ui(ui, lang);
        ui.checkbox(&mut self.draft.automatic_host, text.update_host_from_url);
        ui.strong(text.headers)
            .on_hover_text(text.tooltips.headers_hint);
        fields(ui, &mut self.draft.headers, lang);
        ui.collapsing(text.cookies, |ui| {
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
            if ui.button(text.add_cookie_header).clicked() {
                self.draft.headers.push(ReplayField {
                    enabled: true,
                    name: "cookie".to_owned(),
                    value: String::new(),
                });
            }
        });
        self.body_ui(ui, lang, actions);
    }

    fn query_ui(&mut self, ui: &mut egui::Ui, lang: Language) {
        let text = lang.replay();
        ui.collapsing(text.query_params, |ui| {
            edit_query(&mut self.draft.url, |query| {
                self.query
                    .show(ui, query, PairSyntax::UrlEncoded, PairKind::Query, lang)
            });
        });
    }

    fn body_ui(&mut self, ui: &mut egui::Ui, lang: Language, actions: &mut Vec<ReplayAction>) {
        let text = lang.replay();
        ui.strong(text.body);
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
                    ui.colored_label(crate::style::theme::Palette::of(ui).warning, error);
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
                actions.push(ReplayAction::LoadBody);
            }
        });
        if self.draft.body_missing {
            ui.colored_label(
                crate::style::theme::Palette::of(ui).warning,
                text.capture_incomplete_warning,
            );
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

    fn send_ui(
        &mut self,
        ui: &mut egui::Ui,
        proxy_running: bool,
        lang: Language,
        actions: &mut Vec<ReplayAction>,
    ) {
        let text = lang.replay();
        if self.draft.needs_confirmation() && !self.skip_confirmation {
            ui.checkbox(&mut self.confirmed, text.confirm_state_change);
            if self.confirmed {
                ui.checkbox(&mut self.skip_confirmation, text.skip_confirmation);
            }
        }
        let running = self.task.as_ref().is_some_and(|task| !task.is_finished());
        ui.horizontal_wrapped(|ui| {
            let approved =
                !self.draft.needs_confirmation() || self.confirmed || self.skip_confirmation;
            if ui
                .add_enabled(
                    !running && approved && proxy_running,
                    egui::Button::new(text.send),
                )
                .on_disabled_hover_text(if !proxy_running {
                    text.tooltips.start_proxy_first
                } else if running {
                    text.tooltips.sending
                } else {
                    text.confirm_state_change
                })
                .clicked()
            {
                actions.push(ReplayAction::Send);
            }
            if running && ui.button(lang.shared().cancel).clicked() {
                actions.push(ReplayAction::Cancel);
            }
            if ui.button(text.reset_to_original).clicked() {
                actions.push(ReplayAction::Reset);
            }
            ui.checkbox(&mut self.compare, text.compare_with_original);
        });
        if let Some(error) = &self.error {
            ui.colored_label(
                crate::style::theme::Palette::of(ui).error,
                error.localized(lang),
            );
        }
    }

    pub(crate) fn apply(&mut self, action: ReplayAction, capture: &Capture) {
        match action {
            ReplayAction::LoadBody => match self.draft.load_body_file(Path::new(&self.file)) {
                Ok(()) => {
                    self.body = BodyView::new(&self.draft.body);
                    self.body_source = Some(self.file.clone());
                    self.error = None;
                }
                Err(error) => self.error = Some(ReplayPanelError::BodyFile(error)),
            },
            ReplayAction::Send => match capture.replay(&self.draft) {
                Some(Ok(task)) => {
                    self.task = Some(task);
                    self.error = None;
                    self.confirmed = false;
                }
                Some(Err(error)) => self.error = Some(ReplayPanelError::Replay(error)),
                None => {}
            },
            ReplayAction::Cancel => {
                if let Some(task) = &self.task {
                    task.cancel();
                }
            }
            ReplayAction::Reset => match ReplayDraft::new(self.draft.original.clone()) {
                Ok(draft) => {
                    self.body = BodyView::new(&draft.body);
                    self.body_source = None;
                    self.draft = draft;
                }
                Err(error) => self.error = Some(ReplayPanelError::Replay(error)),
            },
            ReplayAction::Close => {}
        }
    }

    fn comparison_ui(&self, ui: &mut egui::Ui, latest: Option<&Exchange>, lang: Language) {
        if self.compare {
            let original = &self.draft.original;
            if let Some(result) = latest {
                ui.columns(2, |columns| {
                    for (column, record) in columns.iter_mut().zip([original, result]) {
                        column.strong(format!(
                            "#{} · {:.1} ms",
                            record.id().value(),
                            record.elapsed().as_secs_f64() * 1000.0
                        ));
                        let original_text = summary(
                            if record.id() == original.id() {
                                result
                            } else {
                                original
                            },
                            lang,
                        );
                        let text = summary(record, lang);
                        for (index, line) in text.lines().enumerate() {
                            let changed = original_text.lines().nth(index) != Some(line);
                            column.colored_label(
                                if changed {
                                    crate::style::theme::Palette::of(column).warning
                                } else {
                                    Palette::of(column).text
                                },
                                line,
                            );
                        }
                    }
                });
            } else {
                ui.label(lang.replay().send_to_compare);
            }
        }
    }
}

impl Drop for ReplayPanel {
    fn drop(&mut self) {
        if let Some(task) = &self.task {
            task.cancel();
        }
    }
}

fn pair_input_widths(ui: &egui::Ui) -> (f32, f32) {
    let controls_width = ui
        .spacing()
        .item_spacing
        .x
        .mul_add(3.0, Layout::REPLAY_PAIR_CONTROL_WIDTH);
    let inputs = (ui.available_width() - controls_width).max(Layout::REPLAY_PAIR_MIN_WIDTH);
    let name_width = Layout::REPLAY_PAIR_LABEL_WIDTH.fit(inputs * 0.36);
    let value_width = (inputs - name_width).max(Layout::REPLAY_PAIR_MIN_VALUE);
    (name_width, value_width)
}

/// Send checkbox with a visible-label-free accessible name naming its row.
fn row_toggle(
    ui: &mut egui::Ui,
    enabled: &mut bool,
    kind: PairKind,
    name: &str,
    index: usize,
    lang: Language,
) -> bool {
    let label = send_row_label(lang, kind, name, index + 1);
    let response = ui
        .checkbox(enabled, "")
        .on_hover_text(lang.replay().tooltips.send_toggle_hint);
    let checked = *enabled;
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::CheckBox, true, checked, label.clone())
    });
    response.changed()
}

/// Remove button whose tooltip and accessible name identify its row.
fn row_remove(ui: &mut egui::Ui, kind: PairKind, name: &str, index: usize, lang: Language) -> bool {
    let label = remove_row_label(lang, kind, name, index + 1);
    let response = ui.button("−").on_hover_text(label.clone());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label.clone()));
    response.clicked()
}

fn fields(ui: &mut egui::Ui, fields: &mut Vec<ReplayField>, lang: Language) {
    let text = lang.replay();
    let (name_width, value_width) = pair_input_widths(ui);
    let mut remove = None;
    for (index, field) in fields.iter_mut().enumerate() {
        ui.push_id(index, |ui| {
            ui.horizontal(|ui| {
                let _ = row_toggle(
                    ui,
                    &mut field.enabled,
                    PairKind::Header,
                    &field.name,
                    index,
                    lang,
                );
                let _ = input::single_line(
                    ui,
                    &mut field.name,
                    Field::new(name_width).hint(text.name_hint).monospace(),
                    |_| {},
                );
                let _ = input::single_line(
                    ui,
                    &mut field.value,
                    Field::new(value_width)
                        .hint(text.value_hint)
                        .monospace()
                        .password(is_sensitive_header(&field.name)),
                    |_| {},
                );
                if row_remove(ui, PairKind::Header, &field.name, index, lang) {
                    remove = Some(index);
                }
            });
        });
    }
    if let Some(index) = remove {
        fields.remove(index);
    }
    if ui.button(text.add_header).clicked() {
        fields.push(ReplayField {
            enabled: true,
            name: String::new(),
            value: String::new(),
        });
    }
}

#[cfg(test)]
mod tests;
