//! Keyboard navigation of the selected row.

use eframe::egui::{self, Key};

use crate::workbench::table_rows;

pub(super) fn keyboard_selection(
    ui: &egui::Ui,
    current: Option<usize>,
    len: usize,
    page: usize,
) -> Option<usize> {
    table_rows::take_selection_keys(ui, current, len, page, |_| false)
}

// egui treats Enter and Space as simulated clicks on the focused row widget.
pub(super) fn row_activation_opens(ui: &egui::Ui, open_on_enter: bool) -> bool {
    ui.input(|input| {
        input.events.iter().any(is_enter) && open_on_enter
            || !(input.key_pressed(Key::Enter) || input.key_pressed(Key::Space))
    })
}

pub(super) fn take_enter(ui: &egui::Ui) -> bool {
    ui.input_mut(|input| {
        let before = input.events.len();
        input.events.retain(|event| !is_enter(event));
        input.events.len() != before
    })
}

const fn is_enter(event: &egui::Event) -> bool {
    matches!(
        event,
        egui::Event::Key {
            key: Key::Enter,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
            ..
        }
    )
}
