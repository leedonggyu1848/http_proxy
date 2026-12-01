use super::*;

#[test]
fn invalid_settings_use_system() {
    assert_eq!(ThemePreference::parse("invalid"), ThemePreference::System);
    assert_eq!(ThemePreference::parse(""), ThemePreference::System);
    assert_eq!(ThemePreference::parse("Light\n"), ThemePreference::Light);
    // Matching is case sensitive, as in files written by earlier versions.
    assert_eq!(ThemePreference::parse("light"), ThemePreference::System);
    assert_eq!(ThemePreference::parse("DARK"), ThemePreference::System);
}

#[test]
fn selection_survives_restart() -> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    for (preference, expected) in [
        (ThemePreference::System, "System\n"),
        (ThemePreference::Light, "Light\n"),
        (ThemePreference::Dark, "Dark\n"),
    ] {
        save_theme(directory.path(), preference)?;
        assert_eq!(
            fs::read_to_string(directory.path().join("theme"))?,
            expected
        );
        assert_eq!(load_theme(directory.path()), preference);
    }
    Ok(())
}

#[test]
fn missing_file_uses_system() -> io::Result<()> {
    let directory = tempfile::tempdir()?;
    assert_eq!(load_theme(directory.path()), ThemePreference::System);
    assert_eq!(
        load_theme(&directory.path().join("absent")),
        ThemePreference::System
    );
    Ok(())
}

#[test]
fn reads_a_file_in_the_existing_format() -> io::Result<()> {
    let directory = tempfile::tempdir()?;
    fs::write(directory.path().join("theme"), "Dark\n")?;
    assert_eq!(load_theme(directory.path()), ThemePreference::Dark);
    Ok(())
}

#[test]
fn saving_creates_missing_directories() -> io::Result<()> {
    let directory = tempfile::tempdir()?;
    let nested = directory.path().join("a").join("b");
    save_theme(&nested, ThemePreference::Light)?;
    assert_eq!(load_theme(&nested), ThemePreference::Light);
    Ok(())
}
