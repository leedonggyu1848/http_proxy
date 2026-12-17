//! Saved UI preferences: theme, language, body store limit, and save directory.
//!
//! [`Settings`] resolves the settings directory once and reads and writes the
//! preference files inside it. The UI keeps the value and never touches the
//! backend settings paths itself.

mod media;

pub use media::{DownloadFormat, DownloadMode, MediaQuality, MediaSettings, MediaSettingsError};

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};

use http_inspector_settings::{body_store, language, paths, port, save_directory, theme};

pub use http_inspector_settings::body_store::MAX_LIMIT_MIB;
pub use http_inspector_settings::language::LanguageSetting;
pub use http_inspector_settings::port::LaunchPort;
pub use http_inspector_settings::theme::ThemePreference;

/// Reason a preference file could not be saved.
#[derive(Debug, thiserror::Error)]
pub enum SaveError {
    /// No settings directory could be resolved from the environment.
    #[error("settings directory unavailable")]
    DirectoryUnavailable,
    #[error(transparent)]
    Write(io::Error),
}

/// The settings directory and the preferences stored in it.
#[derive(Clone, Debug, Default)]
pub struct Settings {
    directory: Option<PathBuf>,
}

impl Settings {
    /// Resolves the settings directory from the process environment.
    #[must_use]
    pub fn from_environment() -> Self {
        Self {
            directory: paths::settings_directory(|name| std::env::var_os(name)),
        }
    }

    /// Uses `directory` for every preference file.
    #[must_use]
    pub fn at(directory: impl Into<PathBuf>) -> Self {
        Self {
            directory: Some(directory.into()),
        }
    }

    /// Settings without a directory: loads give defaults and saves fail.
    #[must_use]
    pub const fn unavailable() -> Self {
        Self { directory: None }
    }

    fn directory(&self) -> Option<&Path> {
        self.directory.as_deref()
    }

    /// Selects the port from launch arguments, the environment and saved settings.
    #[must_use]
    pub fn launch_port(&self, args: impl IntoIterator<Item = OsString>) -> LaunchPort {
        let saved = self.directory().and_then(port::load_port);
        port::launch_port(args, std::env::var_os(port::PORT_ENV), saved)
    }

    pub(crate) fn save_port(&self, port: port::ProxyPort) -> Result<(), port::PortSaveError> {
        let directory = self
            .directory()
            .ok_or(port::PortSaveError::SettingsDirectoryUnavailable)?;
        port::save_port(directory, port).map_err(port::PortSaveError::Save)
    }

    /// The saved theme, or `System` when none is stored.
    #[must_use]
    pub fn theme(&self) -> ThemePreference {
        self.directory()
            .map_or(ThemePreference::System, theme::load_theme)
    }

    /// Saves the theme.
    ///
    /// # Errors
    /// Fails without a settings directory or when the file cannot be written.
    pub fn save_theme(&self, preference: ThemePreference) -> Result<(), SaveError> {
        let directory = self.directory().ok_or(SaveError::DirectoryUnavailable)?;
        theme::save_theme(directory, preference).map_err(SaveError::Write)
    }

    /// The saved language, or `System` when none is stored.
    #[must_use]
    pub fn language(&self) -> LanguageSetting {
        self.directory()
            .map_or(LanguageSetting::System, language::load_language)
    }

    /// Saves the language.
    ///
    /// # Errors
    /// Fails without a settings directory or when the file cannot be written.
    pub fn save_language(&self, setting: LanguageSetting) -> Result<(), SaveError> {
        let directory = self.directory().ok_or(SaveError::DirectoryUnavailable)?;
        language::save_language(directory, setting).map_err(SaveError::Write)
    }

    /// The saved body store limit in MiB, when one is stored.
    #[must_use]
    pub fn body_store_limit_mib(&self) -> Option<u64> {
        self.directory().and_then(body_store::load_limit_mib)
    }

    /// Saves the body store limit in MiB.
    ///
    /// # Errors
    /// Fails without a settings directory or when the file cannot be written.
    pub fn save_body_store_limit_mib(&self, limit_mib: u64) -> Result<(), SaveError> {
        let directory = self.directory().ok_or(SaveError::DirectoryUnavailable)?;
        body_store::save_limit_mib(directory, limit_mib).map_err(SaveError::Write)
    }

    /// The saved output directory, when one is stored.
    #[must_use]
    pub fn save_directory(&self) -> Option<PathBuf> {
        self.directory()
            .and_then(save_directory::load_save_directory)
    }

    /// Saves the output directory.
    ///
    /// # Errors
    /// Fails without a settings directory, when `path` is not a valid absolute
    /// single-line UTF-8 path, or when the file cannot be written.
    pub fn save_save_directory(&self, path: &Path) -> Result<(), SaveError> {
        let directory = self.directory().ok_or(SaveError::DirectoryUnavailable)?;
        save_directory::save_save_directory(directory, path).map_err(SaveError::Write)
    }
}

/// Where HTTPS inspection stores the local CA for this user.
#[must_use]
pub fn ca_directory() -> Option<PathBuf> {
    paths::ca_directory(|name| std::env::var_os(name))
}

/// Where this session's body store keeps its files, when it can be resolved.
#[must_use]
pub fn body_store_directory() -> Option<PathBuf> {
    paths::body_store_directory(|name: &str| -> Option<OsString> { std::env::var_os(name) })
}

#[cfg(test)]
mod tests;
