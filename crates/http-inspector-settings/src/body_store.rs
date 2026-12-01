//! Reading and remembering the body store size limit.

use std::fs;
use std::io::{self, Write as _};
use std::path::Path;

use http_inspector_file::{ExistingFile, publish};

/// Largest limit, in MiB, that is accepted.
pub const MAX_LIMIT_MIB: u64 = 1024 * 1024;
const SETTINGS_FILE: &str = "body-store";
const LIMIT_KEY: &str = "limit_mib";

/// Parses the settings text. Only limits from 1 to [`MAX_LIMIT_MIB`] count.
#[must_use]
pub fn parse_limit_mib(text: &str) -> Option<u64> {
    text.lines()
        .filter_map(|line| line.split_once('='))
        .find(|(key, _)| key.trim() == LIMIT_KEY)
        .and_then(|(_, value)| value.trim().parse::<u64>().ok())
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
    fs::create_dir_all(directory)?;
    publish(
        &directory.join(SETTINGS_FILE),
        ExistingFile::Replace,
        |file| writeln!(file, "{LIMIT_KEY}={limit_mib}"),
    )
}

#[cfg(test)]
mod tests;
