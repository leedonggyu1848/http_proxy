//! A selection may include both assembled streams and individual HTTP responses.

use super::{DownloadMode, MediaSettings};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DownloadFormat {
    Hls,
    Dash,
    Jpeg,
    Png,
    Gif,
    #[serde(rename = "webp")]
    WebP,
    Avif,
    Svg,
    Bmp,
    Ico,
    Html,
    Css,
    #[serde(rename = "javascript")]
    JavaScript,
    Json,
    Xml,
    Text,
    Csv,
    Pdf,
    Zip,
    Mp4,
    #[serde(rename = "webm")]
    WebM,
    Mp3,
    Aac,
    Ts,
    M4s,
    Woff,
    Woff2,
}

impl DownloadFormat {
    pub const STREAMS: [Self; 2] = [Self::Hls, Self::Dash];
    pub const IMAGES: [Self; 8] = [
        Self::Jpeg,
        Self::Png,
        Self::Gif,
        Self::WebP,
        Self::Avif,
        Self::Svg,
        Self::Bmp,
        Self::Ico,
    ];
    pub const DOCUMENTS: [Self; 7] = [
        Self::Html,
        Self::Css,
        Self::JavaScript,
        Self::Json,
        Self::Xml,
        Self::Text,
        Self::Csv,
    ];
    pub const FILES: [Self; 4] = [Self::Pdf, Self::Zip, Self::Woff, Self::Woff2];
    pub const MEDIA: [Self; 6] = [
        Self::Mp4,
        Self::WebM,
        Self::Mp3,
        Self::Aac,
        Self::Ts,
        Self::M4s,
    ];

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Hls => "HLS",
            Self::Dash => "DASH",
            Self::Jpeg => "JPEG",
            Self::Png => "PNG",
            Self::Gif => "GIF",
            Self::WebP => "WebP",
            Self::Avif => "AVIF",
            Self::Svg => "SVG",
            Self::Bmp => "BMP",
            Self::Ico => "ICO",
            Self::Html => "HTML",
            Self::Css => "CSS",
            Self::JavaScript => "JavaScript",
            Self::Json => "JSON",
            Self::Xml => "XML",
            Self::Text => "TXT",
            Self::Csv => "CSV",
            Self::Pdf => "PDF",
            Self::Zip => "ZIP",
            Self::Mp4 => "MP4",
            Self::WebM => "WebM",
            Self::Mp3 => "MP3",
            Self::Aac => "AAC",
            Self::Ts => "TS",
            Self::M4s => "M4S",
            Self::Woff => "WOFF",
            Self::Woff2 => "WOFF2",
        }
    }
}

// Older settings specified a mode for HLS and DASH without a format list.
pub(super) fn default_formats() -> BTreeSet<DownloadFormat> {
    DownloadFormat::STREAMS.into()
}

impl MediaSettings {
    #[must_use]
    pub fn enabled(&self) -> bool {
        self.mode != DownloadMode::Off
            && (!self.formats.is_empty() || !self.extra_extensions.is_empty())
    }

    #[must_use]
    pub fn has_streams(&self) -> bool {
        DownloadFormat::STREAMS
            .iter()
            .any(|format| self.formats.contains(format))
    }

    #[must_use]
    pub fn has_files(&self) -> bool {
        !self.extra_extensions.is_empty()
            || self
                .formats
                .iter()
                .any(|format| !DownloadFormat::STREAMS.contains(format))
    }

    /// File choices do not change the selected stream or its destination.
    /// Compare the rest of the policy too, so new fields default to a reset.
    pub(crate) fn same_stream_policy(&self, other: &Self) -> bool {
        if !self.enabled()
            || !other.enabled()
            || DownloadFormat::STREAMS
                .iter()
                .any(|kind| self.formats.contains(kind) != other.formats.contains(kind))
        {
            return false;
        }
        let mut updated = self.clone();
        updated.formats.clone_from(&other.formats);
        updated.extra_extensions.clone_from(&other.extra_extensions);
        updated == *other
    }

    #[must_use]
    pub fn valid_extensions(extensions: &[String]) -> bool {
        extensions.len() <= 64
            && extensions.iter().all(|extension| {
                let extension = extension.strip_prefix('.').unwrap_or(extension);
                (1..=16).contains(&extension.len())
                    && extension.bytes().all(|c| c.is_ascii_alphanumeric())
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::MediaSettingsError;

    #[test]
    fn missing_choices_keep_previous_scope_and_empty_choices_disable_saving()
    -> serde_json::Result<()> {
        let mut policy = MediaSettings {
            mode: DownloadMode::Full,
            ..MediaSettings::default()
        };
        let mut previous = serde_json::to_value(&policy)?;
        if let Some(fields) = previous.as_object_mut() {
            fields.remove("formats");
            fields.remove("extra_extensions");
        }
        let legacy: MediaSettings = serde_json::from_value(previous)?;
        assert!(legacy.enabled());
        assert_eq!(legacy.formats, DownloadFormat::STREAMS.into());
        assert!(!legacy.has_files());
        policy.formats.clear();
        let empty: MediaSettings = serde_json::from_slice(&serde_json::to_vec(&policy)?)?;
        assert!(!empty.enabled());
        assert!(!empty.has_streams());
        assert!(!empty.has_files());
        Ok(())
    }

    #[test]
    fn every_checkbox_and_extra_extension_round_trips() -> serde_json::Result<()> {
        let mut policy = MediaSettings {
            mode: DownloadMode::Playback,
            formats: DownloadFormat::IMAGES
                .into_iter()
                .chain(DownloadFormat::DOCUMENTS)
                .chain(DownloadFormat::MEDIA)
                .chain(DownloadFormat::FILES)
                .chain(DownloadFormat::STREAMS)
                .collect(),
            extra_extensions: vec!["epub".into(), ".LOG".into()],
            ..MediaSettings::default()
        };
        assert_eq!(policy.formats.len(), 27);
        assert!(policy.has_streams() && policy.has_files());
        assert_eq!(
            serde_json::from_slice::<MediaSettings>(&serde_json::to_vec(&policy)?)?,
            policy
        );
        policy.formats.clear();
        assert!(!policy.has_streams());
        assert!(policy.has_files() && policy.enabled());
        policy.mode = DownloadMode::Off;
        assert!(!policy.enabled());
        Ok(())
    }

    #[test]
    fn invalid_suffixes_fail_validation() {
        let mut policy = MediaSettings {
            directory: std::env::temp_dir(),
            ..MediaSettings::default()
        };
        for invalid in [
            "",
            ".",
            "../png",
            "*.txt",
            "tar.gz",
            "jpg ",
            "12345678901234567",
        ] {
            policy.extra_extensions = vec![invalid.into()];
            assert_eq!(policy.validate(), Err(MediaSettingsError::Extensions));
        }
        assert!(!MediaSettings::valid_extensions(&vec![
            String::from("bin");
            65
        ]));
        assert!(MediaSettings::valid_extensions(&[
            ".jpg".into(),
            "7Z".into()
        ]));
    }
}
