use super::*;
use http_inspector_app::analysis::url::OriginKey;

#[test]
fn group_delta_stops_every_node_at_the_same_boundary() {
    let positions = [(0, 0.8, -0.7), (1, -0.6, 0.9)];
    let delta = clamp_group_delta(&positions, (0.4, 0.3));
    assert!((delta.0 - 0.15).abs() < 1e-6);
    assert!((delta.1 - 0.05).abs() < 1e-6);
    for (_, x, y) in positions {
        assert!((-0.95..=0.95).contains(&(x + delta.0)));
        assert!((-0.95..=0.95).contains(&(y + delta.1)));
    }
}

#[test]
fn legend_reflects_filtered_edge_count() {
    let mut graph = RelationshipGraph::default();
    let a = OriginKey::new("https", "app.example.com", None);
    let b = OriginKey::new("https", "cdn.other.net", None);
    graph.record_request(&a, false);
    graph.record_request(&b, true);
    graph.record_edge(
        "app.example.com",
        "cdn.other.net",
        "https://app.example.com/".to_owned(),
        "https://cdn.other.net/a.js".to_owned(),
        EdgeKind::Referer,
    );
    graph.record_edge(
        "app.example.com",
        "cdn.other.net",
        "https://app.example.com/".to_owned(),
        "https://cdn.other.net/a.js".to_owned(),
        EdgeKind::Origin,
    );

    let mut layout = ForceLayout::new(40);
    layout.sync(&graph);

    let selection = GraphSelection::default();
    let (all_text, capped) = summary_text(
        &layout,
        EdgeVisibility::default(),
        &selection,
        Language::English,
    );
    assert!(!capped);
    assert_eq!(all_text, "2 domains · 2 edges");

    let only_referer = EdgeVisibility {
        referer: true,
        origin: false,
        redirect: false,
    };
    let (filtered_text, _) = summary_text(&layout, only_referer, &selection, Language::English);
    assert_eq!(filtered_text, "2 domains · 1/2 edges");

    let (ko_text, _) = summary_text(&layout, only_referer, &selection, Language::Korean);
    assert_eq!(ko_text, "도메인 2 · 연결선 1/2");

    let hidden = GraphSelection {
        hosts: BTreeSet::new(),
        hidden_hosts: BTreeSet::from(["cdn.other.net".to_owned()]),
    };
    let shown = visible_nodes(layout.nodes(), &hidden.hidden_hosts);
    assert_eq!(shown.iter().filter(|&&visible| visible).count(), 1);
    assert!(layout.edges().iter().all(|edge| !edge_is_visible(
        edge,
        EdgeVisibility::default(),
        &shown
    )));
    let positions: Vec<_> = layout
        .nodes()
        .iter()
        .enumerate()
        .map(|(index, _)| (Pos2::new(if index == 0 { 0.0 } else { 100.0 }, 0.0), 10.0))
        .collect();
    let hidden_index = layout
        .nodes()
        .iter()
        .position(|node| node.host == "cdn.other.net");
    if let Some(index) = hidden_index
        && let Some(position) = positions.get(index)
    {
        assert_eq!(hit_test(&positions, &shown, position.0), None);
    }
    let (hidden_text, capped) = summary_text(
        &layout,
        EdgeVisibility::default(),
        &hidden,
        Language::English,
    );
    assert!(!capped);
    assert_eq!(hidden_text, "1 domain · 0/2 edges");
}

#[test]
fn inactive_edges_and_legend_keep_non_text_contrast_and_hierarchy() {
    use crate::style::tokens::contrast_ratio;

    for theme in [egui::Theme::Dark, egui::Theme::Light] {
        let tokens = ThemeTokens::for_theme(theme);
        let edge = inactive_edge_stroke(&tokens);
        let node = inactive_node_stroke(&tokens);
        let active = active_stroke(&tokens);

        assert!((edge.width - StrokeWidth::GRAPH_EDGE).abs() < f32::EPSILON);
        assert!((node.width - StrokeWidth::STRUCTURAL).abs() < f32::EPSILON);
        assert!(edge.width < active.width, "{theme:?}: active stays thicker");
        assert_ne!(edge.color, active.color, "{theme:?}: active color differs");

        // Inactive edges and legend samples meet WCAG 1.4.11 (3:1) on both
        // the graph canvas (`pane`) and the `Edges` menu (`elevated`).
        for surface in [tokens.surfaces.pane, tokens.surfaces.elevated] {
            let ratio = contrast_ratio(edge.color, surface);
            assert!(
                ratio >= 3.0,
                "{theme:?}: inactive edge contrast {ratio:.2} on {surface:?}"
            );
        }
    }
}

#[test]
fn edge_kinds_have_distinct_dash_patterns() {
    let referer = edge_dash(EdgeKind::Referer);
    let origin = edge_dash(EdgeKind::Origin);
    let redirect = edge_dash(EdgeKind::Redirect);
    assert_eq!(referer, None);
    assert!(origin.is_some());
    assert!(redirect.is_some());
    assert_ne!(origin, redirect);
}

#[test]
fn activity_fades_independently_and_skips_history() {
    let ctx = egui::Context::default();
    let tokens = ThemeTokens::for_theme(egui::Theme::Dark);
    let base = inactive_edge_stroke(&tokens);
    let stroke =
        |activity: &Activity, version| activity.stroke(&ctx, version, base, tokens.accent.primary);
    let mut activity = Activity::default();
    activity.update(1, 7, 0.0);
    assert_eq!(stroke(&activity, 7), base);
    activity.update(2, 10, 1.0);
    let peak = stroke(&activity, 8);
    assert!(peak.width > base.width);
    assert_eq!(peak.color, tokens.accent.primary);
    assert_eq!(stroke(&activity, 10), peak);
    activity.update(3, 11, 1.3);
    let fading = stroke(&activity, 10);
    assert!(base.width < fading.width && fading.width < peak.width);
    assert_eq!(stroke(&activity, 11), peak);
    activity.update(4, 11, 1.7);
    assert_eq!(stroke(&activity, 10), base);
    assert!(stroke(&activity, 11).width > base.width);
    activity.update(9, 15, 1.8);
    assert_eq!(stroke(&activity, 15), base);
}

#[test]
fn search_emphasis_prioritizes_active_and_resets_without_query() {
    let mut graph = RelationshipGraph::default();
    for (host, third_party) in [
        ("app.example.test", false),
        ("api.example.test", false),
        ("cdn.example.test", true),
        ("tracker.other.net", true),
    ] {
        graph.record_request(&OriginKey::new("https", host, None), third_party);
    }
    let mut layout = ForceLayout::new(40);
    layout.sync(&graph);

    let index_of = |host: &str| {
        layout
            .nodes()
            .iter()
            .position(|node| node.host == host)
            .unwrap_or(usize::MAX)
    };
    let root_idx = index_of("app.example.test");
    let api_idx = index_of("api.example.test");
    let cdn_idx = index_of("cdn.example.test");
    let tracker_idx = index_of("tracker.other.net");

    let selected = BTreeSet::from(["api.example.test".to_owned()]);
    let hovered = Some(tracker_idx);

    // Without a query, active nodes stay active and all others use Default.
    let no_query = node_emphases(layout.nodes(), hovered, &selected, None);
    assert_eq!(no_query.get(root_idx), Some(&NodeEmphasis::Default));
    assert_eq!(no_query.get(api_idx), Some(&NodeEmphasis::Active));
    assert_eq!(no_query.get(cdn_idx), Some(&NodeEmphasis::Default));
    assert_eq!(no_query.get(tracker_idx), Some(&NodeEmphasis::Active));

    // With a query, active/hover takes precedence over both Matched and Dimmed.
    let query_hosts = HashSet::from(["api.example.test".to_owned(), "cdn.example.test".to_owned()]);
    let with_query = node_emphases(layout.nodes(), hovered, &selected, Some(&query_hosts));
    assert_eq!(with_query.get(root_idx), Some(&NodeEmphasis::Dimmed));
    assert_eq!(with_query.get(api_idx), Some(&NodeEmphasis::Active));
    assert_eq!(with_query.get(cdn_idx), Some(&NodeEmphasis::Matched));
    assert_eq!(with_query.get(tracker_idx), Some(&NodeEmphasis::Active));

    // Resetting the query restores the no-query emphases.
    let reset = node_emphases(layout.nodes(), hovered, &selected, None);
    assert_eq!(reset, no_query);
}

#[test]
fn search_node_styles_use_design_tokens_and_keep_aa_contrast() {
    use crate::style::tokens::contrast_ratio;

    for theme in [egui::Theme::Dark, egui::Theme::Light] {
        let tokens = ThemeTokens::for_theme(theme);
        let active = node_style(&tokens, NodeEmphasis::Active);
        let matched = node_style(&tokens, NodeEmphasis::Matched);
        let default = node_style(&tokens, NodeEmphasis::Default);
        let dimmed = node_style(&tokens, NodeEmphasis::Dimmed);

        assert_eq!(active.fill, tokens.surfaces.pane);
        assert_eq!(active.stroke, active_stroke(&tokens));
        assert_eq!(active.text, tokens.text.primary);

        assert_eq!(
            matched.fill,
            tokens.surfaces.pane.blend(tokens.surfaces.cross_highlight)
        );
        assert_eq!(matched.stroke, inactive_node_stroke(&tokens));
        assert_eq!(matched.text, tokens.text.primary);

        assert_eq!(default.fill, tokens.surfaces.pane);
        assert_eq!(default.stroke, inactive_node_stroke(&tokens));
        assert_eq!(default.text, tokens.text.secondary);

        assert_eq!(dimmed.fill, tokens.surfaces.pane);
        assert_eq!(dimmed.stroke, dimmed_node_stroke(&tokens));
        assert_eq!(dimmed.text, dimmed_node_text(&tokens));

        // D7 / D8: matched and dimmed text both satisfy WCAG AA (4.5:1),
        // while dimmed text stays visibly quieter than default and matched.
        let matched_cr = contrast_ratio(matched.text, matched.fill);
        let default_cr = contrast_ratio(default.text, tokens.surfaces.pane);
        let dimmed_cr = contrast_ratio(dimmed.text, tokens.surfaces.pane);
        assert!(
            matched_cr >= 4.5,
            "{theme:?}: matched text contrast {matched_cr:.2}"
        );
        assert!(
            dimmed_cr >= 4.5,
            "{theme:?}: dimmed text contrast {dimmed_cr:.2}"
        );
        assert!(
            dimmed_cr < default_cr && default_cr < matched_cr,
            "{theme:?}: expected dimmed ({dimmed_cr:.2}) < default ({default_cr:.2}) < matched ({matched_cr:.2})"
        );
    }
}

#[test]
fn fit_hosts_fits_only_displayed_matches_and_ignores_hidden_or_empty() {
    let mut graph = RelationshipGraph::default();
    for host in [
        "app.example.test",
        "api-1.example.test",
        "api-2.example.test",
        "api-hidden.example.test",
    ] {
        graph.record_request(&OriginKey::new("https", host, None), false);
    }
    let mut layout = ForceLayout::new(40);
    layout.sync(&graph);
    let coords = [
        ("app.example.test", -0.8, -0.8),
        ("api-1.example.test", 0.5, 0.4),
        ("api-2.example.test", 0.9, 0.8),
        ("api-hidden.example.test", -0.9, 0.9),
    ];
    for (host, x, y) in coords {
        if let Some(index) = layout.nodes().iter().position(|node| node.host == host) {
            layout.move_node(index, x, y);
        }
    }

    let rect = Rect::from_min_size(Pos2::new(40.0, 60.0), Vec2::new(600.0, 400.0));
    let hidden = BTreeSet::from(["api-hidden.example.test".to_owned()]);
    let matches = HashSet::from([
        "api-1.example.test".to_owned(),
        "api-2.example.test".to_owned(),
        "api-hidden.example.test".to_owned(),
    ]);

    let mut viewport = GraphViewport {
        zoom: 3.0,
        pan: Vec2::new(2.0, 2.0),
    };
    let before_api1 = viewport.to_screen(rect, 0.5, 0.4);
    assert!(!rect.contains(before_api1), "match starts offscreen");

    fit_hosts(&layout, rect, &mut viewport, |node| {
        matches.contains(&node.host) && !hidden.contains(&node.host)
    });
    assert!(rect.contains(viewport.to_screen(rect, 0.5, 0.4)));
    assert!(rect.contains(viewport.to_screen(rect, 0.9, 0.8)));

    // Center of fitted bounds should be the midpoint of visible matches only (0.7, 0.6).
    let midpoint = viewport.to_screen(rect, 0.7, 0.6);
    assert!((midpoint.x - rect.center().x).abs() < 1.0);
    assert!((midpoint.y - rect.center().y).abs() < 1.0);

    // No visible match (only hidden match) leaves viewport untouched.
    let saved = viewport;
    let only_hidden = HashSet::from(["api-hidden.example.test".to_owned()]);
    fit_hosts(&layout, rect, &mut viewport, |node| {
        only_hidden.contains(&node.host) && !hidden.contains(&node.host)
    });
    assert_eq!(viewport, saved);
}
