use super::*;
use crate::url::OriginKey;

#[test]
fn caps_top_n_domains_and_settles_deterministically() {
    let mut graph = RelationshipGraph::default();
    for i in 0..15_u32 {
        let host = format!("host-{i:02}.example.com");
        let origin = OriginKey::new("https", &host, None);
        for _ in 0..=i {
            graph.record_request(&origin, i > 7);
        }
        if i > 0 {
            let prev = format!("host-{:02}.example.com", i - 1);
            graph.record_edge(
                &prev,
                &host,
                format!("https://{prev}/"),
                format!("https://{host}/"),
                EdgeKind::Referer,
            );
        }
    }

    let mut layout = ForceLayout::new(8);
    layout.sync(&graph);
    assert_eq!(layout.total_domains(), 15);
    assert_eq!(layout.nodes().len(), 8);
    assert!(!layout.is_settled());

    let mut rounds = 0;
    while !layout.is_settled() && rounds < 20 {
        let _ = layout.step(STEPS_PER_FRAME);
        rounds += 1;
    }
    assert!(layout.is_settled());
    for node in layout.nodes() {
        assert!(node.x.is_finite() && node.x.abs() <= 0.95);
        assert!(node.y.is_finite() && node.y.abs() <= 0.95);
    }
}

#[test]
fn updates_top_n_when_existing_domain_surpasses_shown_nodes_without_topology_change() {
    let mut graph = RelationshipGraph::default();
    let a = OriginKey::new("https", "a.example.com", None);
    let b = OriginKey::new("https", "b.example.com", None);
    let c = OriginKey::new("https", "c.example.com", None);
    for _ in 0..3 {
        graph.record_request(&a, false);
        graph.record_request(&c, false);
    }
    for _ in 0..5 {
        graph.record_request(&b, false);
    }
    let refer = |graph: &mut RelationshipGraph, destination: &OriginKey| {
        graph.record_edge(
            b.host(),
            destination.host(),
            "https://b.example.com/".to_owned(),
            format!("https://{}/", destination.host()),
            EdgeKind::Referer,
        );
        graph.version()
    };
    let first_edge_version = refer(&mut graph, &a);
    let last_edge_version = refer(&mut graph, &c);
    let mut layout = ForceLayout::new(2);
    layout.sync(&graph);
    let topo_before = graph.topology_version();
    let hosts_before: Vec<&str> = layout.nodes().iter().map(|n| n.host.as_str()).collect();
    assert_eq!(hosts_before, vec![a.host(), b.host()]);
    assert_eq!(
        layout.edges(),
        &[GraphEdge {
            activity_version: first_edge_version,
            from: 1,
            to: 0,
            kind: EdgeKind::Referer,
            count: 1,
            third_party: false,
        }]
    );

    // Settling and calling sync again while graph.version() is unchanged is a no-op.
    let _ = layout.step(MAX_TOTAL_STEPS + 1);
    assert!(layout.is_settled());
    layout.sync(&graph);
    assert!(layout.is_settled());

    graph.record_request(&b, true);
    graph.record_error(b.host());
    refer(&mut graph, &a);
    layout.sync(&graph);
    assert!(layout.is_settled());
    let retained_node = layout.nodes().last().cloned();
    assert_eq!(
        retained_node
            .as_ref()
            .map(|node| (node.request_count, node.error_count, node.third_party)),
        Some((6, 1, true))
    );
    assert_eq!(layout.edges().first().map(|edge| edge.count), Some(2));

    // One more request to `c.example.com` breaks the tie with `a.example.com`.
    graph.record_request(&c, false);
    assert_eq!(graph.topology_version(), topo_before);

    layout.sync(&graph);
    let hosts_after: Vec<&str> = layout.nodes().iter().map(|n| n.host.as_str()).collect();
    assert_eq!(hosts_after, vec![b.host(), c.host()]);
    assert_eq!(layout.nodes().first(), retained_node.as_ref());
    assert_eq!(
        layout.edges(),
        &[GraphEdge {
            activity_version: last_edge_version,
            from: 0,
            to: 1,
            kind: EdgeKind::Referer,
            count: 1,
            third_party: false,
        }]
    );
    assert!(!layout.is_settled());

    // Changing max_domains forces a rebuild even when graph.version() is unchanged.
    layout.set_max_domains(3);
    layout.sync(&graph);
    assert_eq!(layout.nodes().len(), 3);
}

#[test]
fn refreshes_counts_at_domain_limit_without_restarting_layout() {
    let mut graph = RelationshipGraph::default();
    let a = OriginKey::new("https", "a.example.com", None);
    let b = OriginKey::new("https", "b.example.com", None);
    graph.record_request(&a, false);
    graph.record_request(&b, false);

    let mut layout = ForceLayout::new(2);
    layout.sync(&graph);
    let _ = layout.step(1);
    graph.record_request(&a, false);
    layout.sync(&graph);
    assert_eq!(layout.steps_done, 1);
    assert_eq!(
        layout.nodes().first().map(|node| node.request_count),
        Some(2)
    );
}

#[test]
fn activity_tracks_both_endpoints_and_only_the_used_edge() {
    let mut graph = RelationshipGraph::default();
    let mut layout = ForceLayout::default();
    let target = OriginKey::new("https", "cdn.example.com", None);
    graph.record_request(&target, false);
    layout.sync(&graph);
    assert_eq!(
        layout.nodes().first().map(|node| node.activity_version),
        Some(graph.version())
    );
    let record = |graph: &mut RelationshipGraph, kind| {
        graph.record_edge(
            "app.example.com",
            target.host(),
            String::new(),
            String::new(),
            kind,
        );
    };
    record(&mut graph, EdgeKind::Origin);
    let origin = graph.version();
    record(&mut graph, EdgeKind::Referer);
    layout.sync(&graph);
    for _ in 0..2 {
        let latest = graph.version();
        graph.record_error(target.host());
        graph.add_bytes(target.host(), 100);
        layout.sync(&graph);
        assert_eq!(layout.nodes().len(), 2);
        assert!(
            layout
                .nodes()
                .iter()
                .all(|node| node.activity_version == latest)
        );
        assert_eq!(layout.edges().len(), 2);
        for edge in layout.edges() {
            assert_eq!(
                edge.activity_version,
                if edge.kind == EdgeKind::Origin {
                    origin
                } else {
                    latest
                }
            );
        }
        record(&mut graph, EdgeKind::Referer);
    }
}
