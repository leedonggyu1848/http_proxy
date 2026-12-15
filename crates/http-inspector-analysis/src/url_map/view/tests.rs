use std::time::{Duration, SystemTime};

use http::Method;

use super::super::stats::StatusBucket;
use super::super::tree::{ObservedInput, UrlMap};
use super::*;
use crate::url::{IdKind, parse_url};

fn obs(url: &str, status: StatusBucket, ct: &str, bytes: u64) -> ObservedInput {
    let Some(target) = parse_url(url) else {
        unreachable!("valid test url");
    };
    ObservedInput {
        target,
        method: Method::GET,
        status,
        content_type: Some(ct.to_owned()),
        bytes,
        duration: Some(Duration::from_millis(10)),
        started_at: SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000),
        referer: None,
        origin_header: None,
        redirect_location: None,
    }
}

#[test]
fn refreshing_existing_paths_matches_a_full_projection_for_every_order() {
    let repeated = "https://shop.test/users/101/orders";
    for fold_ids in [true, false] {
        let filter = TreeFilter {
            fold_ids,
            ..TreeFilter::default()
        };
        for sort in TreeSortField::ALL {
            for direction in [SortDirection::Asc, SortDirection::Desc] {
                let mut map = UrlMap::new();
                for url in [
                    repeated,
                    "https://shop.test/users/202/orders",
                    "https://shop.test/users/list",
                    "https://shop.test/cart",
                    "https://static.test/js",
                ] {
                    let _ = map.observe(obs(url, StatusBucket::S2xx, "application/json", 10));
                }
                let version = map.version();
                let mut roots = build_view_roots(&map, &filter, sort, direction);
                let mut update = obs(repeated, StatusBucket::S5xx, "text/plain", 100);
                update.duration = Some(Duration::from_millis(530));
                update.method = Method::POST;
                let _ = map.observe(update);
                assert!(map.refresh_view_stats(&mut roots, version, &filter, sort, direction));
                assert_eq!(roots, build_view_roots(&map, &filter, sort, direction));
            }
        }
    }
}

#[test]
fn refreshing_requires_a_rebuild_when_paths_can_enter_or_leave_the_tree() {
    let mut map = UrlMap::new();
    let url = "https://shop.test/users";
    let _ = map.observe(obs(url, StatusBucket::S2xx, "application/json", 10));
    let version = map.version();
    let filter = TreeFilter::default();
    let sort = TreeSortField::Name;
    let direction = SortDirection::Asc;
    let mut roots = build_view_roots(&map, &filter, sort, direction);
    let original = roots.clone();
    let _ = map.observe(obs(url, StatusBucket::S5xx, "text/plain", 80));
    let filtered = TreeFilter {
        status: StatusFilter::S5xx,
        ..filter.clone()
    };
    assert!(!map.refresh_view_stats(&mut roots, version, &filtered, sort, direction));
    let _ = map.observe(obs(
        "https://shop.test/cart",
        StatusBucket::S2xx,
        "text/plain",
        10,
    ));
    assert!(!map.refresh_view_stats(&mut roots, version, &filter, sort, direction));
    assert_eq!(roots, original);
    let before_clear = map.version();
    map.clear();
    assert!(!map.refresh_view_stats(&mut roots, before_clear, &filter, sort, direction));
}

#[test]
fn folds_sibling_ids_and_merges_descendants_when_enabled() {
    let mut map = UrlMap::new();
    let _ = map.observe(obs(
        "https://api.example.com/users/101/posts",
        StatusBucket::S2xx,
        "application/json",
        100,
    ));
    let _ = map.observe(obs(
        "https://api.example.com/users/202/posts",
        StatusBucket::S4xx,
        "application/json",
        50,
    ));
    let _ = map.observe(obs(
        "https://api.example.com/users/settings",
        StatusBucket::S2xx,
        "application/json",
        25,
    ));

    let folded_roots = build_view_roots(
        &map,
        &TreeFilter {
            fold_ids: true,
            ..TreeFilter::default()
        },
        TreeSortField::Name,
        SortDirection::Asc,
    );
    assert_eq!(folded_roots.len(), 1);
    let Some(users) = folded_roots.first().and_then(|r| r.children.first()) else {
        unreachable!("users node must exist");
    };
    assert_eq!(users.label, "/users");
    let labels: Vec<&str> = users.children.iter().map(|c| c.label.as_str()).collect();
    assert_eq!(labels, ["/settings", "/{id}"]);

    let Some(folded) = users.children.iter().find(|c| c.is_folded_id) else {
        unreachable!("folded id node must exist");
    };
    assert_eq!(folded.folded_count, 2);
    assert_eq!(folded.subtree.request_count, 2);
    assert!(folded.subtree.observed_id_kinds.contains(&IdKind::Integer));
    assert_eq!(folded.children.len(), 1);
    assert_eq!(
        folded.children.first().map(|c| c.label.as_str()),
        Some("/posts")
    );
    assert_eq!(
        folded.children.first().map(|c| c.subtree.total_bytes),
        Some(150)
    );

    // Turning off fold_ids shows all raw paths again without losing data.
    let unfolded_roots = build_view_roots(
        &map,
        &TreeFilter {
            fold_ids: false,
            ..TreeFilter::default()
        },
        TreeSortField::Name,
        SortDirection::Asc,
    );
    let Some(unfolded_users) = unfolded_roots.first().and_then(|r| r.children.first()) else {
        unreachable!("users node must exist");
    };
    let raw_labels: Vec<&str> = unfolded_users
        .children
        .iter()
        .map(|c| c.label.as_str())
        .collect();
    assert_eq!(raw_labels, ["/101", "/202", "/settings"]);
}

#[test]
fn sorts_and_filters_by_status_type_host_and_party() {
    let mut map = UrlMap::new();
    let _ = map.observe(obs(
        "https://app.example.com/index.html",
        StatusBucket::S2xx,
        "text/html",
        500,
    ));
    let mut third_party_script = obs(
        "https://cdn.other.net/tracker.js",
        StatusBucket::S5xx,
        "application/javascript",
        1_200,
    );
    third_party_script.referer = parse_url("https://app.example.com/index.html");
    let _ = map.observe(third_party_script);

    let by_bytes_desc = build_view_roots(
        &map,
        &TreeFilter::default(),
        TreeSortField::Bytes,
        SortDirection::Desc,
    );
    assert_eq!(
        by_bytes_desc.first().map(|r| r.label.as_str()),
        Some("https://cdn.other.net")
    );

    let only_third_party = build_view_roots(
        &map,
        &TreeFilter {
            party: PartyFilter::ThirdParty,
            ..TreeFilter::default()
        },
        TreeSortField::Name,
        SortDirection::Asc,
    );
    assert_eq!(only_third_party.len(), 1);
    assert_eq!(
        only_third_party.first().map(|r| r.label.as_str()),
        Some("https://cdn.other.net")
    );

    let only_html = build_view_roots(
        &map,
        &TreeFilter {
            content_type: ContentTypeFilter::Html,
            ..TreeFilter::default()
        },
        TreeSortField::Name,
        SortDirection::Asc,
    );
    assert_eq!(only_html.len(), 1);
    assert_eq!(
        only_html.first().map(|r| r.label.as_str()),
        Some("https://app.example.com")
    );
}

#[test]
fn content_type_filters_use_declared_formats_and_keep_images_separate() {
    for (content_type, expected) in [
        ("Text/HTML; charset=utf-8", ContentTypeFilter::Html),
        ("application/xhtml+xml", ContentTypeFilter::Html),
        (
            "Application/Problem+JSON; charset=utf-8",
            ContentTypeFilter::Json,
        ),
        ("application/jsonp", ContentTypeFilter::Other),
        ("application/ecmascript", ContentTypeFilter::Script),
        ("text/javascript", ContentTypeFilter::Script),
        ("application/javascriptish", ContentTypeFilter::Other),
        ("Text/CSS; charset=utf-8", ContentTypeFilter::Style),
        ("image/svg+xml", ContentTypeFilter::Image),
        ("application/xml", ContentTypeFilter::Other),
    ] {
        let mut map = UrlMap::new();
        let _ = map.observe(obs(
            "https://api.example.com/asset",
            StatusBucket::S2xx,
            content_type,
            100,
        ));
        for filter in ContentTypeFilter::ALL {
            let roots = build_view_roots(
                &map,
                &TreeFilter {
                    content_type: filter,
                    ..TreeFilter::default()
                },
                TreeSortField::Name,
                SortDirection::Asc,
            );
            assert_eq!(
                !roots.is_empty(),
                filter == ContentTypeFilter::All || filter == expected,
                "{content_type}: {filter:?}"
            );
        }
    }
}

#[test]
fn undeclared_content_type_does_not_match_active_type_filters() {
    let mut map = UrlMap::new();
    let mut input = obs(
        "https://api.example.com/asset",
        StatusBucket::S2xx,
        "text/plain",
        100,
    );
    input.content_type = None;
    let _ = map.observe(input);

    for filter in ContentTypeFilter::ALL {
        let roots = build_view_roots(
            &map,
            &TreeFilter {
                content_type: filter,
                ..TreeFilter::default()
            },
            TreeSortField::Name,
            SortDirection::Asc,
        );
        assert_eq!(
            !roots.is_empty(),
            filter == ContentTypeFilter::All,
            "{filter:?}"
        );
    }
}

#[test]
fn compound_filter_drops_empty_parent_nodes_unless_direct_matches() {
    let mut map = UrlMap::new();
    // Child /a is 200 JSON; child /b is 500 text/plain; root has no direct requests.
    let _ = map.observe(obs(
        "https://api.example.com/a",
        StatusBucket::S2xx,
        "application/json",
        100,
    ));
    let _ = map.observe(obs(
        "https://api.example.com/b",
        StatusBucket::S5xx,
        "text/plain",
        100,
    ));

    let compound = TreeFilter {
        status: StatusFilter::S5xx,
        content_type: ContentTypeFilter::Json,
        ..TreeFilter::default()
    };
    let roots = build_view_roots(&map, &compound, TreeSortField::Name, SortDirection::Asc);
    assert!(
        roots.is_empty(),
        "parent origin must be pruned when no child or direct request satisfies all compound filters"
    );

    // Once the root itself receives a direct 500 JSON response, it should be kept.
    let _ = map.observe(obs(
        "https://api.example.com/",
        StatusBucket::S5xx,
        "application/json",
        50,
    ));
    let roots = build_view_roots(&map, &compound, TreeSortField::Name, SortDirection::Asc);
    assert_eq!(roots.len(), 1);
    assert!(roots.first().is_some_and(|root| root.children.is_empty()));
}

#[test]
fn rate_and_average_order_subtrees_by_observed_samples_with_unknowns_last() {
    let mut map = UrlMap::new();
    for (host, status, time) in [
        ("busy", StatusBucket::S5xx, Some(10)),
        ("busy", StatusBucket::S2xx, Some(90)),
        ("rare", StatusBucket::S4xx, Some(30)),
        ("rare", StatusBucket::Pending, None),
        ("rare", StatusBucket::Tunnel, None),
        ("unknown", StatusBucket::Pending, None),
    ] {
        let mut sample = obs(&format!("https://{host}.test/api"), status, "text/plain", 1);
        sample.duration = time.map(Duration::from_millis);
        let _ = map.observe(sample);
    }
    let hosts = |sort, direction| {
        build_view_roots(&map, &TreeFilter::default(), sort, direction)
            .iter()
            .map(|node| node.key.origin.host().to_owned())
            .collect::<Vec<_>>()
    };
    let rare_first = ["rare.test", "busy.test", "unknown.test"];
    let busy_first = ["busy.test", "rare.test", "unknown.test"];
    assert_eq!(
        hosts(TreeSortField::ErrorRate, SortDirection::Desc),
        rare_first
    );
    assert_eq!(
        hosts(TreeSortField::ErrorRate, SortDirection::Asc),
        busy_first
    );
    assert_eq!(
        hosts(TreeSortField::Average, SortDirection::Desc),
        busy_first
    );
    assert_eq!(
        hosts(TreeSortField::Average, SortDirection::Asc),
        rare_first
    );
}
