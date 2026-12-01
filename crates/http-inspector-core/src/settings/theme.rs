//! Reading and remembering the color theme preference.

use std::fs;
use std::io::{self, Write as _};
use std::path::Path;

use http_inspector_file::{ExistingFile, publish};

const THEME_FILE: &str = "theme";

/// Which color theme the user chose.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ThemePreference {
    /// Follow the operating system.
    #[default]
    System,
    Light,
    Dark,
}

impl ThemePreference {
    /// Parses the stored text. Anything unrecognized means `System`.
    #[must_use]
    pub fn parse(text: &str) -> Self {
        match text.trim() {
            "Light" => Self::Light,
            "Dark" => Self::Dark,
            _ => Self::System,
        }
    }

    /// Text written to the settings file.
    #[must_use]
    pub const fn storage_value(self) -> &'static str {
        match self {
            Self::System => "System",
            Self::Light => "Light",
            Self::Dark => "Dark",
        }
    }
}

/// Loads the saved theme from the settings `directory`; a missing or
/// unreadable file means `System`.
#[must_use]
pub fn load_theme(directory: &Path) -> ThemePreference {
    fs::read_to_string(directory.join(THEME_FILE)).map_or(ThemePreference::System, |text| {
        ThemePreference::parse(&text)
    })
}

/// Saves the theme in the settings `directory`, creating it when needed.
pub fn save_theme(directory: &Path, preference: ThemePreference) -> io::Result<()> {
    fs::create_dir_all(directory)?;
    publish(&directory.join(THEME_FILE), ExistingFile::Replace, |file| {
        writeln!(file, "{}", preference.storage_value())
    })
}

#[cfg(test)]
mod tests;
