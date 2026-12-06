use super::*;
use http::Method;
use http_inspector_app::analysis::url::parse_url;
use http_inspector_app::analysis::url_map::{ObservedInput, StatusBucket};
use std::time::{Duration, SystemTime};

#[test]
fn jump_to_host_clears_blocking_filters_so_clicked_domain_is_selected() {
    let mut map = UrlMap::new();
    let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let Some(first_party) = parse_url("https://app.example.test/home") else {
        unreachable!("valid url");
    };
    let Some(third_party) = parse_url("https://cdn.other.net/app.js") else {
        unreachable!("valid url");
    };
    let _ = map.observe(ObservedInput {
        target: first_party.clone(),
        method: Method::GET,
        status: StatusBucket::S2xx,
        content_type: Some("text/html".to_owned()),
        bytes: 100,
        duration: None,
        started_at: now,
        referer: None,
        origin_header: None,
        redirect_location: None,
    });
    let _ = map.observe(ObservedInput {
        target: third_party,
        method: Method::GET,
        status: StatusBucket::S5xx,
        content_type: Some("application/javascript".to_owned()),
        bytes: 200,
        duration: None,
        started_at: now,
        referer: Some(first_party),
        origin_header: None,
        redirect_location: None,
    });

    let mut panel = MapPanel::new();
    panel.sub_view = MapSubView::Graph;
    panel.filter.status = StatusFilter::S5xx;
    panel.filter.content_type = ContentTypeFilter::Script;
    panel.filter.party = PartyFilter::ThirdParty;

    panel.jump_to_host(&map, "app.example.test");
    assert_eq!(panel.sub_view, MapSubView::Tree);
    assert_eq!(panel.filter.status, StatusFilter::All);
    assert_eq!(panel.filter.content_type, ContentTypeFilter::All);
    assert_eq!(panel.filter.party, PartyFilter::All);
    assert_eq!(
        panel.selected.as_ref().map(|k| k.origin.host()),
        Some("app.example.test")
    );
}

fn observe_url(map: &mut UrlMap, url: &str, status: StatusBucket, content_type: Option<&str>) {
    let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let Some(target) = parse_url(url) else {
        unreachable!("valid url: {url}");
    };
    let _ = map.observe(ObservedInput {
        target,
        method: Method::GET,
        status,
        content_type: content_type.map(str::to_owned),
        bytes: 128,
        duration: None,
        started_at: now,
        referer: None,
        origin_header: None,
        redirect_location: None,
    });
}

#[test]
fn graph_host_matches_tree_origins_for_scheme_port_and_case() {
    let mut map = UrlMap::new();
    observe_url(
        &mut map,
        "http://api.example.test/plain",
        StatusBucket::S2xx,
        None,
    );
    observe_url(
        &mut map,
        "https://api.example.test:8443/secure",
        StatusBucket::S2xx,
        None,
    );
    observe_url(
        &mut map,
        "https://other.test/page",
        StatusBucket::S2xx,
        None,
    );

    let mut panel = MapPanel::new();
    for query in [":8443", " HTTPS://API ", "other.test", "absent"] {
        panel.set_host_query(query.to_owned());
        panel.ensure_graph_matches(&map);
        let tree_hosts: HashSet<_> =
            build_view_roots(&map, &panel.filter, TreeSortField::Name, SortDirection::Asc)
                .into_iter()
                .map(|root| root.key.origin.host().to_owned())
                .collect();
        assert_eq!(panel.graph_matching_hosts, tree_hosts, "query: {query}");
    }

    panel.set_host_query(":8443".to_owned());
    panel.ensure_graph_matches(&map);
    assert_eq!(panel.graph_matching_hosts.len(), 1);
    observe_url(
        &mut map,
        "https://other.test:8443/new",
        StatusBucket::S2xx,
        None,
    );
    panel.ensure_graph_matches(&map);
    assert_eq!(panel.graph_matching_hosts.len(), 2);
    assert_eq!(panel.graph_match_version, map.version());
}

#[test]
fn graph_select_uses_first_unfiltered_root_without_changing_tree_filters() {
    let mut map = UrlMap::new();
    observe_url(
        &mut map,
        "http://example.test/plain",
        StatusBucket::S2xx,
        Some("text/html"),
    );
    observe_url(
        &mut map,
        "https://example.test:8443/secure",
        StatusBucket::S5xx,
        Some("application/json"),
    );
    let mut panel = MapPanel::new();
    panel.sub_view = MapSubView::Graph;
    panel.sort = TreeSortField::Name;
    panel.direction = SortDirection::Desc;
    panel.filter.host_query = "hidden.test".to_owned();
    panel.filter.status = StatusFilter::S4xx;
    panel.filter.content_type = ContentTypeFilter::Script;
    panel.filter.party = PartyFilter::ThirdParty;

    panel.select_host(&map, "example.test");
    let expected = build_view_roots(&map, &TreeFilter::default(), panel.sort, panel.direction)
        .into_iter()
        .find(|root| root.key.origin.host() == "example.test")
        .map(|root| root.key);
    assert_eq!(panel.selected, expected);
    assert_eq!(panel.sub_view, MapSubView::Graph);
    assert_eq!(panel.filter.host_query, "hidden.test");
    assert_eq!(panel.filter.status, StatusFilter::S4xx);
    assert_eq!(panel.filter.content_type, ContentTypeFilter::Script);
    assert_eq!(panel.filter.party, PartyFilter::ThirdParty);

    panel.select_host(&map, "absent.test");
    assert_eq!(panel.selected, expected);
    panel.clear();
    assert!(panel.selected.is_none());
    assert!(panel.unfiltered_roots.is_empty());
}

#[test]
fn jump_to_host_preserves_port_and_scheme_filters_matching_origin() {
    let mut map = UrlMap::new();
    observe_url(
        &mut map,
        "http://example.test/plain",
        StatusBucket::S2xx,
        Some("application/json"),
    );
    observe_url(
        &mut map,
        "https://example.test:8443/secure",
        StatusBucket::S2xx,
        Some("application/json"),
    );

    for query in [":8443", "https://"] {
        let mut panel = MapPanel::new();
        panel.sub_view = MapSubView::Graph;
        panel.filter.host_query = query.to_owned();
        panel.filter.status = StatusFilter::S2xx;
        panel.filter.content_type = ContentTypeFilter::Json;
        panel.filter.party = PartyFilter::FirstParty;

        panel.jump_to_host(&map, "example.test");

        assert_eq!(panel.sub_view, MapSubView::Tree);
        assert_eq!(panel.filter.host_query, query);
        assert_eq!(panel.filter.status, StatusFilter::S2xx);
        assert_eq!(panel.filter.content_type, ContentTypeFilter::Json);
        assert_eq!(panel.filter.party, PartyFilter::FirstParty);
        assert_eq!(panel.cached_roots.len(), 1);
        assert_eq!(
            panel
                .cached_roots
                .first()
                .map(|root| root.key.display_url())
                .as_deref(),
            Some("https://example.test:8443")
        );
        let Some(selected) = panel.selected.as_ref() else {
            unreachable!("matching root should be selected");
        };
        assert_eq!(selected.display_url(), "https://example.test:8443");
        assert_eq!(panel.expanded_overrides.get(selected), Some(&true));
        assert_eq!(panel.keyboard_scroll_to, Some(0));
    }
}

#[test]
fn jump_to_host_clears_non_matching_host_filter_when_host_exists() {
    let mut map = UrlMap::new();
    observe_url(
        &mut map,
        "https://example.test:8443/secure",
        StatusBucket::S2xx,
        Some("text/html"),
    );
    observe_url(
        &mut map,
        "https://other.test/page",
        StatusBucket::S2xx,
        Some("text/html"),
    );

    let mut panel = MapPanel::new();
    panel.sub_view = MapSubView::Graph;
    panel.filter.host_query = "other.test".to_owned();

    panel.jump_to_host(&map, "example.test");

    assert_eq!(panel.sub_view, MapSubView::Tree);
    assert_eq!(panel.filter.host_query, "");
    assert_eq!(
        panel
            .selected
            .as_ref()
            .map(ViewNodeKey::display_url)
            .as_deref(),
        Some("https://example.test:8443")
    );
}

#[test]
fn jump_to_host_clears_only_host_filter_when_other_filters_match() {
    let mut map = UrlMap::new();
    let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let Some(first_party) = parse_url("http://localhost:18080/app") else {
        unreachable!("valid url");
    };
    let Some(target_3rd) = parse_url("http://127.0.0.1:18443/secure") else {
        unreachable!("valid url");
    };
    let _ = map.observe(ObservedInput {
        target: first_party.clone(),
        method: Method::GET,
        status: StatusBucket::S2xx,
        content_type: Some("text/html".to_owned()),
        bytes: 100,
        duration: None,
        started_at: now,
        referer: None,
        origin_header: None,
        redirect_location: None,
    });
    let _ = map.observe(ObservedInput {
        target: target_3rd,
        method: Method::GET,
        status: StatusBucket::S2xx,
        content_type: Some("application/json".to_owned()),
        bytes: 120,
        duration: None,
        started_at: now,
        referer: Some(first_party),
        origin_header: None,
        redirect_location: None,
    });

    let mut panel = MapPanel::new();
    panel.sub_view = MapSubView::Graph;
    panel.filter.host_query = "localhost".to_owned();
    panel.filter.status = StatusFilter::S2xx;
    panel.filter.content_type = ContentTypeFilter::Json;
    panel.filter.party = PartyFilter::ThirdParty;

    panel.jump_to_host(&map, "127.0.0.1");

    assert_eq!(panel.sub_view, MapSubView::Tree);
    assert_eq!(panel.filter.host_query, "");
    assert_eq!(panel.filter.status, StatusFilter::S2xx);
    assert_eq!(panel.filter.content_type, ContentTypeFilter::Json);
    assert_eq!(panel.filter.party, PartyFilter::ThirdParty);
    let Some(selected) = panel.selected.as_ref() else {
        unreachable!("matching root should be selected");
    };
    assert_eq!(selected.display_url(), "http://127.0.0.1:18443");
    assert_eq!(panel.expanded_overrides.get(selected), Some(&true));
    assert_eq!(panel.keyboard_scroll_to, Some(0));
}

#[test]
fn jump_to_host_keeps_active_filters_when_host_is_absent_from_map() {
    let mut map = UrlMap::new();
    observe_url(
        &mut map,
        "https://example.test:8443/secure",
        StatusBucket::S2xx,
        Some("text/html"),
    );

    let mut panel = MapPanel::new();
    panel.sub_view = MapSubView::Graph;
    panel.filter.host_query = ":8443".to_owned();
    panel.filter.status = StatusFilter::S2xx;
    panel.filter.content_type = ContentTypeFilter::Html;
    panel.filter.party = PartyFilter::FirstParty;

    panel.jump_to_host(&map, "missing.test");

    assert_eq!(panel.sub_view, MapSubView::Tree);
    assert_eq!(panel.filter.host_query, ":8443");
    assert_eq!(panel.filter.status, StatusFilter::S2xx);
    assert_eq!(panel.filter.content_type, ContentTypeFilter::Html);
    assert_eq!(panel.filter.party, PartyFilter::FirstParty);
    assert!(panel.selected.is_none());
}
