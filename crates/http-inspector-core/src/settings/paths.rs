//! Platform storage locations, resolved without changing the process environment.

use std::ffi::OsString;
use std::path::PathBuf;

/// Directory name this application uses under each platform base directory.
const APP_DIRECTORY: &str = "http-inspector";

/// Returns the application settings directory, ignoring invalid environment paths.
pub fn settings_directory(mut lookup: impl FnMut(&str) -> Option<OsString>) -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        macos_directory(&mut lookup)
    }
    #[cfg(not(target_os = "macos"))]
    {
        xdg_directory(&mut lookup, "XDG_CONFIG_HOME", ".config")
    }
}

/// Returns the CA directory, ignoring invalid environment paths.
pub fn ca_directory(mut lookup: impl FnMut(&str) -> Option<OsString>) -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    let directory = macos_directory(&mut lookup);
    #[cfg(not(target_os = "macos"))]
    let directory = xdg_directory(&mut lookup, "XDG_DATA_HOME", ".local/share");
    directory.map(|directory| directory.join("ca"))
}

/// Returns the body store root: a cache directory, because `/tmp` is often
/// RAM-backed and too small for video, and the bodies are disposable.
pub fn body_store_directory(mut lookup: impl FnMut(&str) -> Option<OsString>) -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    let directory =
        home_directory(&mut lookup).map(|home| home.join("Library/Caches").join(APP_DIRECTORY));
    #[cfg(not(target_os = "macos"))]
    let directory = xdg_directory(&mut lookup, "XDG_CACHE_HOME", ".cache");
    directory.map(|directory| directory.join("bodies"))
}

/// Returns the user's home directory from `HOME` when it is an absolute path.
pub fn home_directory(mut lookup: impl FnMut(&str) -> Option<OsString>) -> Option<PathBuf> {
    absolute_path(lookup("HOME"))
}

/// Returns the user data base directory shared by applications: an absolute
/// `XDG_DATA_HOME`, otherwise `$HOME/.local/share`.
pub fn data_home(mut lookup: impl FnMut(&str) -> Option<OsString>) -> Option<PathBuf> {
    xdg_base(&mut lookup, "XDG_DATA_HOME", ".local/share")
}

fn absolute_path(value: Option<OsString>) -> Option<PathBuf> {
    value.map(PathBuf::from).filter(|path| path.is_absolute())
}

fn xdg_base(
    lookup: &mut impl FnMut(&str) -> Option<OsString>,
    variable: &str,
    fallback: &str,
) -> Option<PathBuf> {
    absolute_path(lookup(variable))
        .or_else(|| home_directory(&mut *lookup).map(|home| home.join(fallback)))
}

#[cfg(any(test, not(target_os = "macos")))]
fn xdg_directory(
    lookup: &mut impl FnMut(&str) -> Option<OsString>,
    variable: &str,
    fallback: &str,
) -> Option<PathBuf> {
    xdg_base(lookup, variable, fallback).map(|base| base.join(APP_DIRECTORY))
}

#[cfg(any(test, target_os = "macos"))]
fn macos_directory(lookup: &mut impl FnMut(&str) -> Option<OsString>) -> Option<PathBuf> {
    home_directory(lookup).map(|home| home.join("Library/Application Support").join(APP_DIRECTORY))
}

#[cfg(test)]
mod tests;
