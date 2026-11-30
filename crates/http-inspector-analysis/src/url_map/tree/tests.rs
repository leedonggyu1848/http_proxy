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
