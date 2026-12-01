//! The docked terminal pane: an inspection shell for the app's proxy,
//! below the main panes and above the status bar.
//!
//! The pane is toggled from the toolbar and resized by dragging its top
//! edge. Hiding it keeps the shell running; the shell ends when it exits,
//! when it is restarted, or when the app closes. While the pane has
//! keyboard focus every key goes to the shell, including Ctrl+C, Tab,
//! arrows, and Esc.

mod input;
mod screen;

use eframe::egui;
use http_inspector_app::host::{Screen, ShellTarget, Terminal, TerminalError, TerminalSize};

use self::input::InputModes;
use self::screen::CellMetrics;
use crate::ui::i18n::{Language, domain};
use crate::ui::style::fonts;
use crate::ui::style::indicator;
use crate::ui::style::theme::{self, Palette};
use crate::ui::style::tokens::Tone;
use crate::ui::style::tokens::{Layout, Space, StrokeWidth};
use crate::ui::workbench::{chrome, controls};

/// Initial size before the pane is first laid out.
const INITIAL_SIZE: (u16, u16) = (24, 80);

/// What the pane asks the app to do.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum TerminalAction {
    /// Shows the pane, starting a shell if none runs, or hides it.
    Toggle,
    /// Ends the shell and starts a new one for the current proxy.
    Restart,
}

/// A failure shown below the toolbar, by what was being done.
enum PanelError {
    Start(TerminalError),
    Resize(TerminalError),
}

pub(crate) struct TerminalPanel {
    session: Option<Terminal>,
    visible: bool,
    /// Preferred pane height; clamped to the room left each frame.
    height: f32,
    error: Option<PanelError>,
    focus_requested: bool,
    /// Wheel movement not yet turned into whole scrollback lines.
    scroll_remainder: f32,
}

impl Default for TerminalPanel {
    fn default() -> Self {
        Self {
            session: None,
            visible: false,
            height: Layout::TERMINAL_DEFAULT_HEIGHT,
            error: None,
            focus_requested: false,
            scroll_remainder: 0.0,
        }
    }
}

impl TerminalPanel {
    fn screen_id() -> egui::Id {
        egui::Id::unique("terminal-screen")
    }

    /// Whether the pane is shown.
    pub(crate) const fn is_visible(&self) -> bool {
        self.visible && self.session.is_some()
    }

    /// Whether keys go to the shell instead of the app.
    pub(crate) fn has_focus(&self, ctx: &egui::Context) -> bool {
        self.is_visible() && ctx.memory(|memory| memory.has_focus(Self::screen_id()))
    }

    /// The toolbar toggle. A shell can be started only while the proxy
    /// runs; a running shell can always be shown or hidden. Returns whether
    /// it was clicked.
    pub(crate) fn toolbar(&self, ui: &mut egui::Ui, running: bool, lang: Language) -> bool {
        let text = lang.terminal();
        let enabled = running || self.session.is_some();
        controls::ghost_scope(ui, |ui| {
            ui.add_enabled_ui(enabled, |ui| {
                controls::ghost_toggle(
                    ui,
                    self.is_visible(),
                    text.terminal,
                    Layout::TOOLBAR_BUTTON_HEIGHT,
                )
                .on_hover_text(text.tooltips.shows_shell)
                .on_disabled_hover_text(text.tooltips.start_proxy_first)
                .clicked()
            })
            .inner
        })
    }

    /// Shows or hides the pane. Showing it without a shell starts one for
    /// `target`; nothing happens without a target.
    pub(crate) fn toggle(&mut self, target: Option<ShellTarget>, ctx: &egui::Context) {
        if self.is_visible() {
            self.visible = false;
            return;
        }
        if self.session.is_none() {
            let Some(target) = target else {
                return;
            };
            self.start(target, ctx);
        }
        self.visible = self.session.is_some();
        self.focus_requested = self.visible;
    }

    /// Replaces the shell with a new one for `target`.
    pub(crate) fn restart(&mut self, target: ShellTarget, ctx: &egui::Context) {
        self.session = None;
        self.start(target, ctx);
        self.visible = self.session.is_some();
        self.focus_requested = self.visible;
    }

    fn start(&mut self, target: ShellTarget, ctx: &egui::Context) {
        let size = self.session.as_ref().map_or_else(
            || TerminalSize::new(INITIAL_SIZE.0, INITIAL_SIZE.1),
            Terminal::size,
        );
        let context = ctx.clone();
        match Terminal::start(
            target,
            size,
            std::sync::Arc::new(move || context.request_repaint()),
        ) {
            Ok(session) => {
                self.session = Some(session);
                self.error = None;
            }
            Err(error) => self.error = Some(PanelError::Start(error)),
        }
    }

    /// Drops a shell that has exited and hides the pane with it.
    pub(crate) fn poll(&mut self) {
        if self.session.as_mut().is_some_and(Terminal::exited) {
            self.session = None;
            self.visible = false;
        }
    }

    /// Ends the shell, as when the app closes.
    pub(crate) fn close(&mut self) {
        self.session = None;
        self.visible = false;
    }

    /// The last start or resize error, shown below the toolbar.
    pub(crate) fn error(&self, lang: Language) -> Option<String> {
        self.error.as_ref().map(|error| match error {
            PanelError::Start(error) => domain::terminal_start_error(lang, error),
            PanelError::Resize(error) => domain::terminal_resize_error(lang, error),
        })
    }

    /// Forgets the last error, as when the proxy stops.
    pub(crate) fn clear_error(&mut self) {
        self.error = None;
    }

    /// The pane height for `space`, the height left between the controls
    /// above and the status bar, keeping [`Layout::MIN_MAIN_HEIGHT`] for
    /// the main panes. Zero while hidden.
    pub(crate) fn docked_height(&self, space: f32) -> f32 {
        if !self.is_visible() {
            return 0.0;
        }
        self.height.clamp(
            Layout::TERMINAL_MIN_HEIGHT,
            max_height(space).max(Layout::TERMINAL_MIN_HEIGHT),
        )
    }

    /// Sends the frame's keyboard input to the shell while the pane has
    /// focus. The events are removed so no other widget acts on them.
    pub(crate) fn take_input(&self, ctx: &egui::Context) {
        if !self.has_focus(ctx) {
            return;
        }
        let Some(session) = &self.session else {
            return;
        };
        let modes = session.with_screen(|screen| InputModes {
            application_cursor: screen.application_cursor(),
            bracketed_paste: screen.bracketed_paste(),
        });
        let events = ctx.input_mut(|input| {
            let (keyboard, other) = std::mem::take(&mut input.events)
                .into_iter()
                .partition::<Vec<_>, _>(input::is_keyboard);
            input.events = other;
            keyboard
        });
        let bytes: Vec<u8> = events
            .iter()
            .filter_map(|event| input::encode(event, modes))
            .flatten()
            .collect();
        if !bytes.is_empty() {
            session.scroll_to_bottom();
            session.write(&bytes);
        }
    }

    /// Draws the pane in `height` below the main panes. `space` is the
    /// height that the pane and the main panes share; `current` is the
    /// proxy a new shell would use.
    pub(crate) fn show(
        &mut self,
        ui: &mut egui::Ui,
        height: f32,
        space: f32,
        current: Option<&ShellTarget>,
        lang: Language,
    ) -> Option<TerminalAction> {
        let (rect, _) = ui.allocate_exact_size(
            egui::vec2(ui.available_width(), height),
            egui::Sense::hover(),
        );
        self.resize_handle(ui, rect, space, lang);
        let below_line = egui::Rect::from_min_max(
            egui::pos2(rect.left(), rect.top() + StrokeWidth::STRUCTURAL),
            rect.max,
        );
        let mut pane = ui.new_child(
            egui::UiBuilder::new()
                .id_salt("terminal-pane")
                .max_rect(below_line)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        pane.shrink_clip_rect(below_line);
        pane.spacing_mut().item_spacing.y = 0.0;
        let action = self.header(&mut pane, current, lang);
        let body = egui::Rect::from_min_max(
            egui::pos2(below_line.left(), pane.cursor().top()),
            below_line.max,
        );
        self.body(&mut pane, body, lang);
        action
    }

    /// The 1px top edge, dragged to resize the pane.
    fn resize_handle(&mut self, ui: &egui::Ui, rect: egui::Rect, space: f32, lang: Language) {
        let line_y = rect.top() + StrokeWidth::STRUCTURAL / 2.0;
        let hit = egui::Rect::from_x_y_ranges(
            rect.x_range(),
            (line_y - Layout::SPLITTER_HIT / 2.0)..=(line_y + Layout::SPLITTER_HIT / 2.0),
        );
        let handle = ui.interact(hit, egui::Id::unique("terminal-split"), egui::Sense::drag());
        handle.widget_info(|| {
            egui::WidgetInfo::labeled(egui::Role::Splitter, true, lang.shared().resize_panes)
        });
        if handle.dragged() {
            let current = self.docked_height(space);
            self.height = (current - handle.drag_delta().y).clamp(
                Layout::TERMINAL_MIN_HEIGHT,
                max_height(space).max(Layout::TERMINAL_MIN_HEIGHT),
            );
            ui.ctx().request_repaint();
        }
        if handle.hovered() || handle.dragged() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
        }
        ui.painter()
            .hline(rect.x_range(), line_y, theme::divider_stroke(ui, &handle));
    }

    /// The shell's name, and a mark when its proxy has stopped or changed,
    /// on the left; Restart on the right.
    fn header(
        &self,
        ui: &mut egui::Ui,
        current: Option<&ShellTarget>,
        lang: Language,
    ) -> Option<TerminalAction> {
        let text = lang.terminal();
        let session = self.session.as_ref()?;
        let name = session
            .program()
            .file_name()
            .map_or_else(|| text.terminal.into(), |name| name.to_string_lossy());
        let stale = match current {
            None => Some(text.proxy_stopped),
            Some(target) if target != session.target() => Some(text.proxy_changed),
            Some(_) => None,
        };
        chrome::pane_header(ui, "terminal-header", |ui| {
            ui.label(
                egui::RichText::new(name.as_ref())
                    .font(fonts::panel_title())
                    .color(Palette::of(ui).text),
            );
            if let Some(stale) = stale {
                ui.add_space(Space::SM);
                indicator::dot_label(ui, Tone::Warning, stale);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                controls::ghost_style(ui);
                ui.add_enabled(
                    current.is_some(),
                    controls::ghost(text.restart, Layout::PANE_BUTTON_HEIGHT),
                )
                .on_hover_text(text.tooltips.restart)
                .on_disabled_hover_text(text.tooltips.start_proxy_first)
                .clicked()
                .then_some(TerminalAction::Restart)
            })
            .inner
        })
    }

    /// The screen: sized to `rect`, focused by a click, scrolled by the
    /// wheel, and drawn cell by cell.
    fn body(&mut self, ui: &mut egui::Ui, rect: egui::Rect, lang: Language) {
        ui.painter()
            .rect_filled(rect, 0.0, Palette::of(ui).surfaces.pane);
        let inner = rect.shrink2(egui::vec2(Space::SM, Space::XS));
        let metrics = CellMetrics::of(ui);
        let response = ui.interact(rect, Self::screen_id(), egui::Sense::click());
        if response.clicked() || std::mem::take(&mut self.focus_requested) {
            response.request_focus();
        }
        let focused = response.has_focus();
        if focused {
            ui.memory_mut(|memory| {
                memory.set_focus_lock_filter(
                    response.id,
                    egui::EventFilter {
                        tab: true,
                        horizontal_arrows: true,
                        vertical_arrows: true,
                        escape: true,
                    },
                );
            });
        }
        let scroll = if response.hovered() {
            self.wheel_lines(ui.ctx(), metrics)
        } else {
            0
        };
        let Some(session) = self.session.as_mut() else {
            return;
        };
        match session.resize(metrics.grid(inner.size())) {
            Ok(()) if matches!(self.error, Some(PanelError::Resize(_))) => self.error = None,
            Ok(()) => {}
            Err(error) => self.error = Some(PanelError::Resize(error)),
        }
        if scroll != 0 {
            session.scroll(scroll);
        }
        let label = lang.terminal().terminal;
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Terminal, true, label));
        announce_text(ui, response.id, inner, session);
        let painter_ui = ui.new_child(egui::UiBuilder::new().max_rect(inner));
        session.with_screen(|screen| screen::paint(&painter_ui, inner, screen, metrics, focused));
    }

    /// Whole scrollback lines for this frame's wheel movement, which is
    /// taken so the window does not scroll as well.
    fn wheel_lines(&mut self, ctx: &egui::Context, metrics: CellMetrics) -> isize {
        let delta = ctx.input_mut(|input| std::mem::take(&mut input.smooth_scroll_delta.y));
        self.scroll_remainder += delta / metrics.line_height();
        let lines = self.scroll_remainder.trunc();
        self.scroll_remainder -= lines;
        #[expect(
            clippy::cast_possible_truncation,
            reason = "a frame's wheel movement is a few lines"
        )]
        let lines = lines as isize;
        lines
    }
}

/// Exposes the screen's text to assistive technology as the terminal's
/// text, as egui does for a read-only text box. Skipped while no
/// assistive technology is attached.
fn announce_text(ui: &egui::Ui, id: egui::Id, rect: egui::Rect, session: &Terminal) {
    if ui.ctx().accesskit_node_builder(id, |_| ()).is_none() {
        return;
    }
    let contents = session.with_screen(Screen::contents);
    let color = Palette::of(ui).text;
    let galley = ui.fonts_mut(|fonts| fonts.layout_no_wrap(contents, fonts::data(), color));
    egui::text_selection::accesskit_text::update_accesskit_for_text_widget(
        ui.ctx(),
        id,
        None,
        egui::emath::TSTransform::from_translation(rect.min.to_vec2()),
        &galley,
    );
}

/// The tallest pane that leaves [`Layout::MIN_MAIN_HEIGHT`] in `space`.
fn max_height(space: f32) -> f32 {
    (space - Layout::MIN_MAIN_HEIGHT).floor()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hidden_pane_takes_no_height() {
        assert!(TerminalPanel::default().docked_height(800.0).abs() < f32::EPSILON);
    }

    #[test]
    fn pane_height_leaves_the_main_panes_their_minimum() {
        assert!((max_height(700.0) - (700.0 - Layout::MIN_MAIN_HEIGHT)).abs() < f32::EPSILON);
    }
}
