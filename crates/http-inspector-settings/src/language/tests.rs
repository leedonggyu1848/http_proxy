use super::*;

#[test]
fn parses_known_settings_and_rejects_unknown_values() {
    assert_eq!(
        LanguageSetting::parse("system"),
        Some(LanguageSetting::System)
    );
    assert_eq!(
        LanguageSetting::parse("  EN \n"),
        Some(LanguageSetting::English)
    );
    assert_eq!(
        LanguageSetting::parse("english"),
        Some(LanguageSetting::English)
    );
    assert_eq!(
        LanguageSetting::parse("ko\n"),
        Some(LanguageSetting::Korean)
    );
    assert_eq!(LanguageSetting::parse("KO"), Some(LanguageSetting::Korean));
    assert_eq!(
        LanguageSetting::parse("korean"),
        Some(LanguageSetting::Korean)
    );
    assert_eq!(LanguageSetting::parse(""), None);
    assert_eq!(LanguageSetting::parse("ja"), None);
    assert_eq!(LanguageSetting::parse("ko_KR"), None);
}

#[test]
fn saves_and_loads_language_and_falls_back_on_invalid_file() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let nested = dir.path().join("nested");
    let path = nested.join("language");

    assert_eq!(load_language(&nested), LanguageSetting::System);

    for setting in LanguageSetting::ALL {
        save_language(&nested, setting)?;
        assert_eq!(
            fs::read_to_string(&path)?,
            format!("{}\n", setting.storage_value())
        );
        assert_eq!(load_language(&nested), setting);
    }

    fs::write(&path, "unexpected-value\n")?;
    assert_eq!(load_language(&nested), LanguageSetting::System);

    fs::write(&path, "")?;
    assert_eq!(load_language(&nested), LanguageSetting::System);
    Ok(())
}

#[test]
fn reads_a_file_in_the_existing_format() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    fs::write(dir.path().join("language"), "ko\n")?;
    assert_eq!(load_language(dir.path()), LanguageSetting::Korean);
    Ok(())
}
