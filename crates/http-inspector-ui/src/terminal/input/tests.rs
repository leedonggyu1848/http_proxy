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

#[test]
fn mac_cmd_keys_stay_available_for_app_shortcuts_while_ctrl_goes_to_shell() {
    let mac_cmd = Modifiers::MAC_CMD | Modifiers::COMMAND;
    let ctrl_cmd = Modifiers::CTRL | Modifiers::COMMAND;

    assert!(!is_keyboard(&key(Key::Num1, mac_cmd)));
    assert!(!is_keyboard(&key(Key::Num2, mac_cmd)));
    assert!(is_keyboard(&key(Key::Num3, mac_cmd)));
    assert!(is_keyboard(&key(Key::Num1, ctrl_cmd)));
    assert!(is_keyboard(&key(Key::Num2, ctrl_cmd)));
    assert_eq!(bytes(&key(Key::Num2, ctrl_cmd)), Some(vec![0x00]));
}
