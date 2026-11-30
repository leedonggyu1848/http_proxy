use super::{PortChoice, start_error_text};
use crate::ui::i18n::Language;
use http_inspector_core::settings::port::{PortOrigin, PortSaveError, ProxyPort};
use std::io;

#[test]
fn remember_reports_typed_errors_and_skips_non_user_ports() -> Result<(), Box<dyn std::error::Error>>
{
    let port = ProxyPort::parse("8080").map_err(|error| error.to_string())?;
    let mut choice = PortChoice {
        text: port.to_string(),
        origin: PortOrigin::User,
        settings_directory: None,
        launch_warning: None,
    };
    assert!(matches!(
        choice.remember(port),
        Err(PortSaveError::SettingsDirectoryUnavailable)
    ));
    let file = tempfile::NamedTempFile::new()?;
    choice.settings_directory = Some(file.path().to_path_buf());
    assert!(matches!(choice.remember(port), Err(PortSaveError::Save(_))));
    choice.origin = PortOrigin::Environment;
    assert!(choice.remember(port).is_ok());
    Ok(())
}

#[test]
fn explains_an_occupied_port() -> io::Result<()> {
    let occupied = std::net::TcpListener::bind("127.0.0.1:0")?;
    let port = ProxyPort::from(occupied.local_addr()?.port());
    let Err(error) = http_inspector_core::interception::ProxyHandle::start(
        http_inspector_core::interception::ProxyConfig::loopback(port.value()),
    ) else {
        return Err(io::Error::other("binding an occupied port succeeded"));
    };
    let text = start_error_text(&error, port, Language::English);
    assert!(text.contains("already in use"), "{text}");
    assert!(text.contains(&port.to_string()), "{text}");
    let ko = start_error_text(&error, port, Language::Korean);
    assert!(ko.contains("이미 사용 중"), "{ko}");
    assert!(ko.contains(&port.to_string()), "{ko}");
    Ok(())
}
