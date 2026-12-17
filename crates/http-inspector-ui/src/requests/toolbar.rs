//! Toolbar controls, launch port choice, and clipboard actions.

use crate::app::state::{
    DashSessionError, HlsSessionError, MainView, RangeMergeError, SessionError,
};
use crate::dialogs::downloads::Action as DownloadsAction;
use crate::dialogs::save::localize_directory_error;
use crate::i18n::{Language, domain, toolbar};
use crate::map::MapAction;
use crate::style::theme::Palette;
use crate::style::{
    fonts, indicator,
    tokens::{Layout, Space, StrokeWidth, Tone},
};
use crate::terminal::TerminalAction;
use crate::workbench::field::{self, Field};
use crate::workbench::{chrome, controls};
use crate::{AppAction, InspectorApp};
use eframe::egui;
use http_inspector_app::capture::{CaptureNotice, ProxyPort, StartError};
use std::borrow::Cow;

/// Explains a failed start in terms of what the user can change.
pub(crate) fn start_error_text(error: &StartError, port: ProxyPort, lang: Language) -> String {
    domain::start_error(lang, error, port)
}

pub(crate) fn notice_text(notice: &CaptureNotice, lang: Language) -> Cow<'_, str> {
    match notice {
        CaptureNotice::InvalidPort(error) => Cow::Owned(domain::port_error(lang, error)),
        CaptureNotice::MissingCaDirectory => Cow::Borrowed(lang.toolbar().missing_ca_directory),
        CaptureNotice::Start { port, error } => Cow::Owned(start_error_text(error, *port, lang)),
        CaptureNotice::RememberPort(error) => Cow::Owned(domain::port_save_error(lang, error)),
        CaptureNotice::Stop(error) => Cow::Owned(domain::stop_error(lang, error)),
        CaptureNotice::Failed {
            message,
            stop_error,
        } => {
            let base = toolbar::proxy_stopped(lang, message);
            match stop_error {
                Some(error) => {
                    let stop_text = domain::stop_error(lang, error);
                    Cow::Owned(format!("{base} ({stop_text})"))
                }
                None => Cow::Owned(base),
            }
        }
    }
}

fn session_error_text(error: &SessionError, lang: Language) -> String {
    let text = lang.toolbar();
    match error {
        SessionError::Replay(err) => domain::replay_error(lang, err),
        SessionError::RangeMerge(err) => {
            let detail = match err {
                RangeMergeError::Directory(io_err) => localize_directory_error(io_err, lang),
                RangeMergeError::SavingUnavailable => {
                    text.range_merge_saving_unavailable.to_owned()
                }
                RangeMergeError::WorkerStopped => text.range_merge_worker_stopped.to_owned(),
                RangeMergeError::Io(io_err) => io_err.to_string(),
            };
            toolbar::range_merge_failed(lang, &detail)
        }
        SessionError::HlsDownload(err) => {
            let detail = match err {
                HlsSessionError::Directory(io_err) => localize_directory_error(io_err, lang),
            };
            toolbar::hls_download_failed(lang, &detail)
        }
        SessionError::DashDownload(err) => {
            let detail = match err {
                DashSessionError::Directory(io_err) => localize_directory_error(io_err, lang),
            };
            toolbar::dash_download_failed(lang, &detail)
        }
    }
}

impl InspectorApp {
    /// The toolbar: proxy and HTTPS state, the view switch, the
    /// request filter, the Save and Settings menus, and the Start/Stop
    /// toggle, the one Primary button. Windows narrower than [`Layout::TOOLBAR_ONE_ROW_MIN_WIDTH`]
    /// move the cache toggle, view switch and filter to a second row.
    pub(crate) fn toolbar(
        &self,
        ui: &mut egui::Ui,
        dialog_open: bool,
        actions: &mut Vec<AppAction>,
    ) {
        let lang = self.language();
        let show_back = self.show_toolbar_back(ui.available_width());
        let one_row = ui.available_width() >= Layout::TOOLBAR_ONE_ROW_MIN_WIDTH;
        let rows = if one_row { 1.0 } else { 2.0 };
        let rect = chrome::allocate(ui, Layout::TOOLBAR_HEIGHT * rows);
        chrome::paint(ui, rect, chrome::Edge::Bottom);
        let (top, bottom) = if one_row {
            (rect, None)
        } else {
            let split = rect.top() + Layout::TOOLBAR_HEIGHT;
            let (top, bottom) = rect.split_top_bottom_at_y(split);
            (top, Some(bottom))
        };
        let mut row = chrome::row(ui, top, chrome::Inset::BAR, "toolbar");
        row.spacing_mut().item_spacing.x = Space::SM;
        self.proxy_indicator(&mut row, actions);
        self.https_indicator(&mut row, actions);
        if one_row {
            self.navigation_controls(&mut row, show_back, dialog_open, actions);
        }
        row.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            self.proxy_toggle(ui, actions);
            chrome::separator(ui);
            self.browser_button(ui, actions);
            self.terminal_button(ui, actions);
            self.settings_menu(ui, actions);
            actions.extend(
                self.dialogs
                    .save
                    .menu(ui, self.session.capture().has_session_log(), lang)
                    .into_iter()
                    .map(AppAction::SaveMenu),
            );
            if one_row {
                self.downloads_button(ui, actions);
                let switch_width = view_switch_width(ui, lang);
                let room = 2.0f32.mul_add(-Space::LG, ui.available_width() - switch_width);
                self.filter_input(
                    ui,
                    Layout::TOOLBAR_FILTER_WIDTH.fit(room),
                    dialog_open,
                    actions,
                );
                let free = ui.available_rect_before_wrap();
                let centered = egui::Rect::from_center_size(
                    egui::pos2(
                        free.center().x.max(free.left() + switch_width / 2.0),
                        free.center().y,
                    ),
                    egui::vec2(switch_width, free.height()),
                );
                let mut switch = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(centered)
                        .layout(egui::Layout::left_to_right(egui::Align::Center)),
                );
                self.view_switch(&mut switch, actions);
            }
        });
        if let Some(bottom) = bottom {
            let mut row = chrome::row(ui, bottom, chrome::Inset::BAR, "toolbar-second-row");
            row.spacing_mut().item_spacing.x = Space::SM;
            self.navigation_controls(&mut row, show_back, dialog_open, actions);
            self.view_switch(&mut row, actions);
            self.downloads_button(&mut row, actions);
            let width = row.available_width();
            self.filter_input(&mut row, width, dialog_open, actions);
        }
    }

    fn downloads_button(&self, ui: &mut egui::Ui, actions: &mut Vec<AppAction>) {
        let downloads = &self.dialogs.downloads;
        let count = downloads.manager.active_count();
        let label = self.language().downloads().title;
        let height = Layout::TOOLBAR_BUTTON_HEIGHT;
        let button = if count != 0 && !downloads.visible() {
            let text = controls::counted_label(label, count);
            controls::ghost_toggle_text(ui, false, &format!("{label} {count}"), text, height)
        } else {
            controls::ghost_toggle(ui, downloads.visible(), label, height)
        };
        if button.clicked() {
            actions.push(AppAction::Downloads(DownloadsAction::Toggle));
        }
    }

    fn navigation_controls(
        &self,
        ui: &mut egui::Ui,
        show_back: bool,
        dialog_open: bool,
        actions: &mut Vec<AppAction>,
    ) {
        if show_back {
            let back = controls::ghost_scope(ui, |ui| {
                ui.add_enabled(
                    !dialog_open,
                    controls::ghost(
                        self.language().toolbar().back,
                        Layout::TOOLBAR_BUTTON_HEIGHT,
                    ),
                )
            });
            if back.on_hover_text("Alt+←").clicked() {
                actions.push(AppAction::Back);
            }
        }
        self.cache_toggle(ui, actions);
    }

    fn cache_toggle(&self, ui: &mut egui::Ui, actions: &mut Vec<AppAction>) {
        let text = self.language().toolbar();
        let disabled = self.session.capture().cache_disabled();
        let toggle = controls::ghost_scope(ui, |ui| {
            controls::ghost_toggle(
                ui,
                disabled,
                text.disable_cache,
                Layout::TOOLBAR_BUTTON_HEIGHT,
            )
        });
        if toggle
            .on_hover_text(text.tooltips.disable_cache_hint)
            .clicked()
        {
            actions.push(AppAction::SetCacheDisabled(!disabled));
        }
    }

    /// Requests and Map. The counts live in the status bar (S16).
    fn view_switch(&self, ui: &mut egui::Ui, actions: &mut Vec<AppAction>) {
        let lang = self.language();
        let [requests_tip, map_tip] = VIEWS.map(|view| view_tooltip(ui.ctx(), view, lang));
        let options = [
            (
                Some(MainView::Requests),
                view_label(MainView::Requests, lang),
                requests_tip.as_str(),
            ),
            (
                Some(MainView::Map),
                view_label(MainView::Map, lang),
                map_tip.as_str(),
            ),
        ];
        actions.extend(
            controls::segmented(
                ui,
                lang.toolbar().view_switch,
                (!self.dialogs.downloads.visible()).then_some(self.layout.main_view),
                &options,
            )
            .flatten()
            .map(AppAction::SwitchView),
        );
    }

    /// Filter the active view in the same toolbar slot.
    fn filter_input(
        &self,
        ui: &mut egui::Ui,
        width: f32,
        dialog_open: bool,
        actions: &mut Vec<AppAction>,
    ) {
        let lang = self.language();
        if self.dialogs.downloads.visible() {
            return;
        }
        // Each view keeps its own cursor when the toolbar moves between rows.
        let id = egui::Id::unique(match self.layout.main_view {
            MainView::Requests => "request-filter",
            MainView::Map => "host-filter",
        });
        if !dialog_open && !egui::Popup::is_any_open(ui.ctx()) {
            let shortcut = if self.terminal.has_focus(ui.ctx()) {
                egui::KeyboardShortcut::new(egui::Modifiers::MAC_CMD, egui::Key::F)
            } else {
                field::FOCUS_FILTER
            };
            if ui.input_mut(|input| input.consume_shortcut(&shortcut)) {
                ui.memory_mut(|memory| memory.request_focus(id));
            }
        }
        if self.layout.main_view == MainView::Requests {
            actions.extend(
                self.requests
                    .search
                    .controls(ui, width, self.session.records(), id, lang)
                    .map(AppAction::Search),
            );
        } else {
            let mut query = self.map.host_query().to_owned();
            let field = Field::new(width)
                .hint(lang.map().filter_hosts)
                .search(lang.detail().tooltips.clear_filter)
                .monospace();
            let response = field::single_line_with(
                ui,
                &mut query,
                field,
                |_| {},
                None,
                |ui, edit| ui.add(edit.id(id)),
            )
            .accessible_name(lang.map().filter_hosts)
            .on_hover_text(crate::i18n::detail::focus_filter(
                lang,
                &ui.ctx().format_shortcut(&field::FOCUS_FILTER),
            ));
            let committed_enter = (response.lost_focus() || response.has_focus())
                && ui.input(|input| input.key_pressed(egui::Key::Enter));
            if query != self.map.host_query() {
                actions.push(AppAction::Map(MapAction::SetHostQuery(query.clone())));
            }
            if committed_enter && self.map.is_graph_view() && !query.trim().is_empty() {
                actions.push(AppAction::Map(MapAction::FitGraphMatches));
            }
        }
    }

    /// The proxy dot and address. While running, the address opens a menu
    /// with the copy actions; while stopped, the port to start on
    /// is edited in place.
    fn proxy_indicator(&self, ui: &mut egui::Ui, actions: &mut Vec<AppAction>) {
        let lang = self.language();
        let text = lang.toolbar();
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.x = Space::XS;
            if let Some(address) = self.session.capture().proxy_addr() {
                indicator::dot(ui, Tone::Success);
                let label = egui::RichText::new(format!("{address} ▼")).font(fonts::data());
                let menu = controls::ghost_menu(ui, label, Layout::TOOLBAR_BUTTON_HEIGHT, |ui| {
                    proxy_menu(ui, address, lang)
                });
                if let Some(action) = menu.inner.flatten() {
                    actions.push(action);
                }
            } else {
                indicator::dot(ui, Tone::Danger);
                ui.label(text.stopped);
                ui.add_space(Space::SM);
                ui.label(text.port);
                let mut port = self.session.capture().port_text().to_owned();
                let edited = field::single_line(
                    ui,
                    &mut port,
                    Field::new(Layout::PORT_INPUT_WIDTH).monospace(),
                    |_| {},
                )
                .on_hover_text(text.tooltips.port_hint)
                .changed();
                if edited {
                    actions.push(AppAction::SetPort(port));
                }
            }
        });
    }

    /// HTTPS decryption state; the menu holds the switch and the CA.
    fn https_indicator(&self, ui: &mut egui::Ui, actions: &mut Vec<AppAction>) {
        let lang = self.language();
        let text = lang.toolbar();
        let capture = self.session.capture();
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.x = Space::XS;
            let label = if capture.https_inspection() {
                if let Some(tone) = self.dialogs.ca_panel.tone(capture.ca_directory()) {
                    indicator::dot(ui, tone);
                }
                text.https_on
            } else {
                text.https_off
            };
            let menu = ui
                .scope_builder(
                    egui::UiBuilder::new().scope_id(ui.scope_id().with("https-menu")),
                    |ui| {
                        controls::ghost_settings_menu(
                            ui,
                            format!("{label} ▼"),
                            Layout::TOOLBAR_BUTTON_HEIGHT,
                            |ui| self.https_menu(ui),
                        )
                    },
                )
                .inner;
            actions.extend(menu.inner.into_iter().flatten());
        });
    }

    fn https_menu(&self, ui: &mut egui::Ui) -> Vec<AppAction> {
        let lang = self.language();
        let text = lang.toolbar();
        let capture = self.session.capture();
        let mut actions = Vec::new();
        let hover = if capture.is_running() {
            text.tooltips.https_stop_to_change
        } else {
            text.tooltips.https_decrypt_new
        };
        let mut enabled = capture.https_inspection();
        let toggled = ui
            .add_enabled(
                !capture.is_running(),
                egui::Checkbox::new(&mut enabled, text.decrypt_https),
            )
            .on_hover_text(hover)
            .on_disabled_hover_text(hover)
            .changed();
        if toggled {
            actions.push(AppAction::SetHttpsInspection(enabled));
        }
        if capture.https_inspection() {
            ui.separator();
            Self::https_ca_section(
                ui,
                &self.dialogs.ca_panel,
                capture.ca_directory(),
                lang,
                &mut actions,
            );
        }
        actions
    }

    /// Renders the CA summary row inside the HTTPS menu and closes the menu
    /// when a CA command button fires an action.
    pub(crate) fn https_ca_section(
        ui: &mut egui::Ui,
        ca_panel: &crate::dialogs::ca_panel::CaPanel,
        ca_directory: Option<&std::path::Path>,
        lang: Language,
        actions: &mut Vec<AppAction>,
    ) {
        if let Some(action) = ca_panel.summary(ui, ca_directory, lang) {
            actions.push(action);
            ui.close();
        }
    }

    /// Language, theme, body storage, cURL redaction, and credential display.
    fn settings_menu(&self, ui: &mut egui::Ui, actions: &mut Vec<AppAction>) {
        let lang = self.language();
        let menu = controls::ghost_settings_menu(
            ui,
            lang.toolbar().settings,
            Layout::TOOLBAR_BUTTON_HEIGHT,
            |ui| {
                let mut chosen = Vec::new();
                ui.with_layout(menu_layout(), |ui| {
                    chosen.extend(self.layout.theme.menu(ui, lang).map(AppAction::SetTheme));
                    ui.separator();
                    chosen.extend(self.layout.language.menu(ui).map(AppAction::SetLanguage));
                    ui.separator();
                    chosen.extend(
                        self.session
                            .body_saving
                            .settings_menu(ui, lang)
                            .map(AppAction::SetBodyStorageLimit),
                    );
                    ui.separator();
                    chosen.extend(self.detail.curl.settings(ui, lang));
                    ui.separator();
                    chosen.extend(self.credentials_setting(ui));
                    ui.separator();
                    if ui
                        .add(controls::menu_item(lang.downloads().preferences))
                        .clicked()
                    {
                        chosen.push(AppAction::Downloads(DownloadsAction::Settings));
                        ui.close();
                    }
                });
                chosen
            },
        );
        actions.extend(menu.inner.into_iter().flatten());
    }

    /// Shows original `Authorization` and cookie values while checked;
    /// unchecking deletes the values kept so far.
    fn credentials_setting(&self, ui: &mut egui::Ui) -> Option<AppAction> {
        let text = self.language().toolbar();
        let mut shown = self.session.capture().credentials_shown();
        ui.checkbox(&mut shown, text.show_credentials)
            .on_hover_text(text.tooltips.show_credentials_hint)
            .changed()
            .then_some(AppAction::SetCredentialsShown(shown))
    }

    /// The one Primary button (S9): Start while the proxy is stopped, Stop
    /// while it runs. It is the rightmost control and keeps its place and
    /// width in both states, so the pointer does not have to move to undo
    /// a click.
    fn proxy_toggle(&self, ui: &mut egui::Ui, actions: &mut Vec<AppAction>) {
        let lang = self.language();
        let running = self.session.capture().is_running();
        let width = toggle_width(ui, lang);
        let button = controls::primary(ui, toggle_label(running, lang))
            .min_size(egui::vec2(width, Layout::TOOLBAR_BUTTON_HEIGHT));
        let response = ui
            .add(button)
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        if response.has_focus() || response.is_pointer_button_down_on() {
            controls::paint_focus_ring(ui, response.rect.expand(StrokeWidth::FOCUS_RING));
        }
        if response.clicked() {
            actions.push(toggle_action(running));
        }
    }

    /// Browser menu, a Ghost button next to the toggle. It stays visible
    /// while the proxy is stopped, disabled with the reason as tooltip.
    fn browser_button(&self, ui: &mut egui::Ui, actions: &mut Vec<AppAction>) {
        let capture = self.session.capture();
        actions.extend(
            self.dialogs
                .browsers
                .toolbar(
                    ui,
                    capture.is_running(),
                    capture.ca_directory().is_some() && capture.https_inspection(),
                    self.language(),
                )
                .map(AppAction::Browser),
        );
    }

    fn terminal_button(&self, ui: &mut egui::Ui, actions: &mut Vec<AppAction>) {
        let running = self.session.capture().is_running();
        if self.terminal.toolbar(ui, running, self.language()) {
            actions.push(AppAction::Terminal(TerminalAction::Toggle));
        }
    }

    /// Errors and warnings that need attention, one line each, in a chrome
    /// strip right below the toolbar. Draws nothing when all is well.
    pub(crate) fn notices(&self, ui: &mut egui::Ui, actions: &mut Vec<AppAction>) {
        let background = ui.painter().add(egui::Shape::Noop);
        let top = ui.cursor().top();
        let response = ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            self.notice_lines(ui, actions)
        });
        if !response.inner {
            return;
        }
        let rect = egui::Rect::from_x_y_ranges(
            ui.max_rect().x_range(),
            top..=response.response.rect.bottom(),
        );
        let palette = Palette::of(ui);
        ui.painter().set(
            background,
            egui::Shape::rect_filled(rect, 0.0, palette.surfaces.chrome),
        );
        ui.painter().hline(
            rect.x_range(),
            rect.bottom() - StrokeWidth::STRUCTURAL / 2.0,
            egui::Stroke::new(StrokeWidth::STRUCTURAL, palette.borders.structural),
        );
    }

    /// Shows each notice on its own line; reports whether any was shown.
    fn notice_lines(&self, ui: &mut egui::Ui, actions: &mut Vec<AppAction>) -> bool {
        let lang = self.language();
        let mut shown = false;
        let mut line = |ui: &mut egui::Ui, add: &mut dyn FnMut(&mut egui::Ui)| {
            shown = true;
            notice_row(ui, add);
        };
        if let Some(warning) = self.session.capture().launch_warning() {
            let text = domain::localize_port_launch_warning(lang, warning);
            line(ui, &mut |ui| {
                indicator::dot_label(ui, Tone::Warning, &text);
            });
        }
        if let Some(error) = self.session.capture().notice() {
            let text = notice_text(error, lang);
            line(ui, &mut |ui| {
                indicator::dot_label(ui, Tone::Danger, text.as_ref());
            });
        } else if let Some(error) = self.session.error.as_ref() {
            let text = session_error_text(error, lang);
            line(ui, &mut |ui| {
                indicator::dot_label(ui, Tone::Danger, &text);
            });
        }
        if let Some(error) = self.dialogs.browsers.error(lang) {
            line(ui, &mut |ui| {
                indicator::dot_label(ui, Tone::Danger, &error);
            });
        }
        if let Some(error) = self.terminal.error(lang) {
            line(ui, &mut |ui| {
                indicator::dot_label(ui, Tone::Danger, &error);
            });
        }
        if self.dialogs.downloads.has_notice() {
            line(ui, &mut |ui| {
                if self.dialogs.downloads.notice(ui, lang) {
                    actions.push(AppAction::Downloads(DownloadsAction::Dismiss));
                }
            });
        }
        if self.dialogs.save.has_notice() {
            line(ui, &mut |ui| {
                if self.dialogs.save.notice(ui, lang) {
                    actions.push(AppAction::DismissSaveNotice);
                }
            });
        }
        if self.session.body_saving.has_notice() {
            line(ui, &mut |ui| {
                if self.session.body_saving.notice(ui, lang) {
                    actions.push(AppAction::DismissBodySaveNotice);
                }
            });
        }
        if self.session.body_saving.has_bulk_notice() {
            line(ui, &mut |ui| {
                if self.session.body_saving.bulk_notice(ui, lang) {
                    actions.push(AppAction::DismissBulkSaveNotice);
                }
            });
        }
        if self.detail.curl.has_notice() {
            line(ui, &mut |ui| {
                if self.detail.curl.notice(ui, lang) {
                    actions.push(AppAction::DismissCurlNotice);
                }
            });
        }
        if self.session.capture().https_inspection() && self.dialogs.ca_panel.has_messages() {
            line(ui, &mut |ui| {
                if self.dialogs.ca_panel.messages(ui, lang) {
                    actions.push(AppAction::DismissCaNotice);
                }
            });
        }
        shown
    }
}

const VIEWS: [MainView; 2] = [MainView::Requests, MainView::Map];

const fn view_label(view: MainView, lang: Language) -> &'static str {
    match view {
        MainView::Requests => lang.shared().requests,
        MainView::Map => lang.toolbar().map,
    }
}

fn view_tooltip(ctx: &egui::Context, view: MainView, lang: Language) -> String {
    let shortcut = ctx.format_shortcut(&crate::app::view_shortcut(view));
    match view {
        MainView::Requests => toolbar::switch_to_requests(lang, &shortcut),
        MainView::Map => toolbar::switch_to_map(lang, &shortcut),
    }
}

/// Width the view switch takes, so the toolbar can center it.
fn view_switch_width(ui: &egui::Ui, lang: Language) -> f32 {
    controls::segmented_width(ui, VIEWS.iter().map(|&view| view_label(view, lang)))
}

/// One notice: [`Layout::STATUS_BAR_HEIGHT`] or taller when it wraps.
fn notice_row(ui: &mut egui::Ui, add: &mut dyn FnMut(&mut egui::Ui)) {
    egui::Frame::new()
        .inner_margin(Layout::NOTICE_MARGIN)
        .show(ui, |ui| {
            ui.set_min_height(2.0f32.mul_add(-Space::XXS, Layout::STATUS_BAR_HEIGHT));
            ui.horizontal_wrapped(|ui| add(ui));
        });
}

/// Menu content fills the menu width, so a row reacts to the pointer
/// anywhere along it and not only over its text.
fn menu_layout() -> egui::Layout {
    egui::Layout::top_down_justified(egui::Align::Min)
}

/// Label of the Start/Stop toggle.
const fn toggle_label(running: bool, lang: Language) -> &'static str {
    if running {
        lang.toolbar().stop
    } else {
        lang.toolbar().start
    }
}

/// What a click on the Start/Stop toggle does.
const fn toggle_action(running: bool) -> AppAction {
    if running {
        AppAction::StopProxy
    } else {
        AppAction::StartProxy
    }
}

/// Width of the toggle: the wider of its two labels.
fn toggle_width(ui: &mut egui::Ui, lang: Language) -> f32 {
    // Laying out the real buttons off screen is the only way to get the
    // width egui gives them, padding and frame included.
    let buttons = [false, true].map(|running| controls::primary(ui, toggle_label(running, lang)));
    let mut probe = ui.new_child(
        egui::UiBuilder::new()
            .id_salt("toggle-width-probe")
            .max_rect(egui::Rect::from_min_size(
                ui.max_rect().min,
                egui::vec2(f32::INFINITY, Layout::TOOLBAR_BUTTON_HEIGHT),
            ))
            .invisible(),
    );
    let width = buttons
        .into_iter()
        .map(|button| probe.add(button).rect.width())
        .fold(0.0, f32::max);
    width.ceil()
}

/// Copy actions for the running proxy at `address`.
fn proxy_menu(
    ui: &mut egui::Ui,
    address: std::net::SocketAddr,
    lang: Language,
) -> Option<AppAction> {
    let mut action = None;
    ui.with_layout(menu_layout(), |ui| {
        ui.label(egui::RichText::new(lang.shared().copy).color(Palette::of(ui).secondary));
        for target in CopyTarget::ALL {
            let text = target.text(address);
            if ui.button(target.label(lang)).on_hover_text(&text).clicked() {
                action = Some(AppAction::CopyText(text));
                ui.close();
            }
        }
    });
    action
}

/// Text placed on the clipboard for one of the toolbar copy actions.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum CopyTarget {
    Address,
    Environment,
}

impl CopyTarget {
    pub(super) const ALL: [Self; 2] = [Self::Address, Self::Environment];

    pub(super) const fn label(self, lang: Language) -> &'static str {
        let text = lang.toolbar();
        match self {
            Self::Address => text.copy_proxy_url,
            Self::Environment => text.copy_http_proxy_env,
        }
    }

    pub(crate) fn text(self, address: std::net::SocketAddr) -> String {
        let url = format!("http://{address}");
        match self {
            Self::Address => url,
            Self::Environment => format!("HTTP_PROXY={url} HTTPS_PROXY={url}"),
        }
    }
}
#[cfg(test)]
mod port_choice_tests;

#[cfg(test)]
mod copy_tests;

#[cfg(test)]
mod toggle_tests;

#[cfg(test)]
mod authorization_tests;
