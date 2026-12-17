//! DASH manifest inspection and download error text.
//!
//! Messages are fixed text plus the track kind and segment number. Error detail
//! strings from the download worker are never shown, so a signed URL or header
//! value cannot reach the screen even if one slipped into a detail.

use http_inspector_app::dash::{
    DashDownloadError, DashInspectError, DashLimit, DashParseError, DashSegmentRole,
    DashSelectionError, DashTrackKind, DashUnsupported,
};

use crate::i18n::Language;

const fn pick(lang: Language, en: &'static str, ko: &'static str) -> &'static str {
    match lang {
        Language::English => en,
        Language::Korean => ko,
    }
}

/// Translates why a manifest or representation is outside the supported subset.
#[must_use]
pub const fn dash_unsupported(lang: Language, reason: &DashUnsupported) -> &'static str {
    match reason {
        DashUnsupported::Dynamic => pick(
            lang,
            "Live (dynamic) manifests are not supported",
            "라이브(동적) 매니페스트는 지원하지 않습니다",
        ),
        DashUnsupported::MultiplePeriods => pick(
            lang,
            "Manifests with several periods are not supported",
            "Period가 여러 개인 매니페스트는 지원하지 않습니다",
        ),
        DashUnsupported::Protected => pick(
            lang,
            "Protected (DRM) content is not supported",
            "보호된(DRM) 콘텐츠는 지원하지 않습니다",
        ),
        DashUnsupported::Xlink => pick(
            lang,
            "Remote manifest parts (xlink) are not supported",
            "원격 매니페스트 조각(xlink)은 지원하지 않습니다",
        ),
        DashUnsupported::ByteRange => pick(
            lang,
            "Byte-range addressing is not supported",
            "바이트 범위 주소 지정은 지원하지 않습니다",
        ),
        DashUnsupported::WebM => pick(
            lang,
            "WebM media is not supported",
            "WebM 미디어는 지원하지 않습니다",
        ),
        DashUnsupported::UnknownContainer => pick(
            lang,
            "Unknown media container",
            "알 수 없는 미디어 컨테이너입니다",
        ),
        DashUnsupported::NoVideo => pick(
            lang,
            "No supported video representation",
            "지원하는 비디오 표현이 없습니다",
        ),
        DashUnsupported::UnsupportedTemplate => pick(
            lang,
            "This segment template is not supported",
            "이 세그먼트 템플릿은 지원하지 않습니다",
        ),
        DashUnsupported::MissingAddressing => pick(
            lang,
            "No segment addresses in the manifest",
            "매니페스트에 세그먼트 주소가 없습니다",
        ),
        DashUnsupported::EssentialProperty => pick(
            lang,
            "Requires an unsupported essential property",
            "지원하지 않는 필수 속성이 필요합니다",
        ),
        _ => pick(
            lang,
            "Unsupported manifest",
            "지원하지 않는 매니페스트입니다",
        ),
    }
}

const fn dash_parse_error(lang: Language, error: &DashParseError) -> &'static str {
    match error {
        DashParseError::Unsupported(reason) => dash_unsupported(lang, reason),
        DashParseError::TooLarge => pick(
            lang,
            "The manifest is too large",
            "매니페스트가 너무 큽니다",
        ),
        DashParseError::NotXml => pick(
            lang,
            "The response is not an XML manifest",
            "응답이 XML 매니페스트가 아닙니다",
        ),
        DashParseError::Forbidden(_) => pick(
            lang,
            "The manifest uses blocked XML features",
            "매니페스트가 차단된 XML 기능을 사용합니다",
        ),
        DashParseError::LimitExceeded(limit) => match limit {
            DashLimit::Duration => pick(
                lang,
                "The manifest duration is out of range",
                "매니페스트 길이가 범위를 벗어났습니다",
            ),
            _ => pick(
                lang,
                "The manifest exceeds a safety limit",
                "매니페스트가 안전 한도를 넘었습니다",
            ),
        },
        DashParseError::Malformed(_) | DashParseError::Url => pick(
            lang,
            "The manifest is malformed",
            "매니페스트 형식이 올바르지 않습니다",
        ),
    }
}

/// Translates [`DashInspectError`] into the active UI language.
#[must_use]
pub const fn dash_inspect_error(lang: Language, error: &DashInspectError) -> &'static str {
    match error {
        DashInspectError::InvalidUrl => pick(
            lang,
            "The manifest URL is invalid",
            "매니페스트 URL이 올바르지 않습니다",
        ),
        DashInspectError::IncompleteManifest => pick(
            lang,
            "The captured manifest is incomplete",
            "캡처된 매니페스트가 완전하지 않습니다",
        ),
        DashInspectError::ManifestTooLarge => pick(
            lang,
            "The manifest is too large",
            "매니페스트가 너무 큽니다",
        ),
        DashInspectError::DecodeFailed => pick(
            lang,
            "The manifest body could not be decoded",
            "매니페스트 본문을 디코딩하지 못했습니다",
        ),
        DashInspectError::Parse(error) => dash_parse_error(lang, error),
    }
}

const fn track_name(lang: Language, kind: DashTrackKind) -> &'static str {
    match kind {
        DashTrackKind::Video | DashTrackKind::Muxed => pick(lang, "video", "비디오"),
        DashTrackKind::Audio => pick(lang, "audio", "오디오"),
    }
}

/// Where a failure happened: track and segment number, never a URL.
fn place(lang: Language, track: DashTrackKind, segment: DashSegmentRole) -> String {
    let name = track_name(lang, track);
    match (lang, segment) {
        (Language::English, DashSegmentRole::Init) => format!("{name} init segment"),
        (Language::English, DashSegmentRole::Media(index)) => {
            format!("{name} segment #{}", index + 1)
        }
        (Language::Korean, DashSegmentRole::Init) => format!("{name} 초기화 세그먼트"),
        (Language::Korean, DashSegmentRole::Media(index)) => {
            format!("{name} 세그먼트 #{}", index + 1)
        }
    }
}

/// Translates [`DashDownloadError`] into the active UI language.
#[must_use]
pub fn dash_download_error(lang: Language, error: &DashDownloadError) -> String {
    match lang {
        Language::English => dash_download_error_en(error),
        Language::Korean => dash_download_error_ko(error),
    }
}

fn dash_download_error_en(error: &DashDownloadError) -> String {
    let lang = Language::English;
    match error {
        DashDownloadError::EmptyTrack(kind) => {
            format!("The {} track has no segments", track_name(lang, *kind))
        }
        DashDownloadError::MissingInit(kind) => {
            format!("The {} track has no init segment", track_name(lang, *kind))
        }
        DashDownloadError::HttpStatus { resource, status } => {
            format!(
                "HTTP {status} on {}",
                place(lang, resource.track, resource.role)
            )
        }
        DashDownloadError::Transfer { resource, .. } => {
            format!(
                "Transfer failed on {}",
                place(lang, resource.track, resource.role)
            )
        }
        DashDownloadError::CacheRead { resource, .. } => {
            format!(
                "Cached {} could not be read",
                place(lang, resource.track, resource.role)
            )
        }
        DashDownloadError::InvalidMedia { resource } => {
            format!(
                "Invalid media in {}",
                place(lang, resource.track, resource.role)
            )
        }
        DashDownloadError::TooLarge => "The tracks exceed the size limit".to_owned(),
        DashDownloadError::FfmpegMissing => "ffmpeg is not installed".to_owned(),
        DashDownloadError::Conversion(_) => "MP4 conversion failed (FFmpeg)".to_owned(),
        DashDownloadError::TlsSetup(_) => "TLS setup failed".to_owned(),
        DashDownloadError::Io(_) => "File write failed".to_owned(),
    }
}

fn dash_download_error_ko(error: &DashDownloadError) -> String {
    let lang = Language::Korean;
    match error {
        DashDownloadError::EmptyTrack(kind) => {
            format!("{} 트랙에 세그먼트가 없습니다", track_name(lang, *kind))
        }
        DashDownloadError::MissingInit(kind) => {
            format!(
                "{} 트랙에 초기화 세그먼트가 없습니다",
                track_name(lang, *kind)
            )
        }
        DashDownloadError::HttpStatus { resource, status } => {
            format!(
                "{}에서 HTTP {status} 오류",
                place(lang, resource.track, resource.role)
            )
        }
        DashDownloadError::Transfer { resource, .. } => {
            format!("{} 전송 실패", place(lang, resource.track, resource.role))
        }
        DashDownloadError::CacheRead { resource, .. } => {
            format!(
                "캐시된 {} 읽기 실패",
                place(lang, resource.track, resource.role)
            )
        }
        DashDownloadError::InvalidMedia { resource } => {
            format!(
                "{}의 미디어가 올바르지 않습니다",
                place(lang, resource.track, resource.role)
            )
        }
        DashDownloadError::TooLarge => "트랙 크기가 한도를 넘었습니다".to_owned(),
        DashDownloadError::FfmpegMissing => "ffmpeg가 설치되어 있지 않습니다".to_owned(),
        DashDownloadError::Conversion(_) => "MP4 변환 실패(FFmpeg)".to_owned(),
        DashDownloadError::TlsSetup(_) => "TLS 설정 실패".to_owned(),
        DashDownloadError::Io(_) => "파일 쓰기 실패".to_owned(),
    }
}

/// Fixed tooltip for a failed DASH segment row, never exposing worker details or URLs.
#[must_use]
pub fn dash_segment_failure(
    lang: Language,
    track: DashTrackKind,
    role: DashSegmentRole,
    status: Option<u16>,
) -> String {
    let target = place(lang, track, role);
    match (lang, status) {
        (Language::English, Some(code)) => format!("HTTP {code} on {target}"),
        (Language::Korean, Some(code)) => format!("{target}에서 HTTP {code} 오류"),
        (Language::English, None) => format!("Failed on {target}"),
        (Language::Korean, None) => format!("{target} 실패"),
    }
}

/// Translates [`DashSelectionError`] into the active UI language.
#[must_use]
pub const fn dash_selection_error(lang: Language, error: DashSelectionError) -> &'static str {
    match error {
        DashSelectionError::OutOfRange
        | DashSelectionError::NotPrimary
        | DashSelectionError::NotAudio => pick(
            lang,
            "Selected representation is not available",
            "선택한 표현을 사용할 수 없습니다",
        ),
        DashSelectionError::AudioWithMuxed => pick(
            lang,
            "Muxed video already includes audio",
            "오디오가 포함된 비디오에는 별도 오디오를 선택할 수 없습니다",
        ),
    }
}
