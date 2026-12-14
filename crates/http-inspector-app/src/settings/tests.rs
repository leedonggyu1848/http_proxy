use super::*;

#[test]
fn preferences_round_trip_through_the_settings_directory() -> Result<(), Box<dyn std::error::Error>>
{
    let directory = tempfile::tempdir()?;
    let settings = Settings::at(directory.path().join("settings"));
    let save_dir = directory.path().join("captures");
    assert_eq!(settings.theme(), ThemePreference::System);
    assert_eq!(settings.language(), LanguageSetting::System);
    assert_eq!(settings.body_store_limit_mib(), None);
    assert_eq!(settings.save_directory(), None);

    settings.save_theme(ThemePreference::Dark)?;
    settings.save_language(LanguageSetting::Korean)?;
    settings.save_body_store_limit_mib(128)?;
    settings.save_save_directory(&save_dir)?;

    assert_eq!(settings.theme(), ThemePreference::Dark);
    assert_eq!(settings.language(), LanguageSetting::Korean);
    assert_eq!(settings.body_store_limit_mib(), Some(128));
    assert_eq!(settings.save_directory(), Some(save_dir));
    Ok(())
}

#[test]
fn without_a_directory_loads_default_and_saves_fail() {
    let settings = Settings::unavailable();
    assert_eq!(settings.theme(), ThemePreference::System);
    assert_eq!(settings.language(), LanguageSetting::System);
    assert_eq!(settings.body_store_limit_mib(), None);
    assert_eq!(settings.save_directory(), None);
    assert!(matches!(
        settings.save_theme(ThemePreference::Light),
        Err(SaveError::DirectoryUnavailable)
    ));
    assert!(matches!(
        settings.save_language(LanguageSetting::English),
        Err(SaveError::DirectoryUnavailable)
    ));
    assert!(matches!(
        settings.save_body_store_limit_mib(1),
        Err(SaveError::DirectoryUnavailable)
    ));
    assert!(matches!(
        settings.save_save_directory(Path::new("/tmp/captures")),
        Err(SaveError::DirectoryUnavailable)
    ));
}
