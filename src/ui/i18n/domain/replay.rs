//! Replay, search matcher, and curl export error text.

use http_inspector_app::analysis::search::MatcherError;
use http_inspector_app::interop::curl::CurlUnavailable;
use http_inspector_app::replay::{
    REPLAY_BODY_FILE_LIMIT_BYTES, ReplayBodyFileError, ReplayError, ReplayHeaderError,
    ReplayUrlError,
};

use crate::ui::i18n::Language;

#[must_use]
pub(crate) const fn replay_url_error(lang: Language, error: ReplayUrlError) -> &'static str {
    match error {
        ReplayUrlError::Truncated => lang.pick(
            "The captured URL was truncated; enter the complete URL",
            "캡처된 URL이 잘렸습니다. 전체 URL을 입력하세요",
        ),
        ReplayUrlError::Invalid => lang.pick("Invalid URL", "잘못된 URL입니다"),
        ReplayUrlError::UnsupportedSchemeOrMissingHost => lang.pick(
            "Use an absolute http:// or https:// URL",
            "절대 http:// 또는 https:// URL을 입력하세요",
        ),
        ReplayUrlError::CredentialsOrFragment => lang.pick(
            "URL credentials and fragments are not supported",
            "URL 자격 증명과 프래그먼트(#)는 지원하지 않습니다",
        ),
        ReplayUrlError::TargetsProxy => lang.pick(
            "The URL targets this proxy itself",
            "이 프록시 자체를 대상으로 하는 URL은 보낼 수 없습니다",
        ),
        ReplayUrlError::MissingAuthority => {
            lang.pick("Missing URL authority", "URL 호스트 정보가 없습니다")
        }
        ReplayUrlError::InvalidHost => lang.pick("Invalid Host", "잘못된 Host 값입니다"),
    }
}

#[must_use]
pub(crate) fn replay_header_error(lang: Language, error: &ReplayHeaderError) -> String {
    match error {
        ReplayHeaderError::InvalidName { name } => match lang {
            Language::English => format!("Invalid header name: {name}"),
            Language::Korean => format!("잘못된 헤더 이름: {name}"),
        },
        ReplayHeaderError::RedactedValue => match lang {
            Language::English => "Enter redacted header values or disable their rows".to_owned(),
            Language::Korean => "가려진 헤더의 값을 입력하거나 해당 행을 비활성화하세요".to_owned(),
        },
        ReplayHeaderError::NonUtf8Value { name } => match lang {
            Language::English => format!(
                "Header {name} was captured with non-UTF-8 bytes and cannot be reproduced; re-enter its value or disable the row"
            ),
            Language::Korean => format!(
                "{name} 헤더에 UTF-8이 아닌 바이트가 있어 재현할 수 없습니다. 값을 다시 입력하거나 행을 비활성화하세요"
            ),
        },
        ReplayHeaderError::InvalidValue { name } => match lang {
            Language::English => format!("Invalid value for header {name}"),
            Language::Korean => format!("{name} 헤더의 값이 올바르지 않습니다"),
        },
    }
}

#[must_use]
pub(crate) fn replay_body_file_error(lang: Language, error: &ReplayBodyFileError) -> String {
    let limit_mib = REPLAY_BODY_FILE_LIMIT_BYTES / (1024 * 1024);
    match error {
        ReplayBodyFileError::TooLarge => match lang {
            Language::English => format!("Body files are limited to {limit_mib} MiB"),
            Language::Korean => format!("본문 파일은 최대 {limit_mib} MiB까지 불러올 수 있습니다"),
        },
        ReplayBodyFileError::Io(source) => source.to_string(),
    }
}

#[must_use]
pub(crate) fn replay_error(lang: Language, error: &ReplayError) -> String {
    match error {
        ReplayError::ConnectTunnel => lang
            .pick(
                "CONNECT tunnels cannot be replayed",
                "CONNECT 터널은 재전송할 수 없습니다",
            )
            .to_owned(),
        ReplayError::IncompleteCapture => lang
            .pick(
                "Incomplete body or headers: load a complete replacement before sending",
                "본문이나 헤더가 불완전합니다. 전송 전에 완전한 대체 본문을 불러오세요",
            )
            .to_owned(),
        ReplayError::InvalidMethod => lang
            .pick("Invalid method", "잘못된 HTTP 메서드입니다")
            .to_owned(),
        ReplayError::DisallowedMethod => lang
            .pick(
                "CONNECT and TRACE cannot be replayed",
                "CONNECT와 TRACE 메서드는 재전송할 수 없습니다",
            )
            .to_owned(),
        ReplayError::Url(err) => replay_url_error(lang, *err).to_owned(),
        ReplayError::Header(err) => replay_header_error(lang, err),
        ReplayError::InvalidBodyLength => lang
            .pick("Invalid body length", "잘못된 본문 길이입니다")
            .to_owned(),
        ReplayError::RequestBuild(err) => match lang {
            Language::English => format!("Could not build request: {err}"),
            Language::Korean => format!("요청을 구성하지 못했습니다: {err}"),
        },
        ReplayError::ProxyNotRunning => lang
            .pick(
                "Start the proxy before sending",
                "전송하기 전에 프록시를 시작하세요",
            )
            .to_owned(),
        ReplayError::HttpsInspectionDisabled => lang
            .pick(
                "Enable HTTPS inspection before replaying HTTPS",
                "HTTPS 요청을 재전송하려면 먼저 HTTPS 복호화를 켜세요",
            )
            .to_owned(),
    }
}

#[must_use]
pub(crate) fn matcher_error(lang: Language, error: &MatcherError) -> String {
    match error {
        MatcherError::Empty => lang
            .pick("Search text is empty", "검색어가 비어 있습니다")
            .to_owned(),
        MatcherError::Regex(detail) => match lang {
            Language::English => format!("Invalid regular expression: {detail}"),
            Language::Korean => format!("잘못된 정규식: {detail}"),
        },
    }
}

#[must_use]
pub(crate) fn curl_unavailable(lang: Language, reason: &CurlUnavailable) -> String {
    match reason {
        CurlUnavailable::Tunnel => lang
            .pick(
                "CONNECT tunnels have no HTTP request to copy",
                "CONNECT 터널에는 복사할 HTTP 요청이 없습니다",
            )
            .to_owned(),
        CurlUnavailable::TruncatedUrl => lang
            .pick(
                "The captured URL was truncated, so the command would use another URL",
                "캡처된 URL이 잘려 원본과 같은 URL로 명령을 만들 수 없습니다",
            )
            .to_owned(),
        CurlUnavailable::UnsupportedUrl => lang
            .pick(
                "The request URL is not an absolute http(s) URL",
                "요청 URL이 절대 http(s) URL이 아닙니다",
            )
            .to_owned(),
        CurlUnavailable::OmittedHeaders => lang
            .pick(
                "Some request headers were not captured, so they cannot be copied",
                "일부 요청 헤더가 캡처되지 않아 복사할 수 없습니다",
            )
            .to_owned(),
        CurlUnavailable::UnreproducibleHeader(name) => match lang {
            Language::English => {
                format!("Header {name} was captured with non-UTF-8 bytes and cannot be reproduced")
            }
            Language::Korean => {
                format!("{name} 헤더에 UTF-8이 아닌 바이트가 있어 재현할 수 없습니다")
            }
        },
        CurlUnavailable::BodyInProgress => lang
            .pick(
                "The request body is still being sent; try again when it ends",
                "요청 본문이 아직 전송 중이므로 완료 후 다시 시도하세요",
            )
            .to_owned(),
        CurlUnavailable::BodyIncomplete => lang
            .pick(
                "The request body ended early, so the original body is unknown",
                "요청 본문이 중간에 끊겨 원본 본문을 알 수 없습니다",
            )
            .to_owned(),
        CurlUnavailable::BodyTruncated { retained, observed } => match lang {
            Language::English => format!(
                "The request body was truncated: only {retained} of {observed} bytes are kept in memory, so the command was not copied"
            ),
            Language::Korean => format!(
                "요청 본문이 잘려({observed}바이트 중 {retained}바이트만 보관됨) 원본 명령을 복사할 수 없습니다"
            ),
        },
        CurlUnavailable::BodyNotCaptured => lang
            .pick(
                "The request body was not captured, so it cannot be copied",
                "요청 본문이 캡처되지 않아 복사할 수 없습니다",
            )
            .to_owned(),
    }
}
