use super::*;

fn args(values: &[&str]) -> Vec<OsString> {
    std::iter::once("http-proxy")
        .chain(values.iter().copied())
        .map(OsString::from)
        .collect()
}

#[test]
fn parses_ports_and_rejects_other_text() {
    assert_eq!(ProxyPort::parse(" 9090 "), Ok(ProxyPort(9090)));
    assert_eq!(ProxyPort::parse("0"), Ok(ProxyPort(0)));
    assert_eq!(ProxyPort::parse(""), Err(PortError::Empty));
    assert_eq!(
        ProxyPort::parse("65536"),
        Err(PortError::Invalid("65536".to_owned()))
    );
    assert!(ProxyPort::parse("-1").is_err());
}

#[test]
fn prefers_command_line_then_environment_then_saved() {
    let saved = Some(ProxyPort(7000));
    let launch = launch_port(args(&["--port", "9000"]), Some("8000".into()), saved);
    assert_eq!(
        (launch.port, launch.origin),
        (ProxyPort(9000), PortOrigin::CommandLine)
    );
    let launch = launch_port(args(&["--port=0"]), None, saved);
    assert_eq!(
        (launch.port, launch.origin),
        (ProxyPort(0), PortOrigin::CommandLine)
    );
    let launch = launch_port(args(&[]), Some("8000".into()), saved);
    assert_eq!(
        (launch.port, launch.origin),
        (ProxyPort(8000), PortOrigin::Environment)
    );
    let launch = launch_port(args(&[]), None, saved);
    assert_eq!(
        (launch.port, launch.origin),
        (ProxyPort(7000), PortOrigin::Saved)
    );
    let launch = launch_port(args(&[]), None, None);
    assert_eq!(
        (launch.port, launch.origin),
        (DEFAULT_PORT, PortOrigin::Default)
    );
    assert_eq!(launch.warning, None);
}

#[test]
fn reports_and_skips_invalid_overrides() {
    let launch = launch_port(args(&["--port", "http"]), Some("x".into()), None);
    assert_eq!(launch.port, DEFAULT_PORT);
    let warning = launch.warning.unwrap_or_default();
    assert!(warning.contains("--port ignored"), "{warning}");
    assert!(warning.contains(PORT_ENV), "{warning}");

    let launch = launch_port(args(&["--verbose"]), None, None);
    assert!(
        launch
            .warning
            .is_some_and(|text| text.contains("--verbose"))
    );
    let launch = launch_port(args(&["--port"]), None, None);
    assert!(
        launch
            .warning
            .is_some_and(|text| text.contains("needs a value"))
    );
}

#[test]
fn reads_settings_written_by_previous_versions() -> io::Result<()> {
    let directory = tempfile::tempdir()?;
    fs::write(directory.path().join("settings"), "proxy_port=9123\n")?;
    assert_eq!(load_port(directory.path()), Some(ProxyPort(9123)));
    fs::write(
        directory.path().join("settings"),
        "other=1\n proxy_port = 0 \n",
    )?;
    assert_eq!(load_port(directory.path()), Some(ProxyPort(0)));
    save_port(directory.path(), ProxyPort(18081))?;
    assert_eq!(
        fs::read_to_string(directory.path().join("settings"))?,
        "proxy_port=18081\n"
    );
    Ok(())
}

#[test]
fn saves_and_loads_the_port() -> io::Result<()> {
    let directory = tempfile::tempdir()?;
    let settings = directory.path().join("nested");
    assert_eq!(load_port(&settings), None);
    save_port(&settings, ProxyPort(18080))?;
    assert_eq!(load_port(&settings), Some(ProxyPort(18080)));
    save_port(&settings, ProxyPort(0))?;
    assert_eq!(load_port(&settings), Some(ProxyPort(0)));
    fs::write(settings.join(SETTINGS_FILE), "proxy_port=nope\n")?;
    assert_eq!(load_port(&settings), None);
    Ok(())
}
