//! Reading and remembering the body store size limit.

use std::fs;
use std::io;
use std::path::Path;

use crate::save_line;

/// Largest limit, in MiB, that is accepted.
pub const MAX_LIMIT_MIB: u64 = 1024 * 1024;
const SETTINGS_FILE: &str = "body-store";
const LIMIT_KEY: &str = "limit_mib";

/// Parses the settings text. Only limits from 1 to [`MAX_LIMIT_MIB`] count.
#[must_use]
pub fn parse_limit_mib(text: &str) -> Option<u64> {
    crate::setting_value(text, LIMIT_KEY)?
        .parse::<u64>()
        .ok()
        .filter(|limit| (1..=MAX_LIMIT_MIB).contains(limit))
}

/// Loads the saved limit in MiB from the settings `directory`; `None` when
/// the file is missing or holds no valid limit.
#[must_use]
pub fn load_limit_mib(directory: &Path) -> Option<u64> {
    let text = fs::read_to_string(directory.join(SETTINGS_FILE)).ok()?;
    parse_limit_mib(&text)
}

/// Saves the limit in MiB in the settings `directory`, creating it when needed.
pub fn save_limit_mib(directory: &Path, limit_mib: u64) -> io::Result<()> {
    save_line(
        directory,
        SETTINGS_FILE,
        format_args!("{LIMIT_KEY}={limit_mib}"),
    )
}

#[cfg(test)]
mod tests;
