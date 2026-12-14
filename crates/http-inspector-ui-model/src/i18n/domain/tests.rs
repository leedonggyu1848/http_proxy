use std::ffi::OsString;
use std::io;

use http_inspector_app::analysis::filter::{FilterKey, FilterProblem};
use http_inspector_app::content::decode::{BodyText, decode};
use http_inspector_app::content::format::{BodyFormat, ViewMode, format as format_body};
use http_inspector_app::hls::HlsDownloadError;
use http_inspector_app::test_support::launch_port;

use super::*;
use crate::i18n::Language;

#[test]
fn localize_content_notice_covers_xml_js_and_decode_messages()
-> Result<(), Box<dyn std::error::Error>> {
    let xml = format_body(BodyFormat::Xml, ViewMode::Pretty, "<root><child>");
    let xml_notice = xml.notices.first().map(|notice| notice.text.as_str());
    assert!(xml_notice.is_some());
    if let Some(raw) = xml_notice {
        assert_eq!(localize_content_notice(Language::English, raw), raw);
        let ko = localize_content_notice(Language::Korean, raw);
        assert!(ko.contains("XML이 불완전합니다"), "{ko}");
        assert!(ko.contains("<child> 태그가 닫히지 않았습니다"), "{ko}");
    }

    let js = format_body(
        BodyFormat::JavaScript,
        ViewMode::Pretty,
        "function f() { const s = \"abc",
    );
    let js_notice = js.notices.first().map(|notice| notice.text.as_str());
    assert!(js_notice.is_some());
    if let Some(raw) = js_notice {
        let ko = localize_content_notice(Language::Korean, raw);
        assert!(ko.contains("스크립트 미리보기가 불완전합니다"), "{ko}");
        assert!(ko.contains("문자열 중간에서 끝남"), "{ko}");
    }

    let BodyText::Unavailable(bad_gzip) = decode(b"invalid gzip", &["gzip"], true) else {
        return Err("invalid gzip should be unavailable".into());
    };
    let ko_bad_gzip = localize_content_notice(Language::Korean, &bad_gzip);
    assert!(
        ko_bad_gzip.contains("미리보기 압축(gzip)을 해제하지 못했습니다"),
        "{ko_bad_gzip}"
    );
    assert!(
        ko_bad_gzip.contains("캡처된 데이터가 불완전하거나"),
        "{ko_bad_gzip}"
    );

    let BodyText::Unavailable(unsupported) = decode(b"hello", &["compress"], true) else {
        return Err("unsupported encoding should be unavailable".into());
    };
    let ko_unsupported = localize_content_notice(Language::Korean, &unsupported);
    assert!(
        ko_unsupported.contains("지원하지 않는 Content-Encoding입니다"),
        "{ko_unsupported}"
    );

    let BodyText::Unavailable(too_many) = decode(b"hello", &["gzip,gzip,gzip,gzip,gzip"], true)
    else {
        return Err("too many layers should be unavailable".into());
    };
    let ko_too_many = localize_content_notice(Language::Korean, &too_many);
    assert!(
        ko_too_many.contains("Content-Encoding 중첩이 너무 많아"),
        "{ko_too_many}"
    );

    let scaled = localize_content_notice(Language::Korean, "drawn scaled down from 4000×3000 px");
    assert_eq!(scaled, "4000×3000 px에서 축소하여 표시");
    let frames = localize_content_notice(Language::Korean, "12 frames, first frame shown");
    assert_eq!(frames, "12프레임 중 첫 프레임 표시");
    Ok(())
}

#[test]
fn localize_port_launch_warning_covers_args_and_env() {
    let args = |values: &[&str]| -> Vec<OsString> {
        std::iter::once("http-proxy")
            .chain(values.iter().copied())
            .map(OsString::from)
            .collect()
    };

    let missing = launch_port(args(&["--port"]), None, None)
        .warning
        .unwrap_or_default();
    assert_eq!(
        localize_port_launch_warning(Language::Korean, &missing),
        "--port 옵션 무시됨: 값이 필요합니다."
    );

    let unknown = launch_port(args(&["--verbose"]), None, None)
        .warning
        .unwrap_or_default();
    assert_eq!(
        localize_port_launch_warning(Language::Korean, &unknown),
        "알 수 없는 인수 \"--verbose\" 무시됨. --port <번호> 형식을 사용하세요."
    );

    let both = launch_port(args(&["--port", "http"]), Some("x".into()), None)
        .warning
        .unwrap_or_default();
    let ko_both = localize_port_launch_warning(Language::Korean, &both);
    assert!(ko_both.contains("--port 옵션 무시됨:"), "{ko_both}");
    assert!(ko_both.contains("HTTP_INSPECTOR_PORT 무시됨:"), "{ko_both}");
    assert!(!ko_both.contains("is not a port"), "{ko_both}");
    assert_eq!(localize_port_launch_warning(Language::English, &both), both);
}

#[test]
fn localize_full_log_errors_translates_known_messages() {
    let init = full_log_error(Language::Korean, &io::Error::other("disk full"));
    assert_eq!(init, "전체 로그를 사용할 수 없습니다: disk full");

    assert_eq!(
        localize_full_log_runtime_error(
            Language::Korean,
            "Session logging stopped because its writer disconnected; the log is incomplete"
        ),
        "기록기 연결이 끊어져 세션 로깅이 중지되었으며 로그가 불완전합니다"
    );
    assert_eq!(
        localize_full_log_runtime_error(
            Language::Korean,
            "The session journal queue is unavailable; the log is incomplete"
        ),
        "세션 저널 대기열을 사용할 수 없어 로그가 불완전합니다"
    );
    assert_eq!(
        localize_full_log_runtime_error(
            Language::Korean,
            "Session logging failed; the log is incomplete: permission denied"
        ),
        "세션 로깅에 실패하여 로그가 불완전합니다: permission denied"
    );
}

#[test]
fn localize_filter_diagnostic_translates_each_problem() {
    for (problem, expected) in [
        (FilterProblem::UnclosedQuote, "닫히지 않은 따옴표"),
        (FilterProblem::EmptyTerm, "비어 있는 검색어"),
        (
            FilterProblem::ReservedKey("Body".into()),
            "예약된 필터 키 `Body`",
        ),
        (
            FilterProblem::UnknownKey("Foo".into()),
            "알 수 없는 필터 키 `Foo`",
        ),
        (
            FilterProblem::MissingValue(FilterKey::Status),
            "`status` 필터 값이 비어 있습니다",
        ),
        (
            FilterProblem::InvalidValue {
                key: FilterKey::Status,
                value: "a value `b".into(),
            },
            "잘못된 status 값 `a value `b`",
        ),
    ] {
        assert_eq!(
            localize_filter_diagnostic(Language::Korean, &problem),
            expected
        );
        assert_eq!(
            localize_filter_diagnostic(Language::English, &problem),
            problem.to_string()
        );
    }
}

#[test]
fn format_error_localizes_json_and_xml_errors() {
    use http_inspector_app::content::format::{FormatError, JsonFormatError, XmlFormatError};

    let cases: [(FormatError, &str); 3] = [
        (
            FormatError::Json(JsonFormatError::PreviewNestingTooDeep),
            "JSON 미리보기 중첩이 64단계를 초과했습니다",
        ),
        (
            FormatError::Json(JsonFormatError::TrailingData),
            "JSON 값 뒤에 예상치 못한 데이터가 있습니다",
        ),
        (
            FormatError::Xml(XmlFormatError::NoElements),
            "요소를 찾을 수 없습니다",
        ),
    ];
    for (err, expected_ko) in cases {
        assert_eq!(format_error(Language::English, &err), err.to_string());
        assert_eq!(format_error(Language::Korean, &err), expected_ko);
    }
}

#[test]
fn localize_hls_segment_failure_matches_download_error_translations() {
    let errors = [
        HlsDownloadError::HttpStatus {
            segment_index: 1,
            segment_number: 2,
            segment_name: "seg2.ts".to_owned(),
            segment_url: "http://cdn.test/seg2.ts".to_owned(),
            status: 403,
            reason: "Forbidden".to_owned(),
        },
        HlsDownloadError::TooManyRedirects {
            segment_index: 2,
            segment_number: 3,
            segment_name: "seg3.ts".to_owned(),
        },
        HlsDownloadError::InvalidRedirect {
            segment_index: 3,
            segment_number: 4,
            segment_name: "seg4.ts".to_owned(),
            detail: "missing Location".to_owned(),
        },
        HlsDownloadError::Network {
            segment_index: 4,
            segment_number: 5,
            segment_name: "seg5.ts".to_owned(),
            detail: "connection reset".to_owned(),
        },
        HlsDownloadError::Decode {
            segment_index: 5,
            segment_number: 6,
            segment_name: "seg6.ts".to_owned(),
            detail: "corrupt gzip".to_owned(),
        },
        HlsDownloadError::CacheRead {
            segment_index: 6,
            segment_number: 7,
            segment_name: "seg7.ts".to_owned(),
            detail: "missing file".to_owned(),
        },
        HlsDownloadError::NotMpegTs {
            segment_index: 7,
            segment_number: 8,
            segment_name: "seg8.image".to_owned(),
        },
        HlsDownloadError::TlsSetup("bad root".to_owned()),
        HlsDownloadError::Io("disk full".to_owned()),
    ];

    for error in &errors {
        let raw = error.to_string();
        assert_eq!(localize_hls_segment_failure(Language::English, &raw), raw);
        assert_eq!(
            localize_hls_segment_failure(Language::Korean, &raw),
            hls_download_error(Language::Korean, error)
        );
    }
}
