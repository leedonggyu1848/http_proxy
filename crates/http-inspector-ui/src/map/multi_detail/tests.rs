use super::*;
use http::Method;
use http_inspector_app::analysis::endpoint_schema::{
    EndpointKey, EndpointSchemas, observe_exchange,
};
use http_inspector_app::analysis::url::OriginKey;
use http_inspector_app::analysis::url_map::{
    EdgeKind, SortDirection, TreeFilter, TreeSortField, UrlMap, build_view_roots,
};
use http_inspector_app::exchange::{
    BodyLifecycle, BodySide, Exchange, ExchangeBuilder, MemoryBodySource, ResponseFixture,
};

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn private_exchange(url: &str) -> Result<Exchange, Box<dyn std::error::Error>> {
    Ok(ExchangeBuilder::http(Method::GET, url)?
        .header(
            http::header::HeaderName::from_static("x-secret"),
            http::HeaderValue::from_static("HIDDEN_HEADER_VALUE"),
        )
        .header(
            http::header::CONTENT_TYPE,
            http::HeaderValue::from_static("application/json"),
        )
        .request_body(r#"{"secret":"HIDDEN_BODY_VALUE"}"#, BodyLifecycle::Complete)
        .respond(ResponseFixture::new(http::StatusCode::OK))?)
}

#[test]
fn totals_count_each_host_once_and_classify_directed_edges() {
    let mut graph = RelationshipGraph::default();
    for origin in [
        OriginKey::new("http", "a.test", None),
        OriginKey::new("https", "a.test", None),
        OriginKey::new("https", "b.test", None),
    ] {
        graph.record_request(&origin, false);
    }
    for (from, to, kind) in [
        ("a.test", "b.test", EdgeKind::Referer),
        ("b.test", "a.test", EdgeKind::Origin),
        ("x.test", "a.test", EdgeKind::Redirect),
        ("b.test", "y.test", EdgeKind::Referer),
        ("x.test", "y.test", EdgeKind::Origin),
    ] {
        graph.record_edge(
            from,
            to,
            format!("https://{from}/"),
            format!("https://{to}/"),
            kind,
        );
    }
    let hosts = BTreeSet::from(["a.test".to_owned(), "b.test".to_owned()]);
    let result = aggregate(&graph, &hosts);
    assert_eq!(result.totals.requests, 3);
    assert_eq!(result.totals.first_party, 3);
    assert_eq!(result.edges.len(), 4);
    assert_eq!(
        result
            .edges
            .iter()
            .filter(|(kind, _, _)| *kind == EdgeGroup::Internal)
            .count(),
        2
    );
    assert_eq!(
        result
            .edges
            .iter()
            .filter(|(kind, _, _)| *kind == EdgeGroup::Incoming)
            .count(),
        1
    );
    assert_eq!(
        result
            .edges
            .iter()
            .filter(|(kind, _, _)| *kind == EdgeGroup::Outgoing)
            .count(),
        1
    );
    let graph_only = BTreeSet::from(["a.test".to_owned(), "x.test".to_owned()]);
    assert_eq!(aggregate(&graph, &graph_only).totals.requests, 2);
}

#[test]
fn edge_rows_stay_below_heading_and_use_mono_counts() {
    let mut graph = RelationshipGraph::default();
    graph.record_edge(
        "a.test",
        "b.test",
        "http://a.test/".to_owned(),
        "http://b.test/".to_owned(),
        EdgeKind::Referer,
    );
    let hosts = BTreeSet::from(["a.test".to_owned(), "b.test".to_owned()]);
    let aggregate = aggregate(&graph, &hosts);
    let context = egui::Context::default();
    let mut output = context.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(700.0, 400.0),
            )),
            ..Default::default()
        },
        |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                edge_section(ui, &aggregate, EdgeGroup::Internal, Language::English);
            });
        },
    );
    let mut labels = Vec::new();
    for clipped in &output.shapes {
        collect_edge_labels(&clipped.shape, &mut labels);
    }
    output.textures_delta.clear();
    let heading = labels
        .iter()
        .find(|(text, _, _)| text == "Within selection");
    let relation = labels.iter().find(|(text, _, _)| text == "a.test → b.test");
    let count = labels.iter().find(|(text, _, _)| text == "1");
    assert!(
        heading
            .zip(relation)
            .is_some_and(|((_, heading, _), (_, relation, _))| {
                relation.top() - heading.bottom() < Layout::TREE_ROW_HEIGHT * 2.0
            })
    );
    assert!(count.is_some_and(|(_, _, font)| *font == fonts::data()));
}

fn collect_edge_labels(shape: &egui::Shape, labels: &mut Vec<(String, egui::Rect, egui::FontId)>) {
    match shape {
        egui::Shape::Text(item) => {
            let font = item
                .galley
                .job
                .sections
                .first()
                .map_or_else(fonts::data, |section| section.format.font_id.clone());
            labels.push((
                item.galley.text().to_owned(),
                item.visual_bounding_rect(),
                font,
            ));
        }
        egui::Shape::Vec(items) => {
            for item in items {
                collect_edge_labels(item, labels);
            }
        }
        _ => {}
    }
}

#[test]
fn multi_endpoint_cache_respects_origins_and_fold_ids() -> TestResult {
    let mut map = UrlMap::new();
    let mut schemas = EndpointSchemas::new();
    for url in [
        "http://a.test/users/101?secret=HIDDEN_QUERY_VALUE",
        "http://a.test/users/202?secret=HIDDEN_QUERY_VALUE",
        "http://a.test:8080/users/101?secret=HIDDEN_QUERY_VALUE",
        "http://b.test/health?secret=HIDDEN_QUERY_VALUE",
    ] {
        let exchange = ExchangeBuilder::http(Method::GET, url)?
            .respond(ResponseFixture::new(http::StatusCode::OK))?;
        let node = map.observe_exchange(&exchange).ok_or("missing node")?;
        schemas.record(
            &EndpointKey {
                node,
                method: Method::GET,
            },
            &observe_exchange(&exchange, &MemoryBodySource::new()),
        );
    }
    let hosts = BTreeSet::from(["a.test".to_owned(), "b.test".to_owned()]);
    let mut cache = EndpointCache::default();
    for (fold_ids, expected_rows) in [(false, 4), (true, 3)] {
        let roots = build_view_roots(
            &map,
            &TreeFilter {
                fold_ids,
                ..TreeFilter::default()
            },
            TreeSortField::Name,
            SortDirection::Asc,
        );
        let stamp = ProjectionStamp {
            generation: u64::from(fold_ids),
            unfiltered: true,
        };
        let (_, selected) = cache.sync_multi(&roots, &hosts, &schemas, stamp);
        assert_eq!(cache.rows().len(), expected_rows);
        assert!(
            cache
                .rows()
                .iter()
                .any(|row| row.key.display_url().starts_with("http://b.test/"))
        );
        assert!(
            cache
                .rows()
                .iter()
                .all(|row| !row.key.display_url().contains("HIDDEN_QUERY_VALUE"))
        );
        assert!(
            cache
                .sync_selected_multi(&roots, selected, &schemas, stamp)
                .is_some()
        );
        if fold_ids {
            assert!(
                cache
                    .rows()
                    .iter()
                    .any(|row| row.key.display_url().contains("/{id}"))
            );
        }
    }
    Ok(())
}

#[test]
fn multi_endpoint_table_and_document_render_without_values() -> TestResult {
    let mut map = UrlMap::new();
    let mut schemas = EndpointSchemas::new();
    for url in [
        "http://a.test:8080/users/101?secret=HIDDEN_QUERY_VALUE",
        "http://b.test/health?secret=HIDDEN_QUERY_VALUE",
    ] {
        let exchange = private_exchange(url)?;
        let node = map.observe_exchange(&exchange).ok_or("missing node")?;
        let bodies = MemoryBodySource::new().with_body(
            exchange.id(),
            BodySide::Request,
            r#"{"secret":"HIDDEN_BODY_VALUE"}"#,
        );
        schemas.record(
            &EndpointKey {
                node,
                method: Method::GET,
            },
            &observe_exchange(&exchange, &bodies),
        );
    }
    let roots = build_view_roots(
        &map,
        &TreeFilter::default(),
        TreeSortField::Name,
        SortDirection::Asc,
    );
    let hosts = BTreeSet::from(["a.test".to_owned(), "b.test".to_owned()]);
    let input = MultiInput {
        graph: map.graph(),
        hosts: &hosts,
        roots: &roots,
        schemas: &schemas,
        stamp: ProjectionStamp {
            generation: 1,
            unfiltered: true,
        },
        shortcuts_allowed: true,
        lang: Language::English,
    };
    let context = egui::Context::default();
    let mut cache = EndpointCache::default();
    let mut table = EndpointTableState::default();
    let mut output = context.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1100.0, 1000.0),
            )),
            ..Default::default()
        },
        |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                let _ = show(ui, &input, &mut cache, &mut table);
            });
        },
    );
    let mut text = Vec::new();
    for clipped in &output.shapes {
        collect_shape_text(&clipped.shape, &mut text);
    }
    output.textures_delta.clear();
    assert!(
        text.iter()
            .any(|item| item.contains("a.test:8080/users/101"))
    );
    assert!(text.iter().any(|item| item.contains("b.test/health")));
    assert!(text.iter().any(|item| item.contains("Parameters")));
    assert!(text.iter().all(|item| !item.contains("HIDDEN_QUERY_VALUE")));
    assert!(
        text.iter()
            .all(|item| !item.contains("HIDDEN_HEADER_VALUE"))
    );
    assert!(text.iter().all(|item| !item.contains("HIDDEN_BODY_VALUE")));
    Ok(())
}

fn collect_shape_text(shape: &egui::Shape, text: &mut Vec<String>) {
    match shape {
        egui::Shape::Text(item) => text.push(item.galley.text().to_owned()),
        egui::Shape::Vec(items) => {
            for item in items {
                collect_shape_text(item, text);
            }
        }
        _ => {}
    }
}
