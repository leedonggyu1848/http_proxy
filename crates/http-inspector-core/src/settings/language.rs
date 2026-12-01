//! Reading and remembering the interface language preference.

use std::fs;
use std::io::{self, Write as _};
use std::path::Path;

use http_inspector_file::{ExistingFile, publish};

const LANGUAGE_FILE: &str = "language";

/// Which interface language the user chose.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum LanguageSetting {
    /// Follow the process locale.
    #[default]
    System,
    English,
    Korean,
}

impl LanguageSetting {
    /// Every setting, in menu order.
    pub const ALL: [Self; 3] = [Self::System, Self::English, Self::Korean];

    /// Text written to the settings file.
    #[must_use]
    pub const fn storage_value(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::English => "en",
            Self::Korean => "ko",
        }
    }

    /// Parses stored text, ignoring case and surrounding whitespace.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        match text.trim().to_ascii_lowercase().as_str() {
            "system" => Some(Self::System),
            "en" | "english" => Some(Self::English),
            "ko" | "korean" => Some(Self::Korean),
            _ => None,
        }
    }
}

/// Loads the saved language from the settings `directory`; a missing or
/// unrecognized file means `System`.
#[must_use]
pub fn load_language(directory: &Path) -> LanguageSetting {
    fs::read_to_string(directory.join(LANGUAGE_FILE))
        .ok()
        .and_then(|text| LanguageSetting::parse(&text))
        .unwrap_or_default()
}

/// Saves the language in the settings `directory`, creating it when needed.
pub fn save_language(directory: &Path, setting: LanguageSetting) -> io::Result<()> {
    fs::create_dir_all(directory)?;
    publish(
        &directory.join(LANGUAGE_FILE),
        ExistingFile::Replace,
        |file| writeln!(file, "{}", setting.storage_value()),
    )
}

#[cfg(test)]
mod tests;
