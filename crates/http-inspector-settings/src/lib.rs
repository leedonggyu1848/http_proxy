//! Application settings rules that do not depend on the user interface:
//! storage locations, the proxy listener port, and the theme, language,
//! body store limit, and save directory preferences.

use std::io::{self, Write as _};
use std::path::Path;

pub mod body_store;
pub mod language;
pub mod paths;
pub mod port;
pub mod save_directory;
pub mod theme;

/// The first occurrence wins, even when its value is invalid.
fn setting_value<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    text.lines()
        .filter_map(|line| line.split_once('='))
        .find(|(key, _)| key.trim() == name)
        .map(|(_, value)| value.trim())
}

fn save_line(directory: &Path, name: &str, value: impl std::fmt::Display) -> io::Result<()> {
    http_inspector_file::replace_with_parents(&directory.join(name), |file| {
        writeln!(file, "{value}")
    })
}

#[cfg(test)]
mod tests {
    use super::setting_value;

    #[test]
    fn keeps_the_first_key_even_when_its_value_is_empty() {
        let text = "invalid\n other=abc\r\n proxy_port =  \r\nproxy_port=8080\n";
        assert_eq!(setting_value(text, "proxy_port"), Some(""));
        assert_eq!(setting_value(text, "other"), Some("abc"));
        assert_eq!(setting_value(text, "port"), None);
    }
}
