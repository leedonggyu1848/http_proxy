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
