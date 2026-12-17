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
