//! Per-user media preferences. A broken policy must never silently
//! turn a restricted automatic download into an unrestricted one.

mod formats;
pub use formats::DownloadFormat;
use formats::default_formats;
use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::PathBuf;

use http_inspector_file::replace_with_parents;
use http_inspector_settings::paths;
use serde::{Deserialize, Serialize};

use super::{SaveError, Settings};
use crate::session::GraphHost;

const FILE: &str = "media-downloads.json";

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DownloadMode {
    Off,
    Full,
    Playback,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaQuality {
    Current,
    Highest,
    UpTo1080,
    UpTo720,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MediaSettings {
    pub mode: DownloadMode,
    /// Remember an explicit selection when switching automatic saving off.
    /// Re-enabling playback-only capture must not enable network requests.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paused_mode: Option<DownloadMode>,
    #[serde(default = "default_formats")]
    pub formats: BTreeSet<DownloadFormat>,
    #[serde(default)]
    pub extra_extensions: Vec<String>,
    pub quality: MediaQuality,
    pub directory: PathBuf,
    pub min_duration_secs: u32,
    pub min_segments: usize,
    pub concurrency: usize,
    pub allow_domains: Vec<String>,
    pub exclude_domains: Vec<String>,
    pub notify: bool,
    pub record_live: bool,
}

impl Default for MediaSettings {
    fn default() -> Self {
        Self {
            mode: DownloadMode::Off,
            paused_mode: None,
            formats: default_formats(),
            extra_extensions: Vec::new(),
            quality: MediaQuality::Current,
            directory: paths::home_directory(|key| std::env::var_os(key))
                .map_or_default(|home| home.join("Downloads").join("HTTP Inspector")),
            min_duration_secs: 30,
            min_segments: 2,
            concurrency: 2,
            allow_domains: Vec::new(),
            exclude_domains: Vec::new(),
            notify: true,
            record_live: true,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum MediaSettingsError {
    #[error("choose an absolute output directory")]
    Directory,
    #[error("enter host names without schemes, paths, ports, or wildcards")]
    Domains,
    #[error("enter file extensions separated by commas")]
    Extensions,
    #[error("media download limit out of range")]
    Limits,
}

impl MediaSettings {
    /// These additional formats and automatic downloads apply only on first use.
    fn first_use() -> Self {
        let mut policy = Self {
            mode: DownloadMode::Full,
            ..Self::default()
        };
        policy
            .formats
            .extend([DownloadFormat::Jpeg, DownloadFormat::Png]);
        policy
    }

    pub fn validate(&self) -> Result<(), MediaSettingsError> {
        if !self.directory.is_absolute()
            || self
                .directory
                .to_str()
                .is_none_or(|s| s.contains(['\r', '\n', '\0']))
        {
            return Err(MediaSettingsError::Directory);
        }
        if !(1..=8).contains(&self.concurrency)
            || !(1..=20).contains(&self.min_segments)
            || self.min_duration_secs > 86_400
        {
            return Err(MediaSettingsError::Limits);
        }
        if !Self::valid_extensions(&self.extra_extensions) {
            return Err(MediaSettingsError::Extensions);
        }
        if !Self::valid_domains(&self.allow_domains) || !Self::valid_domains(&self.exclude_domains)
        {
            return Err(MediaSettingsError::Domains);
        }
        Ok(())
    }

    /// Validate one domain list independently of errors in other preferences.
    #[must_use]
    pub fn valid_domains(domains: &[String]) -> bool {
        domains.iter().all(|host| valid_domain(host))
    }

    /// Rules match a whole domain or one of its subdomains. An exclusion wins
    /// even when it is more general than an allowed domain.
    #[must_use]
    pub fn allows_host(&self, host: &str) -> bool {
        let host = host.trim_end_matches('.');
        let matches = |rule: &String| {
            let domain = rule.trim().trim_end_matches('.');
            host.eq_ignore_ascii_case(domain)
                || host
                    .len()
                    .checked_sub(domain.len())
                    .and_then(|at| host.split_at_checked(at))
                    .is_some_and(|(prefix, suffix)| {
                        prefix.ends_with('.') && suffix.eq_ignore_ascii_case(domain)
                    })
        };
        !host.is_empty()
            && (self.allow_domains.is_empty() || self.allow_domains.iter().any(matches))
            && !self.exclude_domains.iter().any(matches)
    }
}

fn valid_domain(raw: &str) -> bool {
    let Ok(host) = GraphHost::parse(raw) else {
        return false;
    };
    let name = host.as_str();
    if let Some(ip) = name.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
        return ip.parse::<std::net::Ipv6Addr>().is_ok();
    }
    name.len() <= 253
        && name.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}

impl Settings {
    /// Only first use enables the defaults. Unreadable or invalid saved
    /// restrictions must never silently enable unrestricted downloads.
    #[must_use]
    pub fn media_downloads(&self) -> MediaSettings {
        let Some(directory) = self.directory() else {
            return MediaSettings::default();
        };
        let path = directory.join(FILE);
        let policy = match fs::read(&path) {
            Ok(bytes) => serde_json::from_slice::<MediaSettings>(&bytes).ok(),
            // A dangling symlink also returns NotFound. Only a missing entry
            // permits the first-use policy.
            Err(error)
                if error.kind() == io::ErrorKind::NotFound
                    && path
                        .symlink_metadata()
                        .is_err_and(|e| e.kind() == io::ErrorKind::NotFound) =>
            {
                Some(MediaSettings::first_use())
            }
            Err(_) => None,
        };
        policy
            .filter(|policy| policy.validate().is_ok())
            .unwrap_or_default()
    }

    pub fn save_media_downloads(&self, policy: &MediaSettings) -> Result<(), SaveError> {
        self.write(|directory| {
            policy
                .validate()
                .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
            replace_with_parents(&directory.join(FILE), |file| {
                serde_json::to_writer_pretty(file, policy).map_err(io::Error::other)
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preferences_are_atomic_and_fail_closed() -> Result<(), Box<dyn std::error::Error>> {
        let temp = tempfile::tempdir()?;
        let settings = Settings::at(temp.path());
        let mut policy = MediaSettings {
            directory: temp.path().to_owned(),
            mode: DownloadMode::Full,
            quality: MediaQuality::UpTo720,
            allow_domains: vec!["cdn.example".into()],
            ..MediaSettings::default()
        };
        let initial = settings.media_downloads();
        assert_eq!(initial.mode, DownloadMode::Full);
        assert!(initial.has_streams() && initial.has_files());
        settings.save_media_downloads(&MediaSettings::default())?;
        assert_eq!(settings.media_downloads().mode, DownloadMode::Off);
        settings.save_media_downloads(&policy)?;
        assert_eq!(settings.media_downloads(), policy);
        policy.concurrency = 0;
        assert!(settings.save_media_downloads(&policy).is_err());
        assert_eq!(settings.media_downloads().concurrency, 2);
        fs::write(temp.path().join(FILE), serde_json::to_vec(&policy)?)?;
        assert_eq!(settings.media_downloads().mode, DownloadMode::Off);
        fs::write(temp.path().join(FILE), r#"{"mode":"full"}"#)?;
        assert_eq!(settings.media_downloads().mode, DownloadMode::Off);
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn dangling_policy_link_never_enables_first_use_downloads() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let settings = Settings::at(temp.path());
        std::os::unix::fs::symlink("missing-policy", temp.path().join(FILE))?;
        assert_eq!(settings.media_downloads().mode, DownloadMode::Off);
        Ok(())
    }

    #[test]
    fn domain_filters_observe_label_boundaries_and_exclusion_precedence() {
        let mut policy = MediaSettings {
            directory: PathBuf::from("/tmp"),
            allow_domains: vec!["Example.org.".into(), "[::1]".into()],
            exclude_domains: vec!["ads.example.org".into()],
            ..MediaSettings::default()
        };
        assert_eq!(policy.validate(), Ok(()));
        assert!(policy.allows_host("EXAMPLE.ORG"));
        assert!(policy.allows_host("video.example.org."));
        assert!(policy.allows_host("[::1]"));
        assert!(!policy.allows_host("anotherexample.org"));
        assert!(!policy.allows_host("example.org.other"));
        assert!(!policy.allows_host("x.ads.example.org"));
        for invalid in [
            "",
            "https://example.org",
            "*.example.org",
            "cdn:80",
            "x,y",
            "a..b",
        ] {
            policy.allow_domains = vec![invalid.into()];
            assert_eq!(policy.validate(), Err(MediaSettingsError::Domains));
        }
    }
}
