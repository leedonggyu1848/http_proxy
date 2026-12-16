use std::error::Error;

use http::header::{CONTENT_TYPE, LOCATION, REFERER};
use http::{HeaderValue, StatusCode, Version};
use http_inspector_exchange::{
    BodyLifecycle, BodyPreviewWriter, CaptureSource, CapturedRequest, CapturedResponse,
    ExchangeBuilder, ExchangeWriter, HeaderPreview, Outcome, RecordId, ResponseFixture, SessionId,
};

use super::*;
use crate::url::{parse_origin_header, parse_url};

fn sample_input(url: &str, status: StatusBucket, bytes: u64) -> ObservedInput {
    let Some(target) = parse_url(url) else {
        unreachable!("test URL is valid: {url}");
    };
    ObservedInput {
        target,
        method: Method::GET,
        status,
        content_type: Some("application/json".to_owned()),
        bytes,
        duration: Some(Duration::from_millis(25)),
        started_at: SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000),
        referer: None,
        origin_header: None,
        redirect_location: None,
    }
}

#[test]
fn inserts_hierarchy_rolls_up_stats_and_keeps_only_query_names() {
    let mut map = UrlMap::new();
    let _ = map.observe(sample_input(
        "https://api.example.com/v1/users?token=SECRET_VALUE&page=1",
        StatusBucket::S2xx,
        120,
    ));
    let mut post = sample_input(
        "https://api.example.com/v1/users/42?page=2&secret=DO_NOT_KEEP",
        StatusBucket::S4xx,
        80,
    );
    post.method = Method::POST;
    let _ = map.observe(post);

    // origin + v1 + users + 42 = 4 nodes
    assert_eq!(map.node_count(), 4);
    let origin_id = map
        .origins()
        .get(&OriginKey::new("https", "api.example.com", None))
        .copied();
    let root = origin_id.and_then(|id| map.node(id));
    assert!(root.is_some());
    if let Some(root) = root {
        assert_eq!(root.subtree.request_count, 2);
        assert_eq!(root.subtree.total_bytes, 200);
        assert_eq!(root.subtree.status.s2xx, 1);
        assert_eq!(root.subtree.status.s4xx, 1);
        assert_eq!(root.subtree.methods.names(), ["GET", "POST"]);
        assert_eq!(root.subtree.query_params.get("token"), Some(&1));
        assert_eq!(root.subtree.query_params.get("page"), Some(&2));
        assert!(!root.subtree.query_params.contains_key("SECRET_VALUE"));
        assert!(!root.subtree.query_params.contains_key("DO_NOT_KEEP"));
    }
}

#[test]
fn enforces_node_cap_by_folding_overflow_into_deepest_ancestor() {
    let mut map = UrlMap::with_max_nodes(3);
    // Allocates origin (1), api (2), users (3) -> hits cap at 3.
    let _ = map.observe(sample_input(
        "https://example.com/api/users",
        StatusBucket::S2xx,
        10,
    ));
    assert_eq!(map.node_count(), 3);
    assert!(!map.node_limit_reached());

    // Deeper path cannot allocate a 4th node; folds into `/api/users`.
    let overflow_id = map.observe(sample_input(
        "https://example.com/api/users/999/profile",
        StatusBucket::S2xx,
        30,
    ));
    assert_eq!(map.node_count(), 3);
    assert!(map.node_limit_reached());
    let node = overflow_id.and_then(|id| map.node(id));
    assert_eq!(node.map(|n| n.segment.as_str()), Some("users"));
    assert_eq!(node.map(|n| n.direct.request_count), Some(2));
    assert_eq!(node.map(|n| n.direct.overflow_merged), Some(1));
    assert_eq!(node.map(|n| n.subtree.total_bytes), Some(40));
}

#[test]
fn collects_referer_origin_and_redirect_edges_without_query_values() {
    let mut map = UrlMap::new();
    let mut req = sample_input(
        "https://cdn.thirdparty.net/sdk.js?api_key=SECRET_KEY",
        StatusBucket::S3xx,
        50,
    );
    req.referer = parse_url("https://shop.example.com/cart?session=SENSITIVE_REF");
    req.origin_header = parse_origin_header("https://shop.example.com");
    req.redirect_location = parse_url("https://static.thirdparty.net/v2/sdk.js?sig=SECRET_SIG");

    let _ = map.observe(req);

    assert_eq!(map.graph().domain_edges().len(), 3);
    for url_edge in map.graph().url_edges().keys() {
        assert!(!url_edge.from_url.contains("SENSITIVE_REF"));
        assert!(!url_edge.from_url.contains("SECRET_KEY"));
        assert!(!url_edge.to_url.contains("SECRET_KEY"));
        assert!(!url_edge.to_url.contains("SECRET_SIG"));
    }
    assert!(
        map.graph()
            .domains()
            .get("cdn.thirdparty.net")
            .is_some_and(super::super::edges::DomainSummary::is_third_party)
    );
}

fn completed_exchange(
    method: Method,
    url: &str,
    status: StatusCode,
    body: &str,
) -> Result<Exchange, Box<dyn Error>> {
    Ok(ExchangeBuilder::http(method, url)?.respond(
        ResponseFixture::new(status)
            .header(CONTENT_TYPE, HeaderValue::from_static("application/json"))
            .body(body.to_owned(), BodyLifecycle::Complete),
    )?)
}

fn http_root<'a>(map: &'a UrlMap, host: &str) -> Result<&'a MapNode, Box<dyn Error>> {
    let origin = OriginKey::new("http", host, None);
    let root_id = map
        .origins()
        .get(&origin)
        .copied()
        .ok_or_else(|| format!("missing origin for {host}"))?;
    map.node(root_id).ok_or_else(|| "missing root".into())
}

#[test]
fn remove_records_prunes_empty_nodes_and_preserves_siblings() -> Result<(), Box<dyn Error>> {
    let mut map = UrlMap::new();
    let keep = completed_exchange(
        Method::GET,
        "http://api.test/v1/keep?a=1",
        StatusCode::OK,
        "1234",
    )?;
    let drop = completed_exchange(
        Method::POST,
        "http://api.test/v1/drop/leaf?b=2",
        StatusCode::INTERNAL_SERVER_ERROR,
        "12345678",
    )?;
    let _ = map.observe_exchange(&keep).ok_or("missing keep node")?;
    let drop_node = map.observe_exchange(&drop).ok_or("missing drop node")?;
    assert_eq!(map.node_count(), 5);

    assert_eq!(map.remove_records(&[drop.id(), drop.id()]), 1);
    assert!(map.node(drop_node).is_none());
    assert_eq!(map.node_count(), 3);
    assert_keep_subtree(&map)?;

    // Removing the last record prunes all remaining nodes and the origin.
    let ver_before_noop = map.version();
    assert_eq!(map.remove_records(&[drop.id()]), 0);
    assert_eq!(map.version(), ver_before_noop);

    assert_eq!(map.remove_records(&[keep.id()]), 1);
    assert_eq!(map.node_count(), 0);
    assert!(map.origins().is_empty());
    assert!(map.graph().domains().is_empty());

    // Re-observing the same URL allocates clean nodes again.
    let fresh = completed_exchange(Method::GET, "http://api.test/v1/keep", StatusCode::OK, "ok")?;
    assert!(map.observe_exchange(&fresh).is_some());
    assert_eq!(map.node_count(), 3);
    Ok(())
}

fn assert_keep_subtree(map: &UrlMap) -> Result<(), Box<dyn Error>> {
    let root = http_root(map, "api.test")?;
    assert_eq!(root.subtree.request_count, 1);
    assert_eq!(root.subtree.methods.names(), ["GET"]);
    assert_eq!(root.subtree.status.s2xx, 1);
    assert_eq!(root.subtree.status.s5xx, 0);
    assert_eq!(root.subtree.total_bytes, 4);
    assert_eq!(root.subtree.query_params.get("a"), Some(&1));
    assert!(!root.subtree.query_params.contains_key("b"));
    assert_eq!(
        map.graph().domains().get("api.test").map(|d| (
            d.request_count,
            d.error_count,
            d.total_bytes
        )),
        Some((1, 0, 4))
    );
    Ok(())
}

#[test]
fn remove_records_handles_cross_domain_edges_and_still_referenced_domains()
-> Result<(), Box<dyn Error>> {
    let mut map = UrlMap::new();
    let app = ExchangeBuilder::inspected_https(Method::GET, "https://app.test/index")?
        .respond(ResponseFixture::new(StatusCode::OK).body("hi", BodyLifecycle::Complete))?;
    let cdn = ExchangeBuilder::inspected_https(Method::GET, "https://cdn.test/sdk.js")?
        .header(
            REFERER,
            HeaderValue::from_static("https://app.test/index?secret=1"),
        )
        .respond(ResponseFixture::new(StatusCode::OK))?;
    let redir = ExchangeBuilder::inspected_https(Method::GET, "https://short.test/go")?.respond(
        ResponseFixture::new(StatusCode::FOUND).header(
            LOCATION,
            HeaderValue::from_static("https://landing.test/home"),
        ),
    )?;

    for exchange in [&app, &cdn, &redir] {
        let _ = map.observe_exchange(exchange);
    }
    for host in ["app.test", "cdn.test", "short.test", "landing.test"] {
        assert!(map.graph().domains().contains_key(host));
    }

    // Deleting `app.test`'s own request removes its URL tree origin, but `app.test`
    // stays in the graph with request_count == 0 because `cdn.test` still references it.
    assert_eq!(map.remove_records(&[app.id()]), 1);
    assert!(
        !map.origins()
            .contains_key(&OriginKey::new("https", "app.test", None))
    );
    let app_summary = map
        .graph()
        .domains()
        .get("app.test")
        .ok_or("app.test must remain referenced")?;
    assert_eq!(app_summary.request_count, 0);
    assert!(app_summary.origins.is_empty());
    assert_eq!(map.graph().domain_edges().len(), 2);

    // Deleting `short.test` removes the redirect edge and prunes both `short.test` and `landing.test`.
    let topo_before = map.graph().topology_version();
    assert_eq!(map.remove_records(&[redir.id()]), 1);
    assert!(map.graph().topology_version() > topo_before);
    assert!(!map.graph().domains().contains_key("short.test"));
    assert!(!map.graph().domains().contains_key("landing.test"));
    assert_eq!(map.graph().domain_edges().len(), 1);

    // Deleting `cdn.test` removes the Referer edge and prunes both `cdn.test` and `app.test`.
    assert_eq!(map.remove_records(&[cdn.id()]), 1);
    assert!(map.graph().domains().is_empty());
    assert!(map.graph().domain_edges().is_empty());
    assert!(map.graph().url_edges().is_empty());
    Ok(())
}

#[test]
fn eviction_folds_history_so_later_deletes_preserve_evicted_aggregates()
-> Result<(), Box<dyn Error>> {
    let mut map = UrlMap::new();
    let evicted = completed_exchange(Method::GET, "http://alpha.test/same", StatusCode::OK, "123")?;
    let retained = completed_exchange(
        Method::POST,
        "http://alpha.test/same",
        StatusCode::BAD_REQUEST,
        "123456",
    )?;
    let _ = map.observe_exchange(&evicted);
    let _ = map.observe_exchange(&retained);

    map.record_evicted(evicted.id());
    assert_eq!(map.remove_records(&[evicted.id()]), 0);

    // Removing the retained record on the exact same node preserves the evicted history.
    assert_eq!(map.remove_records(&[retained.id()]), 1);
    let root = http_root(&map, "alpha.test")?;
    assert_eq!(root.subtree.request_count, 1);
    assert_eq!(root.subtree.methods.names(), ["GET"]);
    assert_eq!(root.subtree.status.s2xx, 1);
    assert_eq!(root.subtree.status.s4xx, 0);
    assert_eq!(root.subtree.total_bytes, 3);
    assert!(root.subtree.first_seen.is_some());
    assert!(root.subtree.last_seen.is_some());
    Ok(())
}

#[test]
fn deleting_settled_exchange_before_sync_live_reverses_only_applied_effects()
-> Result<(), Box<dyn Error>> {
    let mut map = UrlMap::new();
    let writer = ExchangeWriter::start(
        RecordId::next(),
        SessionId::next(),
        CaptureSource::HttpProxy,
        CapturedRequest::new(
            Method::GET,
            "http://race.test/item".to_owned(),
            HeaderPreview::default(),
            Vec::new(),
        ),
    );
    let exchange = writer.exchange().clone();
    let _ = map.observe_exchange(&exchange).ok_or("missing node")?;

    // Exchange settles before `sync_live()` runs, then is removed.
    let body = BodyPreviewWriter::new(16);
    body.observe(b"hello");
    body.complete();
    assert!(writer.settle(Outcome::Response(CapturedResponse::new(
        StatusCode::OK,
        Version::HTTP_11,
        "OK".to_owned(),
        HeaderPreview::default(),
        body.preview(),
    ))));

    assert_eq!(map.remove_records(&[exchange.id()]), 1);
    assert_eq!(map.node_count(), 0);
    assert!(map.graph().domains().is_empty());
    assert!(!map.sync_live());
    Ok(())
}

#[test]
fn repeated_add_and_delete_churn_bounds_arena_and_invalidates_stale_node_ids()
-> Result<(), Box<dyn Error>> {
    let mut map = UrlMap::with_max_nodes(6);
    let mut stale_ids = Vec::new();
    let mut saw_slot_reuse = false;

    for cycle in 0..64_u32 {
        let exchange = completed_exchange(
            Method::GET,
            &format!("http://churn-{cycle}.test/v1/leaf-{cycle}"),
            StatusCode::OK,
            "ok",
        )?;
        let leaf_id = map
            .observe_exchange(&exchange)
            .ok_or("expected leaf node during churn")?;
        if let Some(&first_stale) = stale_ids.first() {
            assert!(map.node(first_stale).is_none());
            if leaf_id.index() == first_stale.index() {
                assert_ne!(leaf_id, first_stale);
                saw_slot_reuse = true;
            }
        }
        assert!(map.nodes.len() <= map.max_nodes());
        assert_eq!(map.remove_records(&[exchange.id()]), 1);
        assert_eq!(map.node_count(), 0);
        assert!(map.node(leaf_id).is_none());
        assert!(map.nodes.len() <= map.max_nodes());
        assert!(map.free_slots.len() <= map.max_nodes());
        stale_ids.push(leaf_id);
    }

    assert!(saw_slot_reuse, "expected pruned arena slots to be reused");

    // Even after `clear()`, an earlier NodeId must not alias a freshly allocated slot.
    let pre_clear_exchange =
        completed_exchange(Method::GET, "http://clear.test/a", StatusCode::OK, "ok")?;
    let pre_clear_id = map
        .observe_exchange(&pre_clear_exchange)
        .ok_or("missing pre-clear node")?;
    map.clear();
    let post_clear_exchange =
        completed_exchange(Method::GET, "http://clear.test/b", StatusCode::OK, "ok")?;
    let post_clear_id = map
        .observe_exchange(&post_clear_exchange)
        .ok_or("missing post-clear node")?;
    assert_eq!(pre_clear_id.index(), post_clear_id.index());
    assert_ne!(pre_clear_id, post_clear_id);
    assert!(map.node(pre_clear_id).is_none());
    Ok(())
}

#[test]
fn non_extremum_and_extremum_deletes_maintain_direct_and_subtree_extrema()
-> Result<(), Box<dyn Error>> {
    let mut map = UrlMap::new();
    let baseline = sample_input("http://ext.test/api", StatusBucket::S2xx, 1);
    let baseline_at = baseline.started_at;
    let node_id = map.observe(baseline).ok_or("missing baseline node")?;
    let first = completed_exchange(Method::GET, "http://ext.test/api", StatusCode::OK, "1")?;
    let second = completed_exchange(Method::GET, "http://ext.test/api", StatusCode::OK, "2")?;

    let _ = map.observe_exchange(&first).ok_or("missing first")?;
    let _ = map.observe_exchange(&second).ok_or("missing second")?;

    // Deleting `first` (not `first_seen`) keeps the historical `first_seen` and latest `last_seen`.
    assert_eq!(map.remove_records(&[first.id()]), 1);
    let node = map.node(node_id).ok_or("missing node after first delete")?;
    assert_eq!(node.direct.first_seen, Some(baseline_at));
    assert_eq!(node.direct.last_seen, Some(second.started_at()));

    // Deleting `second` (`last_seen` extremum) recomputes `last_seen` back to the historical baseline.
    assert_eq!(map.remove_records(&[second.id()]), 1);
    let node = map
        .node(node_id)
        .ok_or("missing node after second delete")?;
    assert_eq!(node.direct.first_seen, Some(baseline_at));
    assert_eq!(node.direct.last_seen, Some(baseline_at));
    assert_eq!(node.direct.max_duration_micros(), 25_000);
    let root = http_root(&map, "ext.test")?;
    assert_eq!(root.subtree.first_seen, Some(baseline_at));
    assert_eq!(root.subtree.last_seen, Some(baseline_at));
    Ok(())
}

#[test]
fn arena_entry_and_recorded_effects_stay_compact() {
    assert_eq!(std::mem::size_of::<ArenaEntry>(), 16);
    assert!(std::mem::size_of::<RecordedEffects>() <= 152);
}

#[test]
fn removing_records_forces_cached_projections_to_rebuild() -> Result<(), Box<dyn Error>> {
    use crate::url_map::{SortDirection, TreeFilter, TreeSortField, build_view_roots};

    let filter = TreeFilter::default();
    let (sort, direction) = (TreeSortField::Requests, SortDirection::Desc);
    let mut map = UrlMap::new();
    let keep = completed_exchange(Method::GET, "http://api.test/v1/keep", StatusCode::OK, "1")?;
    let drop = completed_exchange(
        Method::GET,
        "http://api.test/v1/drop",
        StatusCode::BAD_GATEWAY,
        "2",
    )?;
    let _ = map.observe_exchange(&keep).ok_or("missing keep node")?;
    let _ = map.observe_exchange(&drop).ok_or("missing drop node")?;
    let version = map.version();
    let mut roots = build_view_roots(&map, &filter, sort, direction);
    let original = roots.clone();

    // Pruning frees a slot and lowers ancestor stats outside the ancestor stamps.
    assert_eq!(map.remove_records(&[drop.id()]), 1);
    assert!(!map.refresh_view_stats(&mut roots, version, &filter, sort, direction));
    assert_eq!(roots, original);

    // After a rebuild, later arrivals on existing paths refresh again.
    let version = map.version();
    let mut roots = build_view_roots(&map, &filter, sort, direction);
    let again = completed_exchange(Method::GET, "http://api.test/v1/keep", StatusCode::OK, "3")?;
    let _ = map.observe_exchange(&again).ok_or("missing keep node")?;
    assert!(map.refresh_view_stats(&mut roots, version, &filter, sort, direction));
    assert_eq!(roots, build_view_roots(&map, &filter, sort, direction));
    Ok(())
}
