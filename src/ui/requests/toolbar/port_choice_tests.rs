use super::start_error_text;
use crate::ui::i18n::Language;
use http_inspector_app::capture::{Capture, CaptureNotice};
use std::io;

#[test]
fn explains_an_occupied_port() -> io::Result<()> {
    let occupied = std::net::TcpListener::bind("127.0.0.1:0")?;
    let mut capture = Capture::detached();
    capture.set_port_text(occupied.local_addr()?.port().to_string());
    capture.start(None, || {});
    let Some(CaptureNotice::Start { port, error }) = capture.notice() else {
        return Err(io::Error::other("binding an occupied port succeeded"));
    };
    let text = start_error_text(error, *port, Language::English);
    assert!(text.contains("already in use"), "{text}");
    assert!(text.contains(&port.to_string()), "{text}");
    let ko = start_error_text(error, *port, Language::Korean);
    assert!(ko.contains("이미 사용 중"), "{ko}");
    assert!(ko.contains(&port.to_string()), "{ko}");
    Ok(())
}
