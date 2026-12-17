//! A response gets a single format. A specific MIME type takes precedence
//! over a misleading filename, except for MP4 segments served as full MP4s.

use http_inspector_exchange::{CapturedResponse, MediaType};
use http_inspector_hls::HlsUrl;
use http_inspector_store::body_store::{preferred_extension, suggested_file_name};

use crate::settings::{DownloadFormat, MediaSettings};

pub(super) fn file(
    url: &HlsUrl,
    response: &CapturedResponse,
    settings: &MediaSettings,
) -> Option<(String, String)> {
    let path = suggested_file_name(url.as_str(), None);
    let disposition = response.headers().get("content-disposition").next();
    let attachment = suggested_file_name("", disposition);
    let source = attachment
        .as_deref()
        .or(path.as_deref())
        .unwrap_or("response");
    let path_ext = path.as_deref().and_then(extension);
    let source_ext = attachment.as_deref().and_then(extension);
    let path_ext = path_ext.as_deref();
    let ext = source_ext.as_deref().or(path_ext);
    let media = response.media_type();
    let essence = media.map_or("", MediaType::essence);
    if [ext, path_ext]
        .into_iter()
        .flatten()
        .any(|value| matches!(value, "mpd" | "m3u8"))
        || matches!(
            essence,
            "application/dash+xml"
                | "application/vnd.apple.mpegurl"
                | "application/x-mpegurl"
                | "application/mpegurl"
                | "audio/mpegurl"
                | "audio/x-mpegurl"
        )
    {
        return None;
    }

    let candidate = match (ext, path_ext) {
        (Some("m4s"), _) | (_, Some("m4s")) => Some("m4s"),
        (Some("ts"), _) | (_, Some("ts")) => Some("ts"),
        _ => ext,
    };
    let suffix = match essence {
        "" | "application/octet-stream" | "binary/octet-stream" => candidate?,
        "video/mp4" | "audio/mp4" | "application/mp4" | "text/plain"
            if matches!(candidate, Some("ts" | "m4s")) =>
        {
            candidate?
        }
        "application/xhtml+xml" => "html",
        "image/jpg" | "image/pjpeg" => "jpg",
        "application/x-javascript" | "text/ecmascript" | "application/ecmascript" => "js",
        "application/x-zip-compressed" => "zip",
        "application/font-woff" | "application/x-font-woff" => "woff",
        "application/mp4" => "mp4",
        "audio/iso.segment" => "m4s",
        "audio/mp3" => "mp3",
        "audio/x-aac" => "aac",
        _ if media.is_some_and(MediaType::is_json) => "json",
        _ => preferred_extension(essence).unwrap_or(""),
    };
    let (suffix, label) = select(suffix, candidate, settings)?;
    let stem = source.rsplit_once('.').map_or(source, |(stem, _)| stem);
    let stem = if reserved(stem) { "response" } else { stem };
    Some((format!("{stem}.{suffix}"), label))
}

fn extension(name: &str) -> Option<String> {
    name.rsplit_once('.')
        .map(|(_, suffix)| suffix.to_ascii_lowercase())
}

fn select<'a>(
    suffix: &'a str,
    candidate: Option<&'a str>,
    settings: &MediaSettings,
) -> Option<(&'a str, String)> {
    let format = by_extension(suffix);
    if let Some(kind) = format.filter(|kind| settings.formats.contains(kind)) {
        // A plain text response may be a log with its own selected suffix.
        if kind == DownloadFormat::Text
            && let Some(ext) = candidate
            && by_extension(ext).is_none()
            && selected_extra(ext, settings)
        {
            return Some((ext, ext.to_ascii_uppercase()));
        }
        let ext = candidate
            .filter(|s| by_extension(s) == Some(kind))
            .unwrap_or(suffix);
        return Some((ext, kind.label().to_owned()));
    }
    let ext = candidate?;
    // An explicit extension can select a built-in format independently. For
    // custom types, accept unknown vendor MIME types and plain text logs,
    // but never relabel a recognized response such as an HTML login page.
    let compatible = by_extension(ext).map_or_else(
        || matches!(suffix, "" | "txt") || suffix == ext,
        |kind| format == Some(kind),
    );
    (compatible && selected_extra(ext, settings)).then(|| (ext, ext.to_ascii_uppercase()))
}

fn selected_extra(ext: &str, settings: &MediaSettings) -> bool {
    settings.extra_extensions.iter().any(|entry| {
        entry
            .strip_prefix('.')
            .unwrap_or(entry)
            .eq_ignore_ascii_case(ext)
    })
}

fn by_extension(suffix: &str) -> Option<DownloadFormat> {
    use DownloadFormat as F;
    Some(match suffix {
        "jpg" | "jpeg" | "jpe" | "jfif" => F::Jpeg,
        "png" => F::Png,
        "gif" => F::Gif,
        "webp" => F::WebP,
        "avif" => F::Avif,
        "svg" => F::Svg,
        "bmp" => F::Bmp,
        "ico" => F::Ico,
        "html" | "htm" | "xhtml" => F::Html,
        "css" => F::Css,
        "js" | "mjs" | "cjs" => F::JavaScript,
        "json" => F::Json,
        "xml" => F::Xml,
        "txt" => F::Text,
        "csv" => F::Csv,
        "pdf" => F::Pdf,
        "zip" => F::Zip,
        "mp4" | "m4v" | "m4a" => F::Mp4,
        "webm" => F::WebM,
        "mp3" => F::Mp3,
        "aac" => F::Aac,
        "ts" => F::Ts,
        "m4s" => F::M4s,
        "woff" => F::Woff,
        "woff2" => F::Woff2,
        _ => return None,
    })
}

fn reserved(stem: &str) -> bool {
    let base = stem
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    matches!(
        base.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || base
        .strip_prefix("COM")
        .or_else(|| base.strip_prefix("LPT"))
        .is_some_and(|n| {
            matches!(
                n,
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
}
