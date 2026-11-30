//! Endpoint schema text for a URL map node's Endpoints section.

use crate::ui::i18n::Language;

/// Collapsible header for one method under a URL map node's Endpoints section.
#[must_use]
pub(crate) fn endpoint_header(lang: Language, method: &str, requests: u64) -> String {
    match lang {
        Language::English => format!("{method} · {requests} request(s)"),
        Language::Korean => format!("{method} · 요청 {requests}건"),
    }
}

/// Button label to jump to Requests filtered by `method` on this exact path.
#[must_use]
pub(crate) fn show_method_in_requests(lang: Language, method: &str) -> String {
    match lang {
        Language::English => format!("Show {method} in Requests"),
        Language::Korean => format!("요청 목록에서 {method} 보기"),
    }
}

/// Evidence line summarizing sample counts for an endpoint schema.
#[must_use]
pub(crate) fn endpoint_evidence(
    lang: Language,
    requests: u64,
    structured_bodies: u64,
    excluded_bodies: u64,
    missing_responses: u64,
) -> String {
    let mut parts = match lang {
        Language::English => vec![
            format!("{requests} request(s)"),
            format!("{structured_bodies} body sample(s) described"),
        ],
        Language::Korean => vec![
            format!("요청 {requests}건"),
            format!("본문 샘플 {structured_bodies}건 분석"),
        ],
    };
    if excluded_bodies > 0 {
        parts.push(match lang {
            Language::English => format!("{excluded_bodies} excluded as truncated or unreadable"),
            Language::Korean => format!("{excluded_bodies}건 제외(잘림 또는 읽기 불가)"),
        });
    }
    if missing_responses > 0 {
        parts.push(match lang {
            Language::English => format!("{missing_responses} without response"),
            Language::Korean => format!("응답 없음 {missing_responses}건"),
        });
    }
    match lang {
        Language::English => format!("Evidence: {}", parts.join(" · ")),
        Language::Korean => format!("근거: {}", parts.join(" · ")),
    }
}

/// Path parameter summary line for a folded `{id}` segment.
#[must_use]
pub(crate) fn endpoint_path_param(lang: Language, segment_one_based: usize, kinds: &str) -> String {
    match lang {
        Language::English => {
            format!("Path parameter {{id}} (segment {segment_one_based}): {kinds}")
        }
        Language::Korean => format!("경로 매개변수 {{id}} (세그먼트 {segment_one_based}): {kinds}"),
    }
}

/// Collapsible request body group title.
#[must_use]
pub(crate) fn endpoint_request_body_title(
    lang: Language,
    content_type: &str,
    bodies: u64,
) -> String {
    match lang {
        Language::English => format!("{content_type} · {bodies} request(s)"),
        Language::Korean => format!("{content_type} · 요청 {bodies}건"),
    }
}

/// Note for requests on this endpoint that carried no request body.
#[must_use]
pub(crate) fn endpoint_requests_without_body(lang: Language, count: u64) -> String {
    match lang {
        Language::English => format!("{count} request(s) without a body"),
        Language::Korean => format!("본문 없는 요청 {count}건"),
    }
}

/// Collapsible response group title.
#[must_use]
pub(crate) fn endpoint_response_title(
    lang: Language,
    status: u16,
    content_type: &str,
    bodies: u64,
) -> String {
    match lang {
        Language::English => format!("{status} · {content_type} · {bodies} response(s)"),
        Language::Korean => format!("{status} · {content_type} · 응답 {bodies}건"),
    }
}

/// Root body type label when the root value is not purely an object.
#[must_use]
pub(crate) fn endpoint_body_type(lang: Language, summary: &str) -> String {
    match lang {
        Language::English => format!("Body type: {summary}"),
        Language::Korean => format!("본문 형식: {summary}"),
    }
}

/// Count of structured body samples described in a body group.
#[must_use]
pub(crate) fn endpoint_described_count(lang: Language, count: u64) -> String {
    match lang {
        Language::English => format!("{count} described"),
        Language::Korean => format!("분석 {count}건"),
    }
}

/// Count with a localized status label inside an endpoint body group summary.
#[must_use]
pub(crate) fn endpoint_labeled_count(lang: Language, count: u64, label: &str) -> String {
    match lang {
        Language::English => format!("{count} {label}"),
        Language::Korean => format!("{label} {count}건"),
    }
}

/// Count and reason breakdown of excluded body samples in a body group.
#[must_use]
pub(crate) fn endpoint_excluded_reasons(
    lang: Language,
    excluded: u64,
    reasons: &[String],
) -> String {
    match lang {
        Language::English => format!("{excluded} excluded ({})", reasons.join(", ")),
        Language::Korean => format!("제외 {excluded}건 ({})", reasons.join(", ")),
    }
}

/// Array item count suffix in an endpoint field tree row.
#[must_use]
pub(crate) fn endpoint_item_count(lang: Language, seen: u64) -> String {
    match lang {
        Language::English => format!("  {seen} item(s)"),
        Language::Korean => format!("  항목 {seen}개"),
    }
}

/// Omission note when an endpoint schema hits its per-section item limit.
#[must_use]
pub(crate) fn endpoint_omitted_note(lang: Language, omitted: u64, what: &str) -> String {
    match lang {
        Language::English => format!("{omitted} more {what}(s) not kept (limit reached)."),
        Language::Korean => format!("한도에 도달해 {what} {omitted}개가 더 보관되지 않았습니다."),
    }
}
