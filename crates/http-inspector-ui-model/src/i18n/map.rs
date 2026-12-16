//! URL map, relationship graph, legend, node detail, and endpoint schema UI text catalog.

use http_inspector_app::exchange::ByteSize;

use super::Language;

mod endpoint;

pub use endpoint::*;

define_catalog! {
    pub struct MapText {
        map_view,
        graph,
        graph_actions,
        filter_hosts,
        fold_ids,
        relayout,
        selection_actions,
        internal_edges,
        incoming_edges,
        outgoing_edges,
        fit_selection,
        expand_neighbors,
        add_callers,
        add_targets,
        isolate,
        hide_selected,
        show_all,
        edges,
        legend,
        legend_node_desc,
        legend_node_size,
        legend_node_size_desc,
        legend_first_party_desc,
        legend_third_party_desc,
        legend_referer_desc,
        legend_origin_desc,
        legend_redirect_desc,
        legend_active,
        legend_active_desc,
        legend_self_loop,
        legend_self_loop_desc,
        legend_drag,
        legend_drag_desc,
        legend_click,
        legend_click_desc,
        legend_pan,
        legend_pan_desc,
        export,
        save_tree_text,
        save_map_json,
        save_graph_mermaid,
        save_graph_dot,
        copy_mermaid,
        copy_dot,
        no_relationships,
        referer,
        origin_cors,
        redirect,
        no_urls_yet,
        no_nodes_match,
        node,
        no_node_selected,
        show_in_tree,
        show_in_tree_compact,
        subtree_requests,
        show_in_requests,
        show_in_requests_compact,
        methods,
        content_type,
        transferred,
        response_time,
        observed,
        party,
        folded_ids,
        no_path_info,
        merged,
        recent_requests,
        endpoints,
        endpoint_col_method,
        endpoint_col_endpoint,
        endpoint_col_requests,
        endpoint_col_errors,
        node_summary,
        back_to_endpoints,
        all_endpoints,
        endpoint_no_match,
        endpoint_sort,
        endpoint_errors_only,
        endpoint_search_compact,
        endpoint_search,
        endpoint_col_average,
        endpoint_col_rate,
        invalid_target,
        status_err_short,
        status_tun_short,
        status_pend_short,
        endpoint_parameters,
        endpoint_none,
        endpoint_col_name,
        endpoint_col_location,
        endpoint_col_type,
        endpoint_col_presence,
        endpoint_col_field,
        endpoint_col_part,
        endpoint_loc_path,
        endpoint_loc_query,
        endpoint_loc_header,
        endpoint_optional,
        endpoint_mixed,
        endpoint_request_body,
        endpoint_responses,
        endpoint_no_responses,
        endpoint_empty,
        endpoint_unstructured,
        endpoint_invalid,
        endpoint_file,
        endpoint_field,
        endpoint_depth_limited,
        delete_from_session_heading,
        delete_from_session_confirm,
    }
    tooltips: pub struct MapTooltips {
        clear_hint,
        fold_ids_hint,
        ascending,
        descending,
        relayout_hint,
        legend_hint,
        reveal_endpoint,
        endpoint_errors,
        endpoint_average,
        show_in_tree_hint,
        show_in_requests_hint,
        show_endpoint_in_requests_hint,
        open_in_requests,
    }
    en = {
        map_view: "Map view",
        graph: "Graph",
        graph_actions: "Actions",
        filter_hosts: "Filter hosts",
        fold_ids: "Fold IDs",
        relayout: "Relayout",
        selection_actions: "Selection",
        internal_edges: "Within selection",
        incoming_edges: "Incoming",
        outgoing_edges: "Outgoing",
        fit_selection: "Fit selection",
        expand_neighbors: "Add neighbors",
        add_callers: "Add callers",
        add_targets: "Add targets",
        isolate: "Isolate",
        hide_selected: "Hide selected",
        show_all: "Show all",
        edges: "Edges",
        legend: "Legend",
        legend_node_desc: "One domain (host)",
        legend_node_size: "Node size",
        legend_node_size_desc: "Request count (log scale)",
        legend_first_party_desc: "Solid border · same eTLD+1",
        legend_third_party_desc: "Dashed border · other eTLD+1",
        legend_referer_desc: "Page loads resource (caller → target)",
        legend_origin_desc: "Cross-origin request (Origin header)",
        legend_redirect_desc: "3xx response Location target",
        legend_active: "Active",
        legend_active_desc: "Hovered or selected host",
        legend_self_loop: "Self-loop",
        legend_self_loop_desc: "Same-domain relation",
        legend_drag: "Drag",
        legend_drag_desc: "Select area / move selection",
        legend_click: "Click",
        legend_click_desc: "Select host",
        legend_pan: "Space + drag",
        legend_pan_desc: "Pan",
        export: "Export",
        save_tree_text: "Save tree as Text (.txt)",
        save_map_json: "Save map as JSON (.json)",
        save_graph_mermaid: "Save graph as Mermaid (.mmd)",
        save_graph_dot: "Save graph as Graphviz DOT (.dot)",
        copy_mermaid: "Copy Mermaid to clipboard",
        copy_dot: "Copy DOT to clipboard",
        no_relationships: "No domain relationships yet",
        referer: "Referer",
        origin_cors: "Origin (CORS)",
        redirect: "Redirect (3xx)",
        no_urls_yet: "No URLs captured yet",
        no_nodes_match: "No nodes match the filters",
        node: "Node",
        no_node_selected: "No node selected",
        show_in_tree: "Show in Tree",
        show_in_tree_compact: "Tree",
        subtree_requests: "Subtree requests",
        show_in_requests: "Show in Requests",
        show_in_requests_compact: "Requests",
        methods: "Methods",
        content_type: "Content-Type",
        transferred: "Transferred",
        response_time: "Response time",
        observed: "Observed",
        party: "Party",
        folded_ids: "Folded IDs",
        no_path_info: "No path info",
        merged: "Merged",
        recent_requests: "Recent requests",
        endpoints: "Endpoints",
        endpoint_col_method: "Method",
        endpoint_col_endpoint: "Endpoint",
        endpoint_col_requests: "Requests",
        endpoint_col_errors: "Errors",
        node_summary: "Summary",
        back_to_endpoints: "← All",
        all_endpoints: "All endpoints",
        endpoint_no_match: "No matching endpoints",
        endpoint_sort: "Sort",
        endpoint_errors_only: "Errors only",
        endpoint_search_compact: "Search",
        endpoint_search: "Method, host, path",
        endpoint_col_average: "Avg ms",
        endpoint_col_rate: "Error %",
        invalid_target: "(invalid target)",
        status_err_short: "err",
        status_tun_short: "tun",
        status_pend_short: "pend",
        endpoint_parameters: "Parameters",
        endpoint_none: "None",
        endpoint_col_name: "Name",
        endpoint_col_location: "Location",
        endpoint_col_type: "Type",
        endpoint_col_presence: "Presence",
        endpoint_col_field: "Field",
        endpoint_col_part: "Part",
        endpoint_loc_path: "path",
        endpoint_loc_query: "query",
        endpoint_loc_header: "header",
        endpoint_optional: "optional",
        endpoint_mixed: "mixed",
        endpoint_request_body: "Request body",
        endpoint_responses: "Responses",
        endpoint_no_responses: "No responses observed",
        endpoint_empty: "empty",
        endpoint_unstructured: "without field structure",
        endpoint_invalid: "unparseable",
        endpoint_file: "file",
        endpoint_field: "field",
        endpoint_depth_limited: "Deeper nesting omitted",
        delete_from_session_heading: "Delete from session",
        delete_from_session_confirm: "Delete",
    }
    en_tooltips = {
        clear_hint: "Clear captured requests and reset the URL map.",
        fold_ids_hint: "Group sibling ID segments (integers, UUIDs, hex tokens) into /{id}.",
        ascending: "Ascending",
        descending: "Descending",
        relayout_hint: "Recompute the force-directed domain layout.",
        legend_hint: "Show or hide the graph legend.",
        reveal_endpoint: "Expand the tree to this path.",
        endpoint_errors: "4xx, 5xx and failed requests",
        endpoint_average: "Average time of measured requests in milliseconds",
        show_in_tree_hint: "Switch to Tree view and reveal this host.",
        show_in_requests_hint: "Switch to Requests view filtered to this origin and path prefix.",
        show_endpoint_in_requests_hint: "Switch to Requests filtered to this method and exact path.",
        open_in_requests: "Open this request in Requests view.",
    }
    ko = {
        map_view: "맵 보기",
        graph: "그래프",
        graph_actions: "작업",
        filter_hosts: "호스트 필터",
        fold_ids: "ID 접기",
        relayout: "다시 배치",
        selection_actions: "선택",
        internal_edges: "선택 내부",
        incoming_edges: "외부 유입",
        outgoing_edges: "외부 유출",
        fit_selection: "선택 영역 확대",
        expand_neighbors: "이웃 추가",
        add_callers: "호출자 추가",
        add_targets: "호출 대상 추가",
        isolate: "선택만 보기",
        hide_selected: "선택 숨기기",
        show_all: "모두 표시",
        edges: "연결선",
        legend: "범례",
        legend_node_desc: "도메인(호스트) 하나",
        legend_node_size: "노드 크기",
        legend_node_size_desc: "요청 수 비례 (로그 비율)",
        legend_first_party_desc: "실선 테두리 · 같은 eTLD+1",
        legend_third_party_desc: "점선 테두리 · 다른 eTLD+1",
        legend_referer_desc: "페이지 리소스 호출 (참조 → 대상)",
        legend_origin_desc: "Origin 헤더 교차 출처 요청",
        legend_redirect_desc: "3xx 응답 Location 대상",
        legend_active: "강조",
        legend_active_desc: "호버·선택한 도메인과 선",
        legend_self_loop: "고리 선",
        legend_self_loop_desc: "같은 도메인 내 관계",
        legend_drag: "드래그",
        legend_drag_desc: "영역 선택 / 선택 이동",
        legend_click: "클릭",
        legend_click_desc: "호스트 선택",
        legend_pan: "Space + 드래그",
        legend_pan_desc: "이동",
        export: "내보내기",
        save_tree_text: "트리를 텍스트(.txt)로 저장",
        save_map_json: "맵을 JSON(.json)으로 저장",
        save_graph_mermaid: "그래프를 Mermaid(.mmd)로 저장",
        save_graph_dot: "그래프를 Graphviz DOT(.dot)로 저장",
        copy_mermaid: "Mermaid를 클립보드에 복사",
        copy_dot: "DOT를 클립보드에 복사",
        no_relationships: "아직 도메인 관계가 없습니다",
        referer: "Referer",
        origin_cors: "Origin (CORS)",
        redirect: "리다이렉트 (3xx)",
        no_urls_yet: "캡처된 URL이 없습니다",
        no_nodes_match: "필터와 일치하는 노드가 없습니다",
        node: "노드",
        no_node_selected: "선택된 노드 없음",
        show_in_tree: "트리에서 보기",
        show_in_tree_compact: "트리",
        subtree_requests: "경로 전체 요청",
        show_in_requests: "요청 목록에서 보기",
        show_in_requests_compact: "요청",
        methods: "메서드",
        content_type: "Content-Type",
        transferred: "전송량",
        response_time: "응답 시간",
        observed: "관측 기간",
        party: "구분",
        folded_ids: "접힌 ID",
        no_path_info: "경로 정보 없음",
        merged: "병합됨",
        recent_requests: "최근 요청",
        endpoints: "엔드포인트",
        endpoint_col_method: "메서드",
        endpoint_col_endpoint: "엔드포인트",
        endpoint_col_requests: "요청",
        endpoint_col_errors: "오류",
        node_summary: "요약",
        back_to_endpoints: "← 전체",
        all_endpoints: "전체 엔드포인트",
        endpoint_no_match: "일치하는 엔드포인트 없음",
        endpoint_sort: "정렬",
        endpoint_errors_only: "오류만",
        endpoint_search_compact: "검색",
        endpoint_search: "메서드, 호스트, 경로",
        endpoint_col_average: "평균 ms",
        endpoint_col_rate: "오류율",
        invalid_target: "(잘못된 대상)",
        status_err_short: "오류",
        status_tun_short: "터널",
        status_pend_short: "대기",
        endpoint_parameters: "매개변수",
        endpoint_none: "없음",
        endpoint_col_name: "이름",
        endpoint_col_location: "위치",
        endpoint_col_type: "타입",
        endpoint_col_presence: "출현",
        endpoint_col_field: "필드",
        endpoint_col_part: "파트",
        endpoint_loc_path: "path",
        endpoint_loc_query: "query",
        endpoint_loc_header: "header",
        endpoint_optional: "선택",
        endpoint_mixed: "혼합",
        endpoint_request_body: "요청 본문",
        endpoint_responses: "응답",
        endpoint_no_responses: "관측된 응답 없음",
        endpoint_empty: "비어 있음",
        endpoint_unstructured: "필드 구조 없음",
        endpoint_invalid: "파싱 불가",
        endpoint_file: "파일",
        endpoint_field: "필드",
        endpoint_depth_limited: "더 깊은 중첩 생략",
        delete_from_session_heading: "세션에서 삭제",
        delete_from_session_confirm: "삭제",
    }
    ko_tooltips = {
        clear_hint: "캡처된 요청을 비우고 URL 맵을 초기화합니다.",
        fold_ids_hint: "정수·UUID·16진수 토큰 같은 ID 경로 조각을 /{id}로 묶습니다.",
        ascending: "오름차순",
        descending: "내림차순",
        relayout_hint: "도메인 관계 그래프 배치를 다시 계산합니다.",
        legend_hint: "그래프 범례 패널을 열거나 닫습니다.",
        reveal_endpoint: "트리에서 이 경로까지 펼칩니다.",
        endpoint_errors: "4xx, 5xx 및 실패한 요청",
        endpoint_average: "시간을 측정한 요청의 평균 소요 시간(밀리초)",
        show_in_tree_hint: "트리 보기로 전환해 이 호스트를 보여 줍니다.",
        show_in_requests_hint: "이 출처와 경로 접두사로 필터링된 요청 보기로 전환합니다.",
        show_endpoint_in_requests_hint: "이 메서드와 정확한 경로로 필터링된 요청 목록으로 전환합니다.",
        open_in_requests: "이 요청을 요청 보기에서 엽니다.",
    }
}

/// Label of the URL map sort menu.
#[must_use]
pub fn sort_label(lang: Language, field: &str) -> String {
    match lang {
        Language::English => format!("Sort: {field}"),
        Language::Korean => format!("정렬: {field}"),
    }
}

/// A choice of the graph's domain limit.
#[must_use]
pub fn top_domains(lang: Language, count: usize) -> String {
    match lang {
        Language::English => format!("Top {count} domains"),
        Language::Korean => format!("상위 도메인 {count}개"),
    }
}

/// Items of the graph node context menu, in menu order.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GraphMenuItem {
    /// Hide the target domains in the graph.
    HideInGraph,
    /// Hide every domain except the targets.
    ShowOnly,
    /// Remove the target domains' requests from the Requests list.
    HideInRequests,
    /// Show only the target domains' requests in the Requests list.
    ShowInRequests,
    /// Delete completed requests for the target domains from the session.
    DeleteFromSession,
}

impl GraphMenuItem {
    /// Node menu items in display order.
    pub const ALL: [Self; 5] = [
        Self::HideInGraph,
        Self::ShowOnly,
        Self::HideInRequests,
        Self::ShowInRequests,
        Self::DeleteFromSession,
    ];
}

/// Graph node context menu label; `count` targets above one are named.
#[must_use]
pub fn graph_menu_label(lang: Language, item: GraphMenuItem, count: usize) -> String {
    let many = count > 1;
    match (lang, item, many) {
        (Language::English, GraphMenuItem::HideInGraph, false) => "Hide in Graph".to_owned(),
        (Language::English, GraphMenuItem::HideInGraph, true) => format!("Hide {count} in Graph"),
        (Language::English, GraphMenuItem::ShowOnly, false) => "Show only this".to_owned(),
        (Language::English, GraphMenuItem::ShowOnly, true) => format!("Show only these {count}"),
        (Language::English, GraphMenuItem::HideInRequests, false) => "Hide in Requests".to_owned(),
        (Language::English, GraphMenuItem::HideInRequests, true) => {
            format!("Hide {count} in Requests")
        }
        (Language::English, GraphMenuItem::ShowInRequests, false) => "Show in Requests".to_owned(),
        (Language::English, GraphMenuItem::ShowInRequests, true) => {
            format!("Show {count} in Requests")
        }
        (Language::English, GraphMenuItem::DeleteFromSession, false) => {
            "Delete from session…".to_owned()
        }
        (Language::English, GraphMenuItem::DeleteFromSession, true) => {
            format!("Delete {count} from session…")
        }
        (Language::Korean, GraphMenuItem::HideInGraph, false) => "그래프에서 숨기기".to_owned(),
        (Language::Korean, GraphMenuItem::HideInGraph, true) => {
            format!("그래프에서 {count}개 숨기기")
        }
        (Language::Korean, GraphMenuItem::ShowOnly, false) => "이것만 보기".to_owned(),
        (Language::Korean, GraphMenuItem::ShowOnly, true) => format!("{count}개만 보기"),
        (Language::Korean, GraphMenuItem::HideInRequests, false) => {
            "요청 목록에서 숨기기".to_owned()
        }
        (Language::Korean, GraphMenuItem::HideInRequests, true) => {
            format!("요청 목록에서 {count}개 숨기기")
        }
        (Language::Korean, GraphMenuItem::ShowInRequests, false) => "요청 목록에서 보기".to_owned(),
        (Language::Korean, GraphMenuItem::ShowInRequests, true) => {
            format!("요청 목록에서 {count}개 보기")
        }
        (Language::Korean, GraphMenuItem::DeleteFromSession, false) => "세션에서 삭제…".to_owned(),
        (Language::Korean, GraphMenuItem::DeleteFromSession, true) => {
            format!("세션에서 {count}개 삭제…")
        }
    }
}

/// Maximum number of target domains named explicitly in the delete dialog.
const MAX_SHOWN_DELETE_DOMAINS: usize = 5;

/// Compact list of exact target hosts shown in the delete confirmation modal.
#[must_use]
pub fn delete_domains_list(lang: Language, domains: &[&str]) -> String {
    let Some(shown_slice) = domains.get(..MAX_SHOWN_DELETE_DOMAINS) else {
        return domains.join(", ");
    };
    let more = domains.len() - MAX_SHOWN_DELETE_DOMAINS;
    if more == 0 {
        return shown_slice.join(", ");
    }
    let shown = shown_slice.join(", ");
    match lang {
        Language::English => format!("{shown} (+{more} more)"),
        Language::Korean => format!("{shown} 외 {more}개"),
    }
}

/// One-line confirmation prompt (or zero-eligible reason) showing target domain
/// count, eligible completed request count, and any active requests kept.
#[must_use]
pub fn delete_domains_prompt(
    lang: Language,
    domain_count: usize,
    eligible_requests: usize,
    skipped_live: usize,
) -> String {
    match lang {
        Language::English => {
            let domain_noun = if domain_count == 1 {
                "domain"
            } else {
                "domains"
            };
            let request_noun = if eligible_requests == 1 {
                "request"
            } else {
                "requests"
            };
            match (eligible_requests, skipped_live) {
                (0, 0) => {
                    format!("0 completed requests to delete for {domain_count} {domain_noun}.")
                }
                (0, live) => format!(
                    "0 completed requests to delete for {domain_count} {domain_noun} ({live} active kept)."
                ),
                (eligible, 0) => format!(
                    "Delete {eligible} completed {request_noun} for {domain_count} {domain_noun}?"
                ),
                (eligible, live) => format!(
                    "Delete {eligible} completed {request_noun} for {domain_count} {domain_noun} ({live} active kept)?"
                ),
            }
        }
        Language::Korean => match (eligible_requests, skipped_live) {
            (0, 0) => format!("도메인 {domain_count}개에 삭제할 완료된 요청이 0건입니다."),
            (0, live) => format!(
                "도메인 {domain_count}개에 삭제할 완료된 요청이 0건입니다 (진행 중 {live}건 유지)."
            ),
            (eligible, 0) => {
                format!("도메인 {domain_count}개의 완료된 요청 {eligible}건을 삭제할까요?")
            }
            (eligible, live) => format!(
                "도메인 {domain_count}개의 완료된 요청 {eligible}건을 삭제하고 진행 중 {live}건은 유지할까요?"
            ),
        },
    }
}

/// Count of domains hidden temporarily in the graph.
#[must_use]
pub fn hidden_domains(lang: Language, count: usize) -> String {
    match lang {
        Language::English => format!("{count} hidden"),
        Language::Korean => format!("숨김 {count}개"),
    }
}

/// Requests counted under a URL map node.
#[must_use]
pub fn request_total(lang: Language, count: u64) -> String {
    match lang {
        Language::English => format!("{count} req"),
        Language::Korean => format!("{count}건"),
    }
}

/// Error responses and failures counted under a URL map node.
#[must_use]
pub fn error_total(lang: Language, count: u64) -> String {
    match lang {
        Language::English => format!("{count} err"),
        Language::Korean => format!("오류 {count}"),
    }
}

/// Requests of a URL map node: the total, and the direct, retained, and
/// removed requests when they differ from it.
#[must_use]
pub fn node_requests(
    lang: Language,
    total: u64,
    direct: u64,
    retained: usize,
    evicted: u64,
) -> String {
    let mut parts = Vec::new();
    if direct > 0 && direct != total {
        parts.push(match lang {
            Language::English => format!("{direct} direct"),
            Language::Korean => format!("직접 {direct}건"),
        });
    }
    if evicted > 0 {
        parts.push(match lang {
            Language::English => format!("{retained} retained"),
            Language::Korean => format!("{retained}건 유지"),
        });
        parts.push(match lang {
            Language::English => format!("{evicted} removed"),
            Language::Korean => format!("오래된 기록 {evicted}건 정리됨"),
        });
    }
    if parts.is_empty() {
        total.to_string()
    } else {
        format!("{total} ({})", parts.join(", "))
    }
}

/// Average and maximum response time.
#[must_use]
pub fn avg_max(lang: Language, avg: f64, max: f64) -> String {
    match lang {
        Language::English => format!("avg {avg:.1} ms · max {max:.1} ms"),
        Language::Korean => format!("평균 {avg:.1} ms · 최대 {max:.1} ms"),
    }
}

/// Third-party requests under a node.
#[must_use]
pub fn third_party_hits(lang: Language, hits: u64) -> String {
    match lang {
        Language::English => format!("3rd-party · {hits} hits"),
        Language::Korean => format!("서드파티 · {hits}건"),
    }
}

#[must_use]
pub fn selected_domains(lang: Language, count: usize) -> String {
    match lang {
        Language::English => format!("{count} domains selected"),
        Language::Korean => format!("도메인 {count}개 선택"),
    }
}

/// Deeper requests merged into a node at the node limit.
#[must_use]
pub fn merged_at_cap(lang: Language, count: u64) -> String {
    match lang {
        Language::English => format!("{count} deeper requests at the node limit"),
        Language::Korean => format!("노드 한도로 병합된 하위 요청 {count}건"),
    }
}

/// The newest requests listed out of all retained ones.
#[must_use]
pub fn newest_of(lang: Language, shown: usize, total: usize) -> String {
    match lang {
        Language::English => format!("Newest {shown} of {total}"),
        Language::Korean => format!("최근 {shown}/{total}건"),
    }
}

/// Session-wide omissions from the queue or endpoint capacity limit.
#[must_use]
pub fn analysis_skipped(lang: Language, count: u64) -> String {
    match lang {
        Language::English => format!("Requests excluded from endpoint totals · {count}"),
        Language::Korean => format!("세션 엔드포인트 집계 제외 {count}건"),
    }
}

/// Tunnel target preview in the node detail pane.
#[must_use]
pub fn tunnel_target(lang: Language, origin: &str) -> String {
    match lang {
        Language::English => format!("{origin} (tunnel)"),
        Language::Korean => format!("{origin} (터널)"),
    }
}

/// Domain node summary passed into [`graph_node_tooltip`].
#[derive(Clone, Copy, Debug)]
pub struct GraphNodeSummary<'a> {
    pub host: &'a str,
    pub site: &'a str,
    pub third_party: bool,
    pub request_count: u64,
    pub error_count: u64,
    pub total_bytes: u64,
    pub outgoing: usize,
    pub incoming: usize,
}

/// Multi-line summary tooltip for a domain node in the relationship graph.
#[must_use]
pub fn graph_node_tooltip(lang: Language, node: GraphNodeSummary<'_>) -> String {
    let party = if node.third_party {
        lang.shared().third_party
    } else {
        lang.shared().first_party
    };
    let bytes = ByteSize::new(node.total_bytes);
    match lang {
        Language::English => format!(
            "{}\nSite (eTLD+1): {}\nParty: {party}\nRequests: {} · Errors: {} · Size: {bytes}\nEdges: {} outgoing, {} incoming",
            node.host,
            node.site,
            node.request_count,
            node.error_count,
            node.outgoing,
            node.incoming
        ),
        Language::Korean => format!(
            "{}\n사이트 (eTLD+1): {}\n구분: {party}\n요청: {} · 오류: {} · 크기: {bytes}\n연결선: 발신 {}, 수신 {}",
            node.host,
            node.site,
            node.request_count,
            node.error_count,
            node.outgoing,
            node.incoming
        ),
    }
}
