//! Reading and remembering the preferred save directory.

use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use http_inspector_file::{ExistingFile, publish};

const SAVE_DIRECTORY_FILE: &str = "save_directory";

fn parse_save_directory(text: &str) -> Option<PathBuf> {
    let trimmed = text.trim_end_matches(['\r', '\n']);
    if trimmed.is_empty() || trimmed.contains(['\r', '\n', '\0']) {
        return None;
    }
    let path = PathBuf::from(trimmed);
    path.is_absolute().then_some(path)
}

fn validate_save_directory(path: &Path) -> io::Result<&str> {
    let text = path.to_str().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "save directory path must be valid UTF-8",
        )
    })?;
    if !path.is_absolute() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "save directory path must be absolute",
        ));
    }
    if text.contains(['\r', '\n', '\0']) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "save directory path must not contain line breaks or NUL bytes",
        ));
    }
    Ok(text)
}

/// Loads the saved output directory from the settings `directory`; a missing,
/// unreadable, empty, relative, or multi-line file yields `None`.
#[must_use]
pub fn load_save_directory(directory: &Path) -> Option<PathBuf> {
    let text = fs::read_to_string(directory.join(SAVE_DIRECTORY_FILE)).ok()?;
    parse_save_directory(&text)
}

/// Saves the output directory in the settings `directory`, creating it when
/// needed. Rejects relative paths, non-UTF-8 paths, and paths containing line
/// breaks or NUL bytes.
pub fn save_save_directory(directory: &Path, path: &Path) -> io::Result<()> {
    let text = validate_save_directory(path)?;
    fs::create_dir_all(directory)?;
    publish(
        &directory.join(SAVE_DIRECTORY_FILE),
        ExistingFile::Replace,
        |file| writeln!(file, "{text}"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selection_survives_restart_and_creates_missing_directories() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let nested = directory.path().join("a").join("b");
        for target in [
            directory.path().join("first"),
            directory.path().join("second dir"),
        ] {
            save_save_directory(&nested, &target)?;
            assert_eq!(
                fs::read_to_string(nested.join(SAVE_DIRECTORY_FILE))?,
                format!("{}\n", target.display())
            );
            assert_eq!(load_save_directory(&nested), Some(target));
        }
        Ok(())
    }

    #[test]
    fn missing_file_returns_none() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        assert_eq!(load_save_directory(directory.path()), None);
        assert_eq!(load_save_directory(&directory.path().join("absent")), None);
        Ok(())
    }

    #[test]
    fn ignores_empty_relative_and_multiline_files() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let file = directory.path().join(SAVE_DIRECTORY_FILE);
        let first = directory.path().join("first");
        let second = directory.path().join("second");
        let valid = directory.path().join("valid");
        for contents in [
            String::new(),
            "\n".to_owned(),
            "   \n".to_owned(),
            "relative/path\n".to_owned(),
            "./relative\n".to_owned(),
            format!("{}\n{}\n", first.display(), second.display()),
            format!("{}\r{}\n", first.display(), second.display()),
            format!("{}\0nul\n", first.display()),
        ] {
            fs::write(&file, &contents)?;
            assert_eq!(load_save_directory(directory.path()), None, "{contents:?}");
        }

        fs::write(&file, format!("{}\r\n", valid.display()))?;
        assert_eq!(load_save_directory(directory.path()), Some(valid));
        Ok(())
    }

    #[test]
    fn rejects_invalid_paths_without_overwriting() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let saved = directory.path().join("saved");
        save_save_directory(directory.path(), &saved)?;

        for invalid in [
            PathBuf::new(),
            PathBuf::from("relative/path"),
            directory.path().join("bad\npath"),
            directory.path().join("bad\rpath"),
            directory.path().join("bad\0path"),
        ] {
            assert_eq!(
                save_save_directory(directory.path(), &invalid)
                    .err()
                    .map(|error| error.kind()),
                Some(io::ErrorKind::InvalidInput),
                "{invalid:?}"
            );
        }

        assert_eq!(load_save_directory(directory.path()), Some(saved));
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn rejects_non_utf8_paths_without_overwriting() -> io::Result<()> {
        use std::ffi::OsString;
        use std::os::unix::ffi::{OsStrExt as _, OsStringExt as _};

        let directory = tempfile::tempdir()?;
        let saved = directory.path().join("saved");
        save_save_directory(directory.path(), &saved)?;

        let mut bytes = directory.path().as_os_str().as_bytes().to_vec();
        bytes.extend_from_slice(b"/bad-\xff-path");
        let invalid = PathBuf::from(OsString::from_vec(bytes));
        assert!(invalid.is_absolute());
        assert_eq!(
            save_save_directory(directory.path(), &invalid)
                .err()
                .map(|error| error.kind()),
            Some(io::ErrorKind::InvalidInput)
        );
        assert_eq!(load_save_directory(directory.path()), Some(saved));
        Ok(())
    }
}
