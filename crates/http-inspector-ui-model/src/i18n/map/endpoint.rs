//! Endpoint schema text for a URL map node's endpoint document.

use crate::i18n::Language;

/// Parameter location in an endpoint document table.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ParamLocation {
    Path,
    Query,
    Header,
}

/// Kind of schema item capped by an endpoint limit.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OmittedItem {
    Query,
    Header,
    BodyGroup,
    Field,
    Part,
}

/// Localized parameter location label.
#[must_use]
pub const fn endpoint_param_location(lang: Language, location: ParamLocation) -> &'static str {
    let text = lang.map();
    match location {
        ParamLocation::Path => text.endpoint_loc_path,
        ParamLocation::Query => text.endpoint_loc_query,
        ParamLocation::Header => text.endpoint_loc_header,
    }
}

/// Optional presence text when an item appeared in only some samples.
#[must_use]
pub fn endpoint_optional(lang: Language, seen: u64, total: u64) -> String {
    format!("{seen}/{total} {}", lang.map().endpoint_optional)
}

/// Array element observation count shown in the presence column.
#[must_use]
pub fn endpoint_items(lang: Language, count: u64) -> String {
    match lang {
        Language::English if count == 1 => "1 item".to_owned(),
        Language::English => format!("{count} items"),
        Language::Korean => format!("{count}개"),
    }
}

/// Compact metadata line summarizing sample counts for an endpoint document.
#[must_use]
pub fn endpoint_evidence(
    lang: Language,
    requests: u64,
    structured_bodies: u64,
    excluded_bodies: u64,
    missing_responses: u64,
    paths: usize,
) -> String {
    let mut parts = match lang {
        Language::English => vec![
            count_noun(requests, "request", "requests"),
            count_noun(structured_bodies, "body sample", "body samples"),
            "values hidden".to_owned(),
        ],
        Language::Korean => vec![
            format!("요청 {requests}"),
            format!("본문 샘플 {structured_bodies}"),
            "값은 표시하지 않음".to_owned(),
        ],
    };
    if paths > 1 {
        parts.insert(
            1,
            match lang {
                Language::English => format!("{paths} paths"),
                Language::Korean => format!("경로 {paths}개"),
            },
        );
    }
    if excluded_bodies > 0 {
        parts.push(match lang {
            Language::English => format!("{excluded_bodies} excluded"),
            Language::Korean => format!("제외 {excluded_bodies}"),
        });
    }
    if missing_responses > 0 {
        parts.push(match lang {
            Language::English => format!("{missing_responses} without response"),
            Language::Korean => format!("응답 없음 {missing_responses}"),
        });
    }
    parts.join(" · ")
}

/// Note for requests on this endpoint that carried no request body.
#[must_use]
pub fn endpoint_requests_without_body(lang: Language, count: u64) -> String {
    match lang {
        Language::English => format!(
            "{} without a body",
            count_noun(count, "request", "requests")
        ),
        Language::Korean => format!("본문 없는 요청 {count}건"),
    }
}

/// Count with a localized status label inside an endpoint body summary.
#[must_use]
pub fn endpoint_labeled_count(lang: Language, count: u64, label: &str) -> String {
    match lang {
        Language::English => format!("{count} {label}"),
        Language::Korean => format!("{label} {count}건"),
    }
}

/// Count and reason breakdown of excluded body samples in a body group.
#[must_use]
pub fn endpoint_excluded_reasons(lang: Language, excluded: u64, reasons: &[String]) -> String {
    match lang {
        Language::English => format!("{excluded} excluded ({})", reasons.join(", ")),
        Language::Korean => format!("제외 {excluded}건 ({})", reasons.join(", ")),
    }
}

/// Omission note when an endpoint schema hits its per-section item limit.
#[must_use]
pub fn endpoint_omitted_note(lang: Language, omitted: u64, item: OmittedItem) -> String {
    match lang {
        Language::English => {
            let (singular, plural) = match item {
                OmittedItem::Query => ("query parameter", "query parameters"),
                OmittedItem::Header => ("header", "headers"),
                OmittedItem::BodyGroup => ("body group", "body groups"),
                OmittedItem::Field => ("field", "fields"),
                OmittedItem::Part => ("part", "parts"),
            };
            let noun = if omitted == 1 { singular } else { plural };
            format!("{omitted} more {noun} not kept (limit reached)")
        }
        Language::Korean => {
            let what = match item {
                OmittedItem::Query => "쿼리 매개변수",
                OmittedItem::Header => "헤더",
                OmittedItem::BodyGroup => "본문 그룹",
                OmittedItem::Field => "필드",
                OmittedItem::Part => "파트",
            };
            format!("한도에 도달해 {what} {omitted}개 생략")
        }
    }
}

fn count_noun(count: u64, singular: &str, plural: &str) -> String {
    let noun = if count == 1 { singular } else { plural };
    format!("{count} {noun}")
}
