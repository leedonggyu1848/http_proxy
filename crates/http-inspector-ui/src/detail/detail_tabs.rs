//! Headers, Body, Timing, Process, and (for upgraded exchanges) WebSocket tabs
//! of the detail panel: keyboard switching and an accessible tab list.

use eframe::egui::{self, Key, Modifiers};

use crate::i18n::Language;
use crate::workbench::controls;

/// Section of the selected request shown in the detail panel.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) enum DetailTab {
    Headers,
    Body,
    Timing,
    Process,
    WebSocket,
}

/// Direction of a keyboard tab switch.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum TabStep {
    Next,
    Previous,
}

impl DetailTab {
    const BASE: [Self; 4] = [Self::Headers, Self::Body, Self::Timing, Self::Process];
    const WITH_WEBSOCKET: [Self; 5] = [
        Self::Headers,
        Self::Body,
        Self::Timing,
        Self::Process,
        Self::WebSocket,
    ];

    const fn available(has_websocket: bool) -> &'static [Self] {
        if has_websocket {
            &Self::WITH_WEBSOCKET
        } else {
            &Self::BASE
        }
    }

    const fn title(self, lang: Language) -> &'static str {
        let text = lang.detail();
        match self {
            Self::Headers => text.headers,
            Self::Body => text.body,
            Self::Timing => text.timing,
            Self::Process => lang.process().tab,
            Self::WebSocket => lang.websocket().websocket,
        }
    }

    /// Moves to the neighbouring tab, wrapping around at either end.
    fn stepped(self, step: TabStep, has_websocket: bool) -> Self {
        let tabs = Self::available(has_websocket);
        let count = tabs.len();
        let index = tabs.iter().position(|&tab| tab == self).unwrap_or(0);
        let next = match step {
            TabStep::Next => (index + 1) % count,
            TabStep::Previous => (index + count - 1) % count,
        };
        tabs.get(next).copied().unwrap_or(self)
    }
}

/// Maps a key press to a tab switch: `F6` and `Ctrl+PageDown` go to the next
/// tab and `Ctrl+PageUp` to the previous one.
///
/// Modifiers are compared with [`Modifiers::matches_exact`] because egui-winit
/// reports Ctrl as both `ctrl` and `command` outside macOS.
fn tab_step(key: Key, modifiers: Modifiers) -> Option<TabStep> {
    match key {
        Key::F6 if modifiers.matches_exact(Modifiers::NONE) => Some(TabStep::Next),
        Key::PageDown if modifiers.matches_exact(Modifiers::CTRL) => Some(TabStep::Next),
        Key::PageUp if modifiers.matches_exact(Modifiers::CTRL) => Some(TabStep::Previous),
        _ => None,
    }
}

/// Applies and consumes the tab shortcuts pressed this frame.
pub(super) fn apply_shortcuts(ui: &egui::Ui, tab: &mut DetailTab, has_websocket: bool) {
    ui.input_mut(|input| {
        input.events.retain(|event| {
            if let egui::Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } = *event
                && let Some(step) = tab_step(key, modifiers)
            {
                *tab = tab.stepped(step, has_websocket);
                return false;
            }
            true
        });
    });
}

/// Shows the tabs as text tabs in an accessibility tab list whose items
/// report selection instead of a toggle-button state, and returns the area
/// they occupy. Call it inside a pane header, whose height the tabs fill.
pub(super) fn show(
    ui: &mut egui::Ui,
    current: &mut DetailTab,
    lang: Language,
    has_websocket: bool,
) -> egui::Rect {
    controls::tab_list(ui, lang.detail().request_details, |ui| {
        let mut area = egui::Rect::NOTHING;
        for &tab in DetailTab::available(has_websocket) {
            let selected = *current == tab;
            let response = controls::text_tab(ui, selected, tab.title(lang));
            if response.clicked() {
                *current = tab;
            }
            area = area.union(response.rect);
        }
        area
    })
}

#[cfg(test)]
mod tests;
