//! Keyboard navigation shared by the workbench tables.

use eframe::egui::{self, Key, Modifiers};

pub(crate) fn move_selection(
    key: Key,
    current: Option<usize>,
    len: usize,
    page: usize,
) -> Option<usize> {
    let last = len.checked_sub(1)?;
    let index = match key {
        Key::ArrowUp => current.map_or(last, |index| index.saturating_sub(1)),
        Key::ArrowDown => current.map_or(0, |index| index.saturating_add(1)),
        Key::Home => 0,
        Key::End => last,
        Key::PageUp => current.map_or(last, |index| index.saturating_sub(page)),
        Key::PageDown => current.map_or(0, |index| index.saturating_add(page)),
        _ => return None,
    };
    Some(index.min(last))
}

/// Consumes navigation keys after the caller has established keyboard ownership.
/// The caller handles any other unmodified key it owns, such as Escape.
pub(crate) fn take_selection_keys(
    ui: &egui::Ui,
    current: Option<usize>,
    len: usize,
    page: usize,
    mut take_other: impl FnMut(Key) -> bool,
) -> Option<usize> {
    let mut selected = current;
    let mut moved_with_arrow = false;
    ui.input_mut(|input| {
        input.events.retain(|event| {
            if let egui::Event::Key {
                key,
                pressed: true,
                modifiers: Modifiers::NONE,
                ..
            } = *event
            {
                if let Some(index) = move_selection(key, selected, len, page) {
                    selected = Some(index);
                    moved_with_arrow |= matches!(key, Key::ArrowUp | Key::ArrowDown);
                    return false;
                }
                return !take_other(key);
            }
            true
        });
    });
    if moved_with_arrow {
        ui.memory_mut(|memory| memory.move_focus(egui::FocusDirection::None));
    }
    selected.filter(|&index| Some(index) != current)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selection_stays_within_rows_and_steps_by_page() {
        assert_eq!(move_selection(Key::ArrowDown, None, 0, 3), None);
        assert_eq!(move_selection(Key::End, None, 0, 3), None);
        assert_eq!(move_selection(Key::ArrowDown, None, 8, 3), Some(0));
        assert_eq!(move_selection(Key::ArrowUp, None, 8, 3), Some(7));
        assert_eq!(move_selection(Key::PageDown, None, 8, 3), Some(0));
        assert_eq!(move_selection(Key::PageUp, None, 8, 3), Some(7));
        assert_eq!(move_selection(Key::ArrowUp, Some(0), 8, 3), Some(0));
        assert_eq!(move_selection(Key::ArrowDown, Some(7), 8, 3), Some(7));
        assert_eq!(move_selection(Key::Home, Some(5), 8, 3), Some(0));
        assert_eq!(move_selection(Key::End, Some(0), 8, 3), Some(7));
        assert_eq!(move_selection(Key::PageUp, Some(5), 8, 3), Some(2));
        assert_eq!(move_selection(Key::PageUp, Some(2), 8, 3), Some(0));
        assert_eq!(move_selection(Key::PageDown, Some(3), 8, 3), Some(6));
        assert_eq!(move_selection(Key::PageDown, Some(6), 8, 3), Some(7));
        assert_eq!(move_selection(Key::Enter, Some(0), 8, 3), None);
        assert_eq!(move_selection(Key::Escape, Some(0), 8, 3), None);
    }
}
