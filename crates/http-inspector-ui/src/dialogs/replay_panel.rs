//! Manual replay editor. Sensitive inputs live only as long as the editor.
use crate::AppAction;
use crate::detail::detail_view::BodyControls;
use crate::detail::replay_response::ResponseInspector;
use crate::i18n::{self, Language, domain};
use crate::style::{fonts, theme::Palette, tokens::Layout};
use crate::workbench::field::{self as input, Field};
use crate::workbench::{chrome, controls};
use eframe::egui;
use http_inspector_app::analysis::filter::RecordList;
use http_inspector_app::capture::Capture;
use http_inspector_app::replay::{
    ReplayBodyFileError, ReplayDraft, ReplayError, ReplayField, ReplayTask,
};

use http_inspector_app::exchange::{
    BodySide, Exchange, Outcome, RecordId, http_semantics::is_sensitive_header,
};

use std::path::Path;

mod body_view;
mod pairs;
mod request;
mod summary;

use crate::i18n::dialogs::replay::{PairKind, remove_row_label, send_row_label};
use body_view::BodyView;
use pairs::PairTable;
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum RequestTab {
    Headers,
    Query,
    Cookies,
    Body,
}

pub(crate) struct ReplayView<'a> {
    pub(crate) proxy_running: bool,
    pub(crate) records: &'a RecordList<Exchange>,
    pub(crate) body_controls: BodyControls<'a>,
    pub(crate) lang: Language,
}

pub(crate) struct ReplayPanel {
    request_tab: RequestTab,
    response: ResponseInspector,
    response_share: f32,
    narrow_side: BodySide,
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
            request_tab: RequestTab::Headers,
            response: ResponseInspector::default(),
            response_share: 0.5,
            narrow_side: BodySide::Request,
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

    /// Leave the comparison or the narrow response without discarding edits
    /// or cancelling the running request by closing its editor.
    pub(crate) const fn back(&mut self) {
        if self.compare {
            self.compare = false;
        } else {
            self.narrow_side = BodySide::Request;
        }
    }

    pub(crate) fn original_id(&self) -> RecordId {
        self.draft.original.id()
    }

    pub(crate) fn show(
        &mut self,
        context: &egui::Context,
        view: &ReplayView<'_>,
    ) -> Vec<AppAction> {
        let lang = view.lang;
        let mut actions = Vec::new();
        let mut open = true;
        let viewport = context.content_rect();
        let max_width = Layout::REPLAY_WIDTH.fit(viewport.width());
        let max_height = Layout::REPLAY_HEIGHT.fit(viewport.height());
        // A queued send has no exchange yet. Never fill that gap with an older replay.
        let result = self
            .task
            .as_ref()
            .map_or_else(
                || {
                    view.records
                        .iter()
                        .rev()
                        .find(|item| item.replay_of() == Some(self.original_id()))
                },
                ReplayTask::exchange,
            )
            .cloned();
        egui::Window::new(lang.shared().edit_and_resend)
            .id(egui::Id::unique("edit-and-resend"))
            .open(&mut open)
            .default_rect(egui::Rect::from_center_size(
                viewport.center(),
                Layout::REPLAY_DIALOG.min(egui::vec2(max_width, max_height)),
            ))
            .collapsible(false)
            .min_width(Layout::MIN_TABLE_WIDTH.min(max_width))
            .max_width(max_width)
            .max_height(max_height)
            .show(context, |ui| {
                ui.spacing_mut().interact_size.y = Layout::PANE_BUTTON_HEIGHT;
                egui::Panel::bottom("replay-actions")
                    .resizable(false)
                    .frame(
                        egui::Frame::NONE
                            .fill(Palette::of(ui).surfaces.chrome)
                            .inner_margin(Layout::PANE_ROW_MARGIN),
                    )
                    .show(ui, |ui| {
                        self.send_ui(ui, view.proxy_running, result.is_some(), lang, &mut actions);
                    });
                if self.compare
                    && let Some(record) = result.as_ref()
                {
                    egui::ScrollArea::vertical()
                        .id_salt("replay-compare")
                        .auto_shrink([false, false])
                        .show(ui, |ui| self.comparison_ui(ui, record, lang));
                } else {
                    self.panes(ui, view, result.as_ref(), &mut actions);
                }
            });
        self.response.finish_frame();
        if !open {
            actions.push(AppAction::Replay(ReplayAction::Close));
        }
        actions
    }

    fn panes(
        &mut self,
        ui: &mut egui::Ui,
        view: &ReplayView<'_>,
        result: Option<&Exchange>,
        actions: &mut Vec<AppAction>,
    ) {
        let lang = view.lang;
        if ui.available_width() >= Layout::STACKED_LAYOUT_MAX_WIDTH {
            let mut share = self.response_share;
            crate::app::split_panes(
                ui,
                ui.available_height(),
                &mut share,
                ("replay-panes", "split", "request", "response"),
                lang,
                |left, right| {
                    self.request_ui(left, lang, actions);
                    self.response_ui(right, view, result, actions);
                },
            );
            self.response_share = share;
        } else {
            chrome::pane_header(ui, "replay-side", |ui| {
                controls::tab_list(ui, lang.shared().edit_and_resend, |ui| {
                    for (side, label) in [
                        (BodySide::Request, lang.shared().request),
                        (BodySide::Response, lang.shared().response),
                    ] {
                        if controls::text_tab(ui, self.narrow_side == side, label).clicked() {
                            self.narrow_side = side;
                        }
                    }
                });
            });
            if self.narrow_side == BodySide::Response {
                self.response_ui(ui, view, result, actions);
            } else {
                self.request_ui(ui, lang, actions);
            }
        }
    }

    fn response_ui(
        &mut self,
        ui: &mut egui::Ui,
        view: &ReplayView<'_>,
        result: Option<&Exchange>,
        actions: &mut Vec<AppAction>,
    ) {
        if let Some(record) = result {
            self.response
                .show(ui, record, view.body_controls, view.lang, actions);
        } else {
            let lang = view.lang;
            let state = match &self.task {
                None => lang.replay().send_to_compare.to_owned(),
                Some(task) if task.is_finished() => {
                    crate::requests::outcome_view::outcome_text(&Outcome::Cancelled, lang).0
                }
                Some(_) => lang.replay().tooltips.sending.to_owned(),
            };
            ui.centered_and_justified(|ui| {
                ui.label(egui::RichText::new(state).color(Palette::of(ui).secondary));
            });
        }
    }

    fn send_ui(
        &mut self,
        ui: &mut egui::Ui,
        proxy_running: bool,
        has_result: bool,
        lang: Language,
        actions: &mut Vec<AppAction>,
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
                    controls::primary(ui, text.send),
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
                actions.push(AppAction::Replay(ReplayAction::Send));
            }
            if running && ui.button(lang.shared().cancel).clicked() {
                actions.push(AppAction::Replay(ReplayAction::Cancel));
            }
            if ui.button(text.reset_to_original).clicked() {
                actions.push(AppAction::Replay(ReplayAction::Reset));
            }
            controls::ghost_scope(ui, |ui| {
                if ui
                    .add_enabled_ui(has_result, |ui| {
                        controls::ghost_toggle(
                            ui,
                            self.compare,
                            text.compare_with_original,
                            Layout::PANE_BUTTON_HEIGHT,
                        )
                    })
                    .inner
                    .on_disabled_hover_text(text.send_to_compare)
                    .clicked()
                {
                    self.compare = !self.compare;
                }
            });
            ui.label(
                egui::RichText::new(i18n::dialogs::replay::original_label(
                    lang,
                    self.original_id().value(),
                ))
                .font(fonts::status())
                .color(Palette::of(ui).secondary),
            );
        });
        if let Some(error) = &self.error {
            crate::style::indicator::dot_label(
                ui,
                crate::style::tokens::Tone::Danger,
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
                    self.narrow_side = BodySide::Response;
                    self.compare = false;
                    self.response = ResponseInspector::default();
                    self.error = None;
                    self.confirmed = false;
                }
                Some(Err(error)) => {
                    self.narrow_side = BodySide::Request;
                    self.compare = false;
                    if matches!(error, ReplayError::IncompleteCapture) {
                        self.request_tab = RequestTab::Body;
                    }
                    self.error = Some(ReplayPanelError::Replay(error));
                }
                None => self.error = Some(ReplayPanelError::Replay(ReplayError::ProxyNotRunning)),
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
                    self.confirmed = false;
                    self.error = None;
                    self.compare = false;
                    self.narrow_side = BodySide::Request;
                    self.query = PairTable::default();
                    self.form = PairTable::default();
                    self.cookies.clear();
                }
                Err(error) => self.error = Some(ReplayPanelError::Replay(error)),
            },
            ReplayAction::Close => {}
        }
    }

    fn comparison_ui(&self, ui: &mut egui::Ui, result: &Exchange, lang: Language) {
        let original = &self.draft.original;
        let before = summary(original, lang);
        let after = summary(result, lang);
        ui.columns(2, |columns| {
            for (column, (record, text, other)) in columns
                .iter_mut()
                .zip([(original, &before, &after), (result, &after, &before)])
            {
                chrome::pane_header(column, "comparison", |ui| {
                    ui.label(
                        egui::RichText::new(format!(
                            "#{} · {:.1} ms",
                            record.id().value(),
                            record.elapsed().as_secs_f64() * 1000.0
                        ))
                        .font(fonts::data()),
                    );
                });
                let mut other_lines = other.lines();
                let palette = Palette::of(column);
                for line in text.lines() {
                    let color = if other_lines.next() == Some(line) {
                        palette.text
                    } else {
                        palette.warning
                    };
                    column.add(
                        egui::Label::new(
                            egui::RichText::new(line).font(fonts::data()).color(color),
                        )
                        .wrap(),
                    );
                }
            }
        });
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
