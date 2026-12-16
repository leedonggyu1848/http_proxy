//! Labels for analysis, content, and exchange enums shown in filters and tables.

use http_inspector_app::analysis::endpoint_schema::ExclusionReason;
use http_inspector_app::analysis::filter::RecordFilter;
use http_inspector_app::analysis::search::SearchScope;
use http_inspector_app::analysis::url::IdKind;
use http_inspector_app::analysis::url_map::{
    ContentTypeFilter, PartyFilter, StatusFilter, TreeSortField,
};
use http_inspector_app::content::format::{BodyFormat, ViewMode};
use http_inspector_app::exchange::{FailureStage, TunnelState};

use crate::i18n::Language;

#[must_use]
pub const fn record_filter(lang: Language, filter: RecordFilter) -> &'static str {
    match filter {
        RecordFilter::All => lang.pick("All", "전체"),
        RecordFilter::Responses => lang.pick("Responses", "응답"),
        RecordFilter::Failures => lang.pick("Failures", "실패"),
        RecordFilter::Tunnels => lang.pick("Tunnels", "터널"),
    }
}

#[must_use]
pub const fn search_scope(lang: Language, scope: SearchScope) -> &'static str {
    match scope {
        SearchScope::All => lang.pick("All", "전체"),
        SearchScope::Url => lang.pick("URL", "URL"),
        SearchScope::Headers => lang.pick("Headers", "헤더"),
        SearchScope::RequestBody => lang.pick("Request body", "요청 본문"),
        SearchScope::ResponseBody => lang.pick("Response body", "응답 본문"),
    }
}

#[must_use]
pub const fn view_mode(lang: Language, mode: ViewMode) -> &'static str {
    let shared = lang.shared();
    match mode {
        ViewMode::Pretty => shared.pretty,
        ViewMode::Raw => shared.raw,
        ViewMode::Tree => shared.tree,
    }
}

#[must_use]
pub const fn body_format(lang: Language, format: BodyFormat) -> &'static str {
    match format {
        BodyFormat::Json => "JSON",
        BodyFormat::Css => "CSS",
        BodyFormat::Form => lang.pick("Form", "폼"),
        BodyFormat::Multipart => "Multipart",
        BodyFormat::Markup => "HTML",
        BodyFormat::Xml => "XML",
        BodyFormat::JavaScript => "JavaScript",
        BodyFormat::Text => lang.pick("Text", "텍스트"),
    }
}

#[must_use]
pub const fn status_filter(lang: Language, filter: StatusFilter) -> &'static str {
    match filter {
        StatusFilter::All => lang.pick("All status", "모든 상태"),
        StatusFilter::S2xx => "2xx",
        StatusFilter::S3xx => "3xx",
        StatusFilter::S4xx => "4xx",
        StatusFilter::S5xx => "5xx",
        StatusFilter::Failed => lang.pick("Failed", "실패"),
        StatusFilter::Tunnel => lang.pick("Tunnel", "터널"),
    }
}

#[must_use]
pub const fn content_type_filter(lang: Language, filter: ContentTypeFilter) -> &'static str {
    match filter {
        ContentTypeFilter::All => lang.pick("All types", "모든 형식"),
        ContentTypeFilter::Html => "HTML",
        ContentTypeFilter::Json => "JSON",
        ContentTypeFilter::Script => lang.pick("Script", "스크립트"),
        ContentTypeFilter::Style => "CSS",
        ContentTypeFilter::Image => lang.pick("Image", "이미지"),
        ContentTypeFilter::Other => lang.pick("Other", "기타"),
    }
}

#[must_use]
pub const fn party_filter(lang: Language, filter: PartyFilter) -> &'static str {
    match filter {
        PartyFilter::All => lang.pick("All parties", "모든 출처"),
        PartyFilter::FirstParty => lang.pick("1st-party", "퍼스트파티"),
        PartyFilter::ThirdParty => lang.pick("3rd-party", "서드파티"),
    }
}

#[must_use]
pub const fn tree_sort_field(lang: Language, field: TreeSortField) -> &'static str {
    match field {
        TreeSortField::Name => lang.pick("Name", "이름"),
        TreeSortField::Requests => lang.pick("Requests", "요청"),
        TreeSortField::Errors => lang.pick("Errors", "오류"),
        TreeSortField::ErrorRate => lang.pick("Error rate", "오류율"),
        TreeSortField::Average => lang.pick("Avg time", "평균 시간"),
        TreeSortField::Bytes => lang.pick("Size", "크기"),
    }
}

#[must_use]
pub const fn id_kind(lang: Language, kind: IdKind) -> &'static str {
    match kind {
        IdKind::Integer => lang.pick("integer", "정수"),
        IdKind::Uuid => "UUID",
        IdKind::Hex => lang.pick("hex", "16진수"),
        IdKind::Opaque => lang.pick("opaque id", "식별자"),
    }
}

#[must_use]
pub const fn exclusion_reason(lang: Language, reason: ExclusionReason) -> &'static str {
    match reason {
        ExclusionReason::Truncated => lang.pick("truncated", "잘림"),
        ExclusionReason::TooLarge => lang.pick("too large", "크기 초과"),
        ExclusionReason::DecodeFailed => lang.pick("decode failed", "디코딩 실패"),
        ExclusionReason::Unavailable => lang.pick("unavailable", "읽기 불가"),
    }
}

#[must_use]
pub const fn failure_stage(lang: Language, stage: FailureStage) -> &'static str {
    match stage {
        FailureStage::Request => lang.pick("Request", "요청"),
        FailureStage::Connect => lang.pick("Connection", "연결"),
        FailureStage::ConnectTimeout => lang.pick("Connection timeout", "연결 시간 초과"),
        FailureStage::Response => lang.pick("Response", "응답"),
        FailureStage::ResponseTimeout => lang.pick("Response timeout", "응답 시간 초과"),
        FailureStage::Upgrade => lang.pick("CONNECT upgrade", "CONNECT 업그레이드"),
        FailureStage::ClientTls => lang.pick("Client TLS handshake", "클라이언트 TLS 핸드셰이크"),
        FailureStage::UpstreamTls => lang.pick("Upstream TLS handshake", "업스트림 TLS 핸드셰이크"),
        FailureStage::Tunnel => lang.pick("Tunnel relay", "터널 릴레이"),
    }
}

#[must_use]
pub fn tunnel_state(lang: Language, state: &TunnelState) -> String {
    match state {
        TunnelState::Open => lang.shared().open.to_owned(),
        TunnelState::Closed => lang.shared().closed.to_owned(),
        TunnelState::Failed { stage, message } => {
            let stage_label = failure_stage(lang, *stage);
            match lang {
                Language::English => format!("Failed at {stage_label}: {message}"),
                Language::Korean => format!("{stage_label} 단계에서 실패: {message}"),
            }
        }
        TunnelState::Incomplete => match lang {
            Language::English => "Incomplete: the proxy stopped while it was open".to_owned(),
            Language::Korean => "불완전: 터널이 열린 상태에서 프록시가 중지되었습니다".to_owned(),
        },
    }
}
