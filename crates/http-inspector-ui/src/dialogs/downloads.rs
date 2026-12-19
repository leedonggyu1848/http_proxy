//! The manager keeps running when the downloads window is closed.

mod selection;
mod settings;
mod table;

use std::collections::HashSet;

use eframe::egui;
use http_inspector_app::dash::DashDownloadOutcome;
use http_inspector_app::hls::HlsDownloadOutcome;
use http_inspector_app::media::{DownloadDeletion, FileError, Job, JobId, MediaManager, Status};
use http_inspector_app::settings::{DownloadMode, Settings};

use super::background_task::{BackgroundTask, TaskPoll};
use super::manual_auth::{ManualInput, ManualScope};
use super::result_notice::{self, ResultNotice};
use crate::i18n::{Language, domain};
use crate::style::theme::Palette;
use crate::style::tokens::{Layout, Space, Tone};
use crate::workbench::{chrome, controls};

use selection::Selection;
use settings::Draft;
use table::Filter;

#[derive(Clone, Copy)]
pub(crate) enum Action {
    RemoveHistory,
    ConfirmDelete,
    Toggle,
    Settings,
    Browse,
    SaveSettings,
    DiscardSettings,
    Mode(DownloadMode),
    Dismiss,
    Pause(JobId, bool),
    Stop(JobId),
    Cancel(JobId),
    Retry(JobId),
    Authenticate(JobId),
    Open(JobId, bool),
}

pub(crate) struct Downloads {
    pub(crate) manager: MediaManager,
    settings: Settings,
    draft: Option<Draft>,
    visible: bool,
    filter: Filter,
    selected: Selection,
    confirmation: Option<DownloadDeletion>,
    deleting: Option<BackgroundTask<(HashSet<JobId>, bool)>>,
    delete_failed: bool,
    auth: ManualInput,
    notice: Option<ResultNotice<JobId>>,
    opening: Option<BackgroundTask<()>>,
    open_failed: bool,
}

impl Downloads {
    pub(crate) fn new(settings: Settings) -> Self {
        Self {
            manager: MediaManager::new(settings.media_downloads()),
            settings,
            draft: None,
            visible: false,
            filter: Filter::All,
            selected: Selection::default(),
            confirmation: None,
            deleting: None,
            delete_failed: false,
            auth: ManualInput::default(),
            notice: None,
            opening: None,
            open_failed: false,
        }
    }

    pub(crate) const fn visible(&self) -> bool {
        self.visible
    }

    pub(crate) fn close(&mut self) {
        self.visible = false;
        self.draft = None;
        self.select(None);
    }

    pub(crate) fn back(&mut self) {
        if self.draft.take().is_none() {
            if self.selected.ids.is_empty() {
                self.close();
            } else {
                self.select(None);
            }
        }
    }

    fn select(&mut self, id: Option<JobId>) {
        self.confirmation = None;
        self.selected.set(id);
        self.auth.clear();
    }

    pub(crate) fn reset(&mut self) {
        self.manager.reset();
        self.select(None);
        self.notice = None;
    }

    pub(crate) fn poll(&mut self) {
        self.manager.poll();
        if let Some(task) = &self.deleting {
            match task.poll() {
                TaskPoll::Pending => (),
                TaskPoll::Ready(Ok((removed, failed))) => {
                    self.manager.remove_history(&removed);
                    self.delete_failed = failed;
                    self.deleting = None;
                }
                TaskPoll::Ready(Err(_)) | TaskPoll::Disconnected => {
                    self.delete_failed = true;
                    self.deleting = None;
                }
            }
        }
        result_notice::expire(&mut self.notice);
        if let Some(id) = self.manager.take_notice()
            && let Some(job) = self.manager.job(id)
            && (!self.visible || self.draft.is_some() || !self.filter.matches(job.status()))
        {
            self.notice = Some(ResultNotice::new(id, is_failure(job.status())));
        }
        if let Some(opening) = &self.opening {
            match opening.poll() {
                TaskPoll::Pending => (),
                TaskPoll::Ready(Ok(())) => self.opening = None,
                TaskPoll::Ready(Err(_)) | TaskPoll::Disconnected => {
                    self.opening = None;
                    self.open_failed = true;
                }
            }
        }
    }

    pub(crate) fn has_notice(&self) -> bool {
        self.delete_failed || self.open_failed || self.notice_job().is_some()
    }

    fn notice_job(&self) -> Option<(&ResultNotice<JobId>, &Job)> {
        let notice = self.notice.as_ref()?;
        let job = self.manager.job(*notice.body())?;
        (!job.status().active()).then_some((notice, job))
    }

    pub(crate) fn notice(&self, ui: &mut egui::Ui, lang: Language) -> bool {
        if self.delete_failed {
            ui.label(lang.downloads().delete_failed);
            return ui.small_button(lang.shared().dismiss).clicked();
        }
        if self.open_failed {
            ui.label(lang.downloads().open_failed);
            return ui.small_button(lang.shared().dismiss).clicked();
        }
        self.notice_job().is_some_and(|(notice, job)| {
            let text = format!("{} · {}", job.name, status(job, lang));
            notice.show(
                ui,
                text,
                is_failure(job.status()).then_some(Tone::Danger),
                lang,
            )
        })
    }

    pub(crate) fn picked(&mut self, path: Option<&std::path::Path>) {
        if let Some(draft) = &mut self.draft {
            draft.picked(path);
        }
    }

    pub(crate) fn apply(
        &mut self,
        action: Action,
        ctx: &egui::Context,
        frame: &eframe::Frame,
        save: &mut super::save::SaveControls,
    ) {
        match action {
            Action::RemoveHistory => {
                self.manager.remove_history(&self.selected.ids);
                self.select(None);
            }
            Action::ConfirmDelete => {
                self.confirmation = Some(self.manager.plan_deletion(&self.selected.ids));
            }
            Action::Toggle if self.visible => self.close(),
            Action::Toggle => {
                self.visible = true;
                self.filter = Filter::All;
                let id = self.notice.take().map(|n| *n.body());
                self.select(id);
            }
            Action::Settings => {
                self.visible = true;
                self.auth.clear();
                self.draft = Some(Draft::new(self.manager.settings()));
            }
            Action::Mode(mode) => {
                self.auth.clear();
                let mut draft = Draft::new(self.manager.settings());
                draft.set_mode(mode);
                self.draft = Some(draft);
                self.save();
            }
            Action::Browse => {
                if let Some(draft) = &mut self.draft {
                    draft.browse(save, ctx, frame);
                }
            }
            Action::SaveSettings => self.save(),
            Action::DiscardSettings => self.draft = None,
            Action::Dismiss => {
                self.delete_failed = false;
                self.open_failed = false;
                self.notice = None;
            }
            Action::Pause(id, paused) => self.manager.pause(id, paused),
            Action::Stop(id) => self.manager.stop(id),
            Action::Cancel(id) => {
                self.auth.clear();
                self.manager.cancel(id);
            }
            Action::Retry(id) => {
                self.auth.clear();
                self.manager.retry(id);
            }
            Action::Authenticate(id) => {
                if self.selected.single() == Some(id)
                    && let Err(error) = self.manager.authenticate(id, self.auth.take_auth())
                {
                    self.auth.reject(error);
                }
            }
            Action::Open(id, folder) => {
                if let Some(job) = self.manager.job(id)
                    && (folder || job.file_format().is_none())
                    && let Some(path) = job.path()
                {
                    let path = if folder { &job.directory } else { path }.to_owned();
                    self.open_failed = false;
                    self.opening = Some(BackgroundTask::start("open-download", ctx, move || {
                        http_inspector_app::host::open_download(&path, folder)
                    }));
                }
            }
        }
    }

    fn save(&mut self) {
        if let Some(draft) = &mut self.draft
            && let Some(settings) = draft.save(&self.settings)
        {
            if !settings.notify {
                self.notice = None;
            }
            self.manager.configure(settings);
            self.draft = None;
        }
    }

    pub(crate) fn window(
        &mut self,
        ctx: &egui::Context,
        lang: Language,
        save: &super::save::SaveControls,
    ) -> Option<Action> {
        if !self.visible {
            return None;
        }
        let id = egui::ViewportId::from_hash_of("downloads");
        let builder = egui::ViewportBuilder::default()
            .with_title(lang.downloads().title)
            .with_inner_size(Layout::DOWNLOAD_WINDOW)
            .with_min_inner_size(Layout::MIN_WINDOW);
        ctx.show_viewport_immediate(id, builder, |ui, class| {
            let ctx = ui.ctx().clone();
            if class != egui::ViewportClass::EmbeddedWindow
                && ctx.input(|i| i.viewport().close_requested())
            {
                self.close();
                return None;
            }
            let shortcuts = self.confirmation.is_none()
                && !egui::Popup::is_any_open(&ctx)
                && ctx
                    .memory(egui::Memory::focused)
                    .is_none_or(|id| egui::TextEdit::load_state(&ctx, id).is_none());
            let action = self.show(ui, ui.available_height(), shortcuts, lang, save);
            if self.confirmation.is_some() {
                self.confirm_delete(&ctx, lang);
                return None;
            }
            if shortcuts
                && action.is_none()
                && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
            {
                self.back();
            }
            action
        })
    }

    fn confirm_delete(&mut self, ctx: &egui::Context, lang: Language) {
        let Some(files) = &self.confirmation else {
            return;
        };
        let count = files.paths().len();
        let text = lang.downloads();
        let modal = egui::Modal::new(egui::Id::unique("delete-downloads")).show(ctx, |ui| {
            ui.set_max_width(Layout::BODY_CONFIRM_WIDTH.fit(ctx.content_rect().width()));
            ui.label(format!("{} ({count})", text.confirm_delete));
            egui::ScrollArea::vertical()
                .max_height(Layout::PANE_HEADER_HEIGHT * 5.0)
                .show(ui, |ui| {
                    for path in files.paths() {
                        ui.add(egui::Label::new(path.display().to_string()).wrap());
                    }
                });
            ui.horizontal(|ui| {
                if ui.button(lang.shared().cancel).clicked() {
                    ui.close();
                }
                ui.button(text.delete_files).clicked()
            })
            .inner
        });
        if modal.should_close() {
            self.confirmation = None;
        } else if modal.inner
            && let Some(files) = self.confirmation.take()
        {
            self.deleting = Some(BackgroundTask::start("delete-downloads", ctx, move || {
                let removed = files.delete();
                let failed = removed.len() != count;
                Ok((removed, failed))
            }));
        }
    }

    fn show(
        &mut self,
        parent: &mut egui::Ui,
        height: f32,
        shortcuts: bool,
        lang: Language,
        save: &super::save::SaveControls,
    ) -> Option<Action> {
        let rect = chrome::allocate(parent, height);
        parent
            .painter()
            .rect_filled(rect, 0.0, Palette::of(parent).surfaces.pane);
        let mut child =
            parent.new_child(egui::UiBuilder::new().id_salt("downloads").max_rect(rect));
        let ui = &mut child;
        ui.shrink_clip_rect(rect);
        if let Some(draft) = &mut self.draft {
            return draft.show(ui, lang, save);
        }

        let header = chrome::pane_header(ui, "jobs", |ui| {
            if self.filter.tabs(ui, self.manager.jobs(), lang) {
                self.select(None);
            }
            self.mode_menu(ui, lang)
        });
        let jobs: Vec<_> = self
            .manager
            .jobs()
            .iter()
            .rev()
            .filter(|job| self.filter.matches(job.status()))
            .collect();
        let previous = self.selected.single();
        self.selected.retain_visible(&jobs);
        let selected = self
            .selected
            .single()
            .and_then(|id| jobs.iter().copied().find(|j| j.id == id));
        let details_height = selected.map_or(0.0, details_height);
        let (body, footer) = ui
            .available_rect_before_wrap()
            .split_top_bottom_at_y(rect.bottom() - details_height);
        let menu = table::show(
            ui,
            body,
            &jobs,
            &mut self.selected,
            table::Input {
                busy: self.deleting.is_some(),
                shortcuts,
            },
            lang,
        );
        let controls = selected.and_then(|job| {
            let mut child = ui.new_child(egui::UiBuilder::new().id_salt(job.id).max_rect(footer));
            child.shrink_clip_rect(footer);
            let actions = if job.status() == Status::Auth {
                self.auth.follow(job.origin.clone());
                auth_form(
                    &mut child,
                    job,
                    &mut self.auth,
                    self.manager.has_slot(),
                    lang,
                )
            } else {
                self.auth.clear();
                if let Some(message) = failure(job, lang) {
                    child.add(egui::Label::new(message).truncate());
                }
                None
            };
            actions.or_else(|| action_row(&mut child, job, self.opening.is_none(), lang))
        });
        if previous != self.selected.single() {
            self.auth.clear();
        }
        header.or(menu).or(controls)
    }

    fn mode_menu(&self, ui: &mut egui::Ui, lang: Language) -> Option<Action> {
        let text = lang.downloads();
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.add(controls::menu_item(text.preferences)).clicked() {
                return Some(Action::Settings);
            }
            let settings = self.manager.settings();
            let (full, playback) = match (settings.has_files(), settings.has_streams()) {
                (true, false) => (text.files_only, None),
                (true, true) => (text.files_and_full, Some(text.files_and_playback)),
                (false, _) => (text.full, Some(text.playback)),
            };
            let mode = match settings.mode {
                _ if !settings.enabled() => DownloadMode::Off,
                _ if playback.is_none() => DownloadMode::Full,
                mode => mode,
            };
            let label = match mode {
                DownloadMode::Off => text.off,
                DownloadMode::Full => full,
                DownloadMode::Playback => playback.unwrap_or(full),
            };
            let menu = controls::ghost_menu(
                ui,
                format!("{} · {label} ▼", text.automatic),
                Layout::PANE_BUTTON_HEIGHT,
                |ui| {
                    let mut next = mode;
                    for (value, label) in [
                        (DownloadMode::Off, Some(text.off)),
                        (DownloadMode::Full, Some(full)),
                        (DownloadMode::Playback, playback),
                    ] {
                        if let Some(label) = label
                            && ui.radio_value(&mut next, value, label).clicked()
                        {
                            ui.close();
                        }
                    }
                    (next != mode).then_some(Action::Mode(next))
                },
            );
            menu.inner.flatten()
        })
        .inner
    }
}

fn details_height(job: &Job) -> f32 {
    match job.status() {
        Status::Auth => Layout::PANE_HEADER_HEIGHT * 5.0,
        Status::Failed => Layout::PANE_HEADER_HEIGHT * 2.0,
        _ => Layout::PANE_HEADER_HEIGHT,
    }
}

fn auth_form(
    ui: &mut egui::Ui,
    job: &Job,
    auth: &mut ManualInput,
    free: bool,
    lang: Language,
) -> Option<Action> {
    let scope = ManualScope {
        id: "download-auth",
        invalid: lang.hls().manual_invalid,
        unavailable: if job.is_hls() {
            lang.hls().manual_unavailable
        } else {
            lang.dash().manual_unavailable
        },
    };
    egui::Frame::new()
        .inner_margin(Layout::PANE_ROW_MARGIN)
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = Space::XS;
            auth.show(ui, scope);
        });
    ui.horizontal(|ui| {
        let button = controls::menu_item(lang.downloads().authenticate);
        let clicked = ui.add_enabled(free && auth.is_shown(), button).clicked();
        if !free {
            ui.label(lang.downloads().busy);
        }
        clicked.then_some(Action::Authenticate(job.id))
    })
    .inner
}

fn action_row(ui: &mut egui::Ui, job: &Job, can_open: bool, lang: Language) -> Option<Action> {
    let text = lang.downloads();
    let id = job.id;
    chrome::band(
        ui,
        "job-actions",
        Layout::PANE_HEADER_HEIGHT,
        chrome::Edge::Top,
        chrome::Inset::PANE_HEADER,
        |ui| {
            let mut action = None;
            let mut button = |label: &str, cmd: Action, enabled: bool| {
                if ui
                    .add_enabled(enabled, controls::menu_item(label))
                    .clicked()
                {
                    action = Some(cmd);
                }
            };
            match job.status() {
                Status::Queued | Status::Running => {
                    button(text.pause, Action::Pause(id, true), true);
                }
                Status::Paused => button(text.resume, Action::Pause(id, false), true),
                Status::Recording => button(text.stop, Action::Stop(id), true),
                Status::Completed | Status::Partial => {
                    if job.file_format().is_none() {
                        button(text.open_file, Action::Open(id, false), can_open);
                    }
                    button(text.open_folder, Action::Open(id, true), can_open);
                }
                _ if job.can_retry() => button(text.retry, Action::Retry(id), true),
                _ => (),
            }
            if job.status() == Status::Recording {
                button(text.discard, Action::Cancel(id), true);
            } else if job.status() != Status::Cancelling
                && (job.status().active() || job.status() == Status::Auth)
            {
                button(lang.shared().cancel, Action::Cancel(id), true);
            }
            action
        },
    )
}

fn failure(job: &Job, lang: Language) -> Option<String> {
    if let Some(error) = job.file_error() {
        let text = lang.downloads();
        return Some(
            match error {
                FileError::Missing => text.missing_body,
                FileError::Decode => text.decode_failed,
                FileError::Space => text.no_space,
                FileError::Write => text.write_failed,
            }
            .to_owned(),
        );
    }
    if let Some(HlsDownloadOutcome::Failed(error)) = job.hls_outcome() {
        return Some(domain::hls_download_error(lang, error));
    }
    if let Some(DashDownloadOutcome::Failed(error)) = job.dash_outcome() {
        return Some(domain::dash_download_error(lang, error));
    }
    None
}

const fn is_failure(status: Status) -> bool {
    matches!(status, Status::Failed | Status::Incomplete | Status::Auth)
}

const fn status(job: &Job, lang: Language) -> &'static str {
    let text = lang.downloads();
    match job.status() {
        Status::Queued => lang.hls().seg_queued,
        Status::Running => lang.hls().phase_downloading,
        Status::Paused => text.paused,
        Status::Recording if job.live => text.recording,
        Status::Recording => text.collecting,
        Status::Cancelling => text.cancelling,
        Status::Auth => text.auth,
        Status::Failed => lang.shared().failed,
        Status::Cancelled => lang.hls().seg_cancelled,
        Status::Completed => lang.hls().seg_done,
        Status::Partial => text.partial,
        Status::Incomplete => text.incomplete,
    }
}
