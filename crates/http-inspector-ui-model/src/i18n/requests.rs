//! Request list, filter bar, outcome, timing, and overview timeline text catalog.

use std::fmt::Write as _;
use std::net::SocketAddr;

use http_inspector_app::analysis::outcome;
use http_inspector_app::exchange::{Exchange, Outcome, TunnelPreview, TunnelState};

use super::{Language, domain};

define_catalog! {
    pub struct RequestsText {
        col_method,
        col_path,
        col_type,
        col_size,
        col_duration,
        follow_newest,
        arrival_order,
        save_response_body,
        save_request_body,
        request_outcome,
        map_filter,
        clear_map_filter,
        no_requests_match,
        search_full_bodies,
        back_to_requests,
        copy_proxy_url_action,
        copy_http_proxy_env_action,
        no_requests_stopped,
        filter_by_value,
        exclude_value,
        start_time,
        connect,
        send,
        wait,
        receive,
        total,
        timeline_overview,
        timeline_reset_range,
    }
    tooltips: pub struct RequestsTooltips {
        clear_list,
        estimate_hint,
        field_filter_needs_text,
        follow_newest,
        shared_host,
        save_body,
        save_body_disabled,
        search_full_bodies,
        search_full_bodies_storage_unavailable,
        search_full_bodies_worker_unavailable,
        timeline_overview,
        timeline_reset_range,
    }
    en = {
        col_method: "Method",
        col_path: "Path",
        col_type: "Type",
        col_size: "Size",
        col_duration: "Duration",
        follow_newest: "Follow newest",
        arrival_order: "Arrival order",
        save_response_body: "Save response body",
        save_request_body: "Save request body",
        request_outcome: "Request outcome",
        map_filter: "Map filter",
        clear_map_filter: "Clear map filter",
        no_requests_match: "No requests match the filter",
        search_full_bodies: "Search full bodies",
        back_to_requests: "← Requests",
        copy_proxy_url_action: "Copy proxy URL",
        copy_http_proxy_env_action: "Copy HTTP_PROXY variables",
        no_requests_stopped: "No requests · proxy stopped",
        filter_by_value: "Filter by value",
        exclude_value: "Exclude value",
        start_time: "Started",
        connect: "Connect",
        send: "Send",
        wait: "Wait (TTFB)",
        receive: "Receive",
        total: "Total",
        timeline_overview: "Timeline",
        timeline_reset_range: "Reset range",
    }
    en_tooltips = {
        clear_list: "Clear the listed requests and the URL map; the full-session log is kept.",
        estimate_hint: "Estimate based on requests included in endpoint analysis.",
        field_filter_needs_text: "Turn off regex mode to use field filters",
        follow_newest: "Keep the newest request in view while sorted by arrival.",
        shared_host: "Every request in the list goes to this host",
        save_body: "Save the decoded body to the Save directory.",
        save_body_disabled: "Unavailable while another body is being saved, or when the body was not observed.",
        search_full_bodies: "Search stored full bodies up to the body-view limit for unmatched requests; excluded terms (-token) are not rechecked.",
        search_full_bodies_worker_unavailable: "Full body search is unavailable because the background worker could not start or has stopped; reopen the app to retry.",
        search_full_bodies_storage_unavailable: "Full body search is unavailable because body storage is not active.",
        timeline_overview: "Drag across the timeline to filter requests by time range; click outside or double-click to reset.",
        timeline_reset_range: "Show requests from the entire capture timeline.",
    }
    ko = {
        col_method: "메서드",
        col_path: "경로",
        col_type: "형식",
        col_size: "크기",
        col_duration: "시간",
        follow_newest: "최신 항목 따라가기",
        arrival_order: "도착순",
        save_response_body: "응답 본문 저장",
        save_request_body: "요청 본문 저장",
        request_outcome: "요청 결과",
        map_filter: "맵 필터",
        clear_map_filter: "맵 필터 해제",
        no_requests_match: "필터와 일치하는 요청이 없습니다",
        search_full_bodies: "전체 본문 검색",
        back_to_requests: "← 요청",
        copy_proxy_url_action: "프록시 URL 복사",
        copy_http_proxy_env_action: "HTTP_PROXY 환경 변수 복사",
        no_requests_stopped: "요청 없음 · 프록시 중지됨",
        filter_by_value: "이 값으로 필터링",
        exclude_value: "이 값 제외",
        start_time: "시작 시각",
        connect: "연결",
        send: "전송",
        wait: "대기 (TTFB)",
        receive: "수신",
        total: "전체",
        timeline_overview: "타임라인",
        timeline_reset_range: "구간 해제",
    }
    ko_tooltips = {
        clear_list: "전체 세션 로그는 유지한 채 표시된 요청 목록과 URL 맵을 비웁니다.",
        estimate_hint: "엔드포인트 분석에 포함된 요청을 기준으로 추정한 값입니다.",
        field_filter_needs_text: "필드 필터를 쓰려면 정규식 모드를 끄세요",
        follow_newest: "도착순으로 정렬된 동안 가장 최근 요청이 보이도록 유지합니다.",
        shared_host: "목록의 모든 요청이 이 호스트로 전송되었습니다",
        save_body: "디코딩된 본문을 저장 폴더에 저장합니다.",
        save_body_disabled: "다른 본문을 저장 중이거나 관찰된 본문이 없을 때는 사용할 수 없습니다.",
        search_full_bodies: "일치하지 않은 요청의 보관된 전체 본문을 본문 보기 한도까지 검색하며, 제외 검색어(-token)는 다시 검사하지 않습니다.",
        search_full_bodies_worker_unavailable: "백그라운드 작업을 시작하지 못했거나 작업이 중단되어 전체 본문 검색을 사용할 수 없으므로 앱을 다시 열어 시도하세요.",
        search_full_bodies_storage_unavailable: "본문 저장소가 비활성 상태여서 전체 본문 검색을 사용할 수 없습니다.",
        timeline_overview: "타임라인을 드래그해 시간 범위로 요청을 좁히고, 바깥을 클릭하거나 더블클릭해 해제합니다.",
        timeline_reset_range: "캡처 전체 시간 범위의 요청을 다시 표시합니다.",
    }
}

/// Accessible name of the drag handle on the right edge of the `column` header.
#[must_use]
pub fn column_resize_name(lang: Language, column: &str) -> String {
    match lang {
        Language::English => format!("Resize {column} column"),
        Language::Korean => format!("{column} 열 너비 조절"),
    }
}

/// Retention count next to the active URL map filter chip.
#[must_use]
pub fn map_retention_label(
    lang: Language,
    retained: usize,
    evicted: u64,
    approximate: bool,
) -> String {
    match lang {
        Language::English => {
            if approximate {
                format!("({retained} retained · ≈{evicted} older removed)")
            } else if evicted > 0 {
                format!("({retained} retained · {evicted} older removed)")
            } else {
                format!("({retained} matching)")
            }
        }
        Language::Korean => {
            if approximate {
                format!("({retained}건 유지 · 오래된 기록 ≈{evicted}건 정리됨)")
            } else if evicted > 0 {
                format!("({retained}건 유지 · 오래된 기록 {evicted}건 정리됨)")
            } else {
                format!("({retained}건 일치)")
            }
        }
    }
}

/// Empty-list prompt while the proxy is listening on `address`.
#[must_use]
pub fn empty_list_running(lang: Language, address: SocketAddr) -> String {
    match lang {
        Language::English => format!("No requests yet · proxy http://{address}"),
        Language::Korean => format!("요청 없음 · 프록시 http://{address}"),
    }
}

/// Compact replay marker shown ahead of the target path in the request list.
#[must_use]
pub fn replay_prefix(lang: Language, original: u64) -> String {
    match lang {
        Language::English => format!("Replay of #{original} ·"),
        Language::Korean => format!("재전송 #{original} ·"),
    }
}

/// Short status text for one outcome, independent of the theme.
#[must_use]
pub fn outcome_short_text(lang: Language, outcome: &Outcome) -> String {
    match lang {
        Language::English => outcome::short_text(outcome),
        Language::Korean => match outcome {
            Outcome::InFlight => "대기 중".to_owned(),
            Outcome::Response(response) => {
                let status = response.status();
                format!(
                    "{} {}",
                    status.as_str(),
                    status.canonical_reason().unwrap_or("알 수 없는 상태")
                )
            }
            Outcome::Tunnel(tunnel) => tunnel_summary_ko(tunnel),
            Outcome::InspectionEstablished => "HTTPS".to_owned(),
            Outcome::Failed { stage, message } => {
                format!("{}: {message}", domain::failure_stage(lang, *stage))
            }
            Outcome::Cancelled => "클라이언트 취소".to_owned(),
            Outcome::Incomplete => "불완전 (프록시 중지)".to_owned(),
        },
    }
}

fn tunnel_summary_ko(tunnel: &TunnelPreview) -> String {
    match tunnel.snapshot().state() {
        TunnelState::Open => "터널 · 열림".to_owned(),
        TunnelState::Closed => "터널 · 닫힘".to_owned(),
        TunnelState::Failed { stage, .. } => {
            let stage_label = domain::failure_stage(Language::Korean, *stage);
            format!("터널 · 실패 ({stage_label})")
        }
        TunnelState::Incomplete => "터널 · 불완전".to_owned(),
    }
}

/// Plain-language class of an HTTP status code.
#[must_use]
pub const fn outcome_status_class(lang: Language, code: u16) -> &'static str {
    match lang {
        Language::English => outcome::status_class(code),
        Language::Korean => match code {
            100..=199 => "정보 응답",
            200..=299 => "성공",
            300..=399 => "리다이렉트",
            400..=499 => "클라이언트 오류",
            500..=599 => "서버 오류",
            _ => "비표준 상태",
        },
    }
}

/// Detailed status text shown in the request inspector header.
#[must_use]
pub fn record_detail_text(lang: Language, record: &Exchange) -> String {
    let outcome = record.outcome();
    let mut text = match lang {
        Language::English => outcome::detail_text(outcome),
        Language::Korean => match outcome {
            Outcome::Response(_) => outcome::detail_text(outcome),
            _ => outcome_short_text(lang, outcome),
        },
    };
    if let Some(version) = outcome::client_version_differs(record) {
        let label = match lang {
            Language::English => "Client",
            Language::Korean => "클라이언트",
        };
        let _ = write!(text, " · {label} {version}");
    }
    text
}

/// Label for the elapsed time in the detail panel and timing views.
#[must_use]
pub const fn outcome_timing_label(lang: Language, outcome: &Outcome) -> &'static str {
    match lang {
        Language::English => outcome::timing_label(outcome),
        Language::Korean => match outcome {
            Outcome::InFlight => "대기",
            Outcome::Response(_) => "응답 헤더",
            Outcome::Tunnel(_) | Outcome::InspectionEstablished => "연결됨",
            Outcome::Failed { .. } | Outcome::Cancelled | Outcome::Incomplete => "종료됨",
        },
    }
}

/// One-sentence hover tooltip for saving a request or response body from the
/// row context menu, showing the configured save directory when non-empty.
#[must_use]
pub fn save_body_tooltip(lang: Language, directory: &str) -> String {
    if directory.is_empty() {
        return lang.requests().tooltips.save_body.to_owned();
    }
    match lang {
        Language::English => format!("Save the decoded body to {directory}."),
        Language::Korean => format!("디코딩된 본문을 {directory}에 저장합니다."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_body_tooltip_shows_directory_or_falls_back() {
        assert_eq!(
            save_body_tooltip(Language::English, "/tmp/out"),
            "Save the decoded body to /tmp/out."
        );
        assert_eq!(
            save_body_tooltip(Language::Korean, "/tmp/out"),
            "디코딩된 본문을 /tmp/out에 저장합니다."
        );
        assert_eq!(
            save_body_tooltip(Language::English, ""),
            Language::English.requests().tooltips.save_body
        );
        assert_eq!(
            save_body_tooltip(Language::Korean, ""),
            Language::Korean.requests().tooltips.save_body
        );
    }
}
