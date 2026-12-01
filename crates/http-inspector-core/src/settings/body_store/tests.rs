use super::*;

#[test]
fn parses_only_valid_limits() {
    assert_eq!(parse_limit_mib("limit_mib=512\n"), Some(512));
    assert_eq!(parse_limit_mib("other=1\n limit_mib = 64 \n"), Some(64));
    assert_eq!(parse_limit_mib("limit_mib=1048576"), Some(1_048_576));
    for text in [
        "",
        "limit_mib=0",
        "limit_mib=x",
        "limit_mib=99999999",
        "limit_mib=1048577",
    ] {
        assert_eq!(parse_limit_mib(text), None, "{text}");
    }
}

#[test]
fn saves_and_replaces_limit_settings() -> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let nested = directory.path().join("settings");
    for limit in [64, 128] {
        save_limit_mib(&nested, limit)?;
        assert_eq!(
            fs::read_to_string(nested.join("body-store"))?,
            format!("limit_mib={limit}\n")
        );
        assert_eq!(load_limit_mib(&nested), Some(limit));
    }
    Ok(())
}

#[test]
fn missing_or_invalid_file_has_no_limit() -> io::Result<()> {
    let directory = tempfile::tempdir()?;
    assert_eq!(load_limit_mib(directory.path()), None);
    fs::write(directory.path().join("body-store"), "limit_mib=0\n")?;
    assert_eq!(load_limit_mib(directory.path()), None);
    Ok(())
}

#[test]
fn reads_a_file_in_the_existing_format() -> io::Result<()> {
    let directory = tempfile::tempdir()?;
    fs::write(
        directory.path().join("body-store"),
        "other=1\n limit_mib = 64 \n",
    )?;
    assert_eq!(load_limit_mib(directory.path()), Some(64));
    Ok(())
}
