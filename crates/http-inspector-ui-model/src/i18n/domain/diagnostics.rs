//! Full session log errors and filter diagnostics.

use std::io;

use http_inspector_app::analysis::filter::FilterProblem;

use crate::i18n::Language;

/// Translates full session log initialization errors.
#[must_use]
pub fn full_log_error(lang: Language, error: &io::Error) -> String {
    match lang {
        Language::English => format!("Full log unavailable: {error}"),
        Language::Korean => format!("전체 로그를 사용할 수 없습니다: {error}"),
    }
}

/// Translates runtime errors reported by [`http_inspector_app::capture::Capture::session_log_error`].
#[must_use]
pub fn localize_full_log_runtime_error(lang: Language, raw: &str) -> String {
    match lang {
        Language::English => raw.to_owned(),
        Language::Korean => {
            if raw
                == "Session logging stopped because its writer disconnected; the log is incomplete"
            {
                return "기록기 연결이 끊어져 세션 로깅이 중지되었으며 로그가 불완전합니다"
                    .to_owned();
            }
            if raw == "The session journal queue is unavailable; the log is incomplete" {
                return "세션 저널 대기열을 사용할 수 없어 로그가 불완전합니다".to_owned();
            }
            if let Some(detail) =
                raw.strip_prefix("Session logging failed; the log is incomplete: ")
            {
                return format!("세션 로깅에 실패하여 로그가 불완전합니다: {detail}");
            }
            if raw == "Session logging is busy; retry saving the log shortly" {
                return "세션 로깅이 사용 중이므로 잠시 후 다시 저장하세요".to_owned();
            }
            if raw == "The session journal snapshot ended early" {
                return "세션 저널 스냅샷이 예상보다 일찍 끝났습니다".to_owned();
            }
            raw.to_owned()
        }
    }
}

/// Translates structured request filter diagnostics from `http-inspector-analysis`.
#[must_use]
pub fn localize_filter_diagnostic(lang: Language, problem: &FilterProblem) -> String {
    match lang {
        Language::English => problem.to_string(),
        Language::Korean => match problem {
            FilterProblem::UnclosedQuote => "닫히지 않은 따옴표".to_owned(),
            FilterProblem::EmptyTerm => "비어 있는 검색어".to_owned(),
            FilterProblem::ReservedKey(key) => format!("예약된 필터 키 `{key}`"),
            FilterProblem::UnknownKey(key) => format!("알 수 없는 필터 키 `{key}`"),
            FilterProblem::MissingValue(key) => format!("`{}` 필터 값이 비어 있습니다", key.name()),
            FilterProblem::InvalidValue { key, value } => {
                format!("잘못된 {} 값 `{value}`", key.name())
            }
        },
    }
}
