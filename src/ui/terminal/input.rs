//! Turns egui keyboard events into the bytes an xterm-compatible terminal
//! sends to the shell.

use eframe::egui::{self, Key, Modifiers};

const ESC: u8 = 0x1b;
/// Byte for Ctrl+C. egui reports Ctrl+C as [`egui::Event::Copy`].
const INTERRUPT: u8 = 0x03;
/// Byte for Ctrl+X. egui reports Ctrl+X as [`egui::Event::Cut`].
const CANCEL: u8 = 0x18;
const PASTE_START: &[u8] = b"\x1b[200~";
const PASTE_END: &[u8] = b"\x1b[201~";

/// Terminal modes, set by the running program, that change what keys send.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct InputModes {
    /// Cursor keys send `ESC O` sequences instead of `ESC [`.
    pub(crate) application_cursor: bool,
    /// Pasted text is wrapped in bracketed-paste markers.
    pub(crate) bracketed_paste: bool,
}

/// The bytes for `event`, or `None` when it sends nothing to the shell.
pub(crate) fn encode(event: &egui::Event, modes: InputModes) -> Option<Vec<u8>> {
    match event {
        egui::Event::Text(text) | egui::Event::Ime(egui::ImeEvent::Commit(text)) => {
            Some(text.as_bytes().to_vec())
        }
        egui::Event::Copy => Some(vec![INTERRUPT]),
        egui::Event::Cut => Some(vec![CANCEL]),
        egui::Event::Paste(text) => Some(paste(text, modes)),
        egui::Event::Key {
            key,
            pressed: true,
            modifiers,
            ..
        } => key_bytes(*key, *modifiers, modes),
        _ => None,
    }
}

/// Whether the terminal takes `event` instead of the rest of the app.
pub(crate) const fn is_keyboard(event: &egui::Event) -> bool {
    matches!(
        event,
        egui::Event::Text(_)
            | egui::Event::Copy
            | egui::Event::Cut
            | egui::Event::Paste(_)
            | egui::Event::Key { .. }
            | egui::Event::Ime(_)
    )
}

/// Pasted text with line ends as typed Enter keys.
fn paste(text: &str, modes: InputModes) -> Vec<u8> {
    let body = text.replace("\r\n", "\r").replace('\n', "\r");
    if modes.bracketed_paste {
        [PASTE_START, body.as_bytes(), PASTE_END].concat()
    } else {
        body.into_bytes()
    }
}

fn key_bytes(key: Key, modifiers: Modifiers, modes: InputModes) -> Option<Vec<u8>> {
    if let Some(bytes) = special_key(key, modifiers, modes) {
        return Some(bytes);
    }
    if modifiers.ctrl && !modifiers.shift {
        return control_byte(key).map(|byte| alt_prefixed(modifiers, &[byte]));
    }
    // Alt with a printable key: the text event that follows supplies the
    // character, so only the escape prefix is sent here.
    (modifiers.alt && !modifiers.ctrl && key.symbol_or_name().chars().count() == 1)
        .then(|| vec![ESC])
}

/// Keys that send a fixed sequence whatever the keyboard layout.
fn special_key(key: Key, modifiers: Modifiers, modes: InputModes) -> Option<Vec<u8>> {
    let bytes = match key {
        Key::Enter => alt_prefixed(modifiers, b"\r"),
        Key::Backspace if modifiers.ctrl => alt_prefixed(modifiers, &[0x08]),
        Key::Backspace => alt_prefixed(modifiers, &[0x7f]),
        Key::Tab if modifiers.shift => b"\x1b[Z".to_vec(),
        Key::Tab => b"\t".to_vec(),
        Key::Escape => vec![ESC],
        Key::ArrowUp => cursor(b'A', modifiers, modes),
        Key::ArrowDown => cursor(b'B', modifiers, modes),
        Key::ArrowRight => cursor(b'C', modifiers, modes),
        Key::ArrowLeft => cursor(b'D', modifiers, modes),
        Key::Home => cursor(b'H', modifiers, modes),
        Key::End => cursor(b'F', modifiers, modes),
        Key::Insert => tilde(2, modifiers),
        Key::Delete => tilde(3, modifiers),
        Key::PageUp => tilde(5, modifiers),
        Key::PageDown => tilde(6, modifiers),
        Key::F1 => function(b'P', modifiers),
        Key::F2 => function(b'Q', modifiers),
        Key::F3 => function(b'R', modifiers),
        Key::F4 => function(b'S', modifiers),
        Key::F5 => tilde(15, modifiers),
        Key::F6 => tilde(17, modifiers),
        Key::F7 => tilde(18, modifiers),
        Key::F8 => tilde(19, modifiers),
        Key::F9 => tilde(20, modifiers),
        Key::F10 => tilde(21, modifiers),
        Key::F11 => tilde(23, modifiers),
        Key::F12 => tilde(24, modifiers),
        _ => return None,
    };
    Some(bytes)
}

/// The control byte for Ctrl with `key`, as in `^A`…`^Z`, `^@`, `^[`.
fn control_byte(key: Key) -> Option<u8> {
    match key {
        Key::Space | Key::Num2 => Some(0x00),
        Key::OpenBracket => Some(ESC),
        Key::Backslash => Some(0x1c),
        Key::CloseBracket => Some(0x1d),
        Key::Slash | Key::Minus => Some(0x1f),
        _ => match key.name().as_bytes() {
            [letter @ b'A'..=b'Z'] => Some(letter & 0x1f),
            _ => None,
        },
    }
}

fn alt_prefixed(modifiers: Modifiers, bytes: &[u8]) -> Vec<u8> {
    if modifiers.alt {
        [&[ESC], bytes].concat()
    } else {
        bytes.to_vec()
    }
}

/// The xterm modifier parameter: 1 plus Shift 1, Alt 2, Ctrl 4.
fn modifier_parameter(modifiers: Modifiers) -> Option<u8> {
    let value =
        u8::from(modifiers.shift) + 2 * u8::from(modifiers.alt) + 4 * u8::from(modifiers.ctrl);
    (value > 0).then_some(value + 1)
}

/// Cursor keys: `ESC [ A`, `ESC O A` in application mode, or
/// `ESC [ 1 ; m A` with modifiers.
fn cursor(final_byte: u8, modifiers: Modifiers, modes: InputModes) -> Vec<u8> {
    match modifier_parameter(modifiers) {
        Some(parameter) => format!("\x1b[1;{parameter}{}", char::from(final_byte)).into_bytes(),
        None if modes.application_cursor => vec![ESC, b'O', final_byte],
        None => vec![ESC, b'[', final_byte],
    }
}

/// F1–F4: `ESC O P`…, or `ESC [ 1 ; m P` with modifiers.
fn function(final_byte: u8, modifiers: Modifiers) -> Vec<u8> {
    modifier_parameter(modifiers).map_or_else(
        || vec![ESC, b'O', final_byte],
        |parameter| format!("\x1b[1;{parameter}{}", char::from(final_byte)).into_bytes(),
    )
}

/// Editing and function keys: `ESC [ n ~`, or `ESC [ n ; m ~`.
fn tilde(number: u8, modifiers: Modifiers) -> Vec<u8> {
    modifier_parameter(modifiers).map_or_else(
        || format!("\x1b[{number}~").into_bytes(),
        |parameter| format!("\x1b[{number};{parameter}~").into_bytes(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(key: Key, modifiers: Modifiers) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        }
    }

    fn bytes(event: &egui::Event) -> Option<Vec<u8>> {
        encode(event, InputModes::default())
    }

    #[test]
    fn text_and_ime_commits_are_sent_as_typed() {
        assert_eq!(
            bytes(&egui::Event::Text("ls -l".to_owned())),
            Some(b"ls -l".to_vec())
        );
        assert_eq!(
            bytes(&egui::Event::Ime(egui::ImeEvent::Commit("한글".to_owned()))),
            Some("한글".as_bytes().to_vec())
        );
    }

    #[test]
    fn ctrl_c_interrupts_and_ctrl_letters_send_control_bytes() {
        assert_eq!(bytes(&egui::Event::Copy), Some(vec![0x03]));
        assert_eq!(bytes(&egui::Event::Cut), Some(vec![0x18]));
        assert_eq!(bytes(&key(Key::D, Modifiers::CTRL)), Some(vec![0x04]));
        assert_eq!(bytes(&key(Key::L, Modifiers::CTRL)), Some(vec![0x0c]));
        assert_eq!(bytes(&key(Key::Space, Modifiers::CTRL)), Some(vec![0x00]));
        assert_eq!(
            bytes(&key(Key::OpenBracket, Modifiers::CTRL)),
            Some(vec![0x1b])
        );
        assert_eq!(
            bytes(&key(Key::D, Modifiers::CTRL | Modifiers::SHIFT)),
            None
        );
    }

    #[test]
    fn plain_letters_come_from_text_events_only() {
        assert_eq!(bytes(&key(Key::A, Modifiers::NONE)), None);
        assert_eq!(bytes(&key(Key::Space, Modifiers::NONE)), None);
        // Alt sends the escape prefix; the text event adds the letter.
        assert_eq!(bytes(&key(Key::B, Modifiers::ALT)), Some(vec![0x1b]));
    }

    #[test]
    fn editing_keys_send_xterm_sequences() {
        assert_eq!(
            bytes(&key(Key::Enter, Modifiers::NONE)),
            Some(b"\r".to_vec())
        );
        assert_eq!(
            bytes(&key(Key::Backspace, Modifiers::NONE)),
            Some(vec![0x7f])
        );
        assert_eq!(bytes(&key(Key::Tab, Modifiers::NONE)), Some(b"\t".to_vec()));
        assert_eq!(
            bytes(&key(Key::Tab, Modifiers::SHIFT)),
            Some(b"\x1b[Z".to_vec())
        );
        assert_eq!(bytes(&key(Key::Escape, Modifiers::NONE)), Some(vec![0x1b]));
        assert_eq!(
            bytes(&key(Key::Delete, Modifiers::NONE)),
            Some(b"\x1b[3~".to_vec())
        );
        assert_eq!(
            bytes(&key(Key::PageUp, Modifiers::SHIFT)),
            Some(b"\x1b[5;2~".to_vec())
        );
        assert_eq!(
            bytes(&key(Key::F1, Modifiers::NONE)),
            Some(b"\x1bOP".to_vec())
        );
        assert_eq!(
            bytes(&key(Key::F12, Modifiers::NONE)),
            Some(b"\x1b[24~".to_vec())
        );
    }

    #[test]
    fn cursor_keys_follow_the_cursor_mode_and_modifiers() {
        assert_eq!(
            bytes(&key(Key::ArrowUp, Modifiers::NONE)),
            Some(b"\x1b[A".to_vec())
        );
        let application = InputModes {
            application_cursor: true,
            ..InputModes::default()
        };
        assert_eq!(
            encode(&key(Key::ArrowLeft, Modifiers::NONE), application),
            Some(b"\x1bOD".to_vec())
        );
        assert_eq!(
            bytes(&key(Key::ArrowRight, Modifiers::CTRL)),
            Some(b"\x1b[1;5C".to_vec())
        );
    }

    #[test]
    fn paste_uses_carriage_returns_and_bracketed_mode() {
        let event = egui::Event::Paste("a\nb\r\nc".to_owned());
        assert_eq!(bytes(&event), Some(b"a\rb\rc".to_vec()));
        let bracketed = InputModes {
            bracketed_paste: true,
            ..InputModes::default()
        };
        assert_eq!(
            encode(&event, bracketed),
            Some(b"\x1b[200~a\rb\rc\x1b[201~".to_vec())
        );
    }

    #[test]
    fn released_keys_and_pointer_events_send_nothing() {
        let released = egui::Event::Key {
            key: Key::Enter,
            physical_key: None,
            pressed: false,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        assert_eq!(bytes(&released), None);
        assert!(is_keyboard(&released));
        let pointer = egui::Event::PointerGone;
        assert_eq!(bytes(&pointer), None);
        assert!(!is_keyboard(&pointer));
    }
}
