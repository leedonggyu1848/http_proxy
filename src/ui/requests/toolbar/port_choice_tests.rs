use super::{notice_text, start_error_text};
use crate::ui::i18n::Language;
use http_inspector_app::capture::{CaptureNotice, ProxyPort, StartError};
use std::io;

#[test]
fn explains_an_occupied_port() -> Result<(), Box<dyn std::error::Error>> {
    let port = ProxyPort::parse("18080")?;
    let error = StartError::Bind(io::Error::from(io::ErrorKind::AddrInUse));
    let text = start_error_text(&error, port, Language::English);
    assert!(text.contains("already in use"), "{text}");
    assert!(text.contains(&port.to_string()), "{text}");
    let ko = start_error_text(&error, port, Language::Korean);
    assert!(ko.contains("이미 사용 중"), "{ko}");
    assert!(ko.contains(&port.to_string()), "{ko}");
    let notice = CaptureNotice::Start { port, error };
    assert_eq!(notice_text(&notice, Language::English), text);
    Ok(())
}
