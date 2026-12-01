//! Map view tests: endpoint structure, panes, and that query values
//! never reach the screen.

use super::support::{
    DrawnText, assert_no_text_overlap, capture_sample_exchanges, press_key, render_settled,
    run_app_frame, test_app, text_top,
};
use crate::ui::app::{InspectorApp, Layout, MainView};
use eframe::egui;
use http_inspector_analysis::pipeline::AnalysisPipeline;
use http_inspector_analysis::url_map::UrlMap;
use http_inspector_core::recording::PreviewBodies;
use http_inspector_exchange::Exchange;
use std::sync::Arc;
use std::time::Duration;
use tokio::time::timeout;

pub(super) fn seed_synthetic_map_data(map: &mut UrlMap) -> Result<(), Box<dyn std::error::Error>> {
    let synthetic_urls = [
        (
            "https://app.example.test/dashboard?session=SECRET_UI_TOKEN_1",
            None,
            None,
            None,
        ),
        (
            "https://api.example.test/v1/users/101/orders?auth=SECRET_UI_TOKEN_2&page=1",
            Some("https://app.example.test/dashboard?sid=SECRET_UI_REF"),
            Some("https://app.example.test"),
            None,
        ),
        (
            "https://api.example.test/v1/users/202/orders?auth=SECRET_UI_TOKEN_3&page=2",
            Some("https://app.example.test/dashboard?sid=SECRET_UI_REF"),
            Some("https://app.example.test"),
            Some("https://auth.example.test/login?next=SECRET_UI_LOC"),
        ),
        (
            "https://cdn.tracker.net/sdk.js?api_key=SECRET_UI_TOKEN_4",
            Some("https://app.example.test/dashboard"),
            None,
            None,
        ),
    ];
    let base_time = std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    for (url, referer, origin_hdr, redirect) in synthetic_urls {
        let target = http_inspector_analysis::url::parse_url(url).ok_or("valid synthetic url")?;
        let _ = map.observe(http_inspector_analysis::url_map::ObservedInput {
            target,
            method: http::Method::GET,
            status: http_inspector_analysis::url_map::StatusBucket::S2xx,
            content_type: Some("application/json".to_owned()),
            bytes: 512,
            duration: Some(Duration::from_millis(18)),
            started_at: base_time,
            referer: referer.and_then(http_inspector_analysis::url::parse_url),
            origin_header: origin_hdr.and_then(http_inspector_analysis::url::parse_origin_header),
            redirect_location: redirect.and_then(http_inspector_analysis::url::parse_url),
        });
    }
    Ok(())
}

/// Lists `exchanges` in `app` and maps them together with synthetic
/// cross-site traffic.
fn load_synthetic_map(
    app: &mut InspectorApp,
    exchanges: Vec<Exchange>,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut url_map = UrlMap::new();
    for exchange in exchanges {
        let _ = url_map.observe_exchange(&exchange);
        let _evicted = app.session.service.records_mut().push(exchange);
    }
    let _ = url_map.sync_live();
    seed_synthetic_map_data(&mut url_map)?;
    app.session
        .service
        .set_analysis(AnalysisPipeline::seeded(url_map));
    Ok(())
}

fn assert_no_secrets_painted(drawn: &[DrawnText], label: &str) {
    let secrets = [
        "abcdef0123456789",
        "SECRET_UI_TOKEN_1",
        "SECRET_UI_TOKEN_2",
        "SECRET_UI_TOKEN_3",
        "SECRET_UI_TOKEN_4",
        "SECRET_UI_REF",
        "SECRET_UI_LOC",
    ];
    for item in drawn {
        for secret in secrets {
            assert!(
                !item.text.contains(secret),
                "{label} leaked query value {secret:?} in {:?}",
                item.text
            );
        }
    }
}

#[test]
fn endpoint_filter_marks_unanalyzed_evictions_as_estimates()
-> Result<(), Box<dyn std::error::Error>> {
    use http::Method;
    use http_inspector_analysis::url::{OriginKey, PathSegmentPattern};
    use http_inspector_analysis::url_map::{RequestScope, ViewNodeKey};
    use http_inspector_exchange::ExchangeBuilder;

    let mut app = test_app(egui::Context::default());
    app.session.service = http_inspector_app::session::Session::detached(1);
    let key = ViewNodeKey {
        origin: OriginKey::new("http", "fixture.test", None),
        path: vec![PathSegmentPattern::Literal("api".to_owned())],
    };
    for _ in 0..2 {
        let record = ExchangeBuilder::http(Method::GET, "http://fixture.test/api")?.in_flight()?;
        let _events = app.session.service.push_record(record);
    }

    app.requests.show_map_scope(
        RequestScope::endpoint(key.clone(), Method::GET),
        app.session.records(),
    );
    let drawn = render_settled(&mut app, Layout::WINDOW);
    assert!(
        drawn
            .iter()
            .any(|item| item.text == "(1 retained · ≈0 older removed)")
    );

    app.requests
        .show_map_scope(RequestScope::subtree(key), app.session.records());
    let drawn = render_settled(&mut app, Layout::WINDOW);
    assert!(
        drawn
            .iter()
            .any(|item| item.text == "(1 retained · 1 older removed)")
    );
    Ok(())
}

#[tokio::test]
async fn map_detail_shows_endpoint_structure_without_values()
-> Result<(), Box<dyn std::error::Error>> {
    let exchanges = timeout(Duration::from_secs(5), capture_sample_exchanges()).await??;
    let context = egui::Context::default();
    let mut app = test_app(context.clone());
    let wake_context = context.clone();
    app.session.service.set_analysis(AnalysisPipeline::start(
        Arc::new(PreviewBodies),
        move || {
            wake_context.request_repaint();
        },
    ));
    for exchange in exchanges {
        let _events = app.session.service.push_record(exchange);
    }
    timeout(Duration::from_secs(5), async {
        while app.session.analysis().endpoint_schemas().version() < 3 {
            let _events = app.session.service.poll();
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await?;

    let origin = app
        .session
        .analysis()
        .url_map()
        .origins()
        .keys()
        .next()
        .cloned()
        .ok_or("missing origin")?;
    app.layout.main_view = MainView::Map;
    app.map.panel.sub_view = super::MapSubView::Tree;
    app.map.panel.selected = Some(http_inspector_analysis::url_map::ViewNodeKey {
        origin,
        path: ["api", "v2", "users"]
            .into_iter()
            .map(|segment| {
                http_inspector_analysis::url::PathSegmentPattern::Literal(segment.to_owned())
            })
            .collect(),
    });
    let tall = [Layout::WINDOW[0], 2_000.0];
    for size in [Layout::WINDOW, Layout::MIN_WINDOW, tall] {
        let viewport = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(size[0], size[1]));
        let drawn = render_settled(&mut app, size);
        assert_no_text_overlap(&drawn, viewport, &format!("map-endpoints@{size:?}"));
        assert_no_secrets_painted(&drawn, &format!("map-endpoints@{size:?}"));
        for value in ["Alice", "Bob", "active", "created_at_desc"] {
            assert!(
                drawn.iter().all(|item| !item.text.contains(value)),
                "painted value {value:?}"
            );
        }
    }
    let drawn = render_settled(&mut app, tall);
    let texts: Vec<&str> = drawn.iter().map(|item| item.text.as_str()).collect();
    for expected in ["Endpoints", "GET · 1 request(s)", "OPTIONS · 1 request(s)"] {
        assert!(
            texts.contains(&expected),
            "missing {expected:?} in {texts:?}"
        );
    }
    assert!(
        texts.iter().any(|text| text.starts_with("users: array")),
        "missing users field in {texts:?}"
    );
    Ok(())
}

#[tokio::test]
async fn map_views_avoid_overlap_never_leak_query_values_and_filter_requests()
-> Result<(), Box<dyn std::error::Error>> {
    let exchanges = timeout(Duration::from_secs(5), capture_sample_exchanges()).await??;
    let mut app = test_app(egui::Context::default());
    load_synthetic_map(&mut app, exchanges)?;

    app.layout.main_view = MainView::Map;
    let first_origin = app
        .session
        .analysis()
        .url_map()
        .origins()
        .keys()
        .next()
        .cloned()
        .ok_or("missing origin")?;
    app.map.panel.selected = Some(http_inspector_analysis::url_map::ViewNodeKey {
        origin: first_origin,
        path: Vec::new(),
    });

    for size in [Layout::WINDOW, Layout::MIN_WINDOW] {
        let viewport = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(size[0], size[1]));
        for (sub, tag) in [
            (super::MapSubView::Tree, "map-tree"),
            (super::MapSubView::Graph, "map-graph"),
        ] {
            app.map.panel.sub_view = sub;
            let drawn = render_settled(&mut app, size);
            assert!(!drawn.is_empty());
            assert_no_text_overlap(&drawn, viewport, &format!("{tag}@{size:?}"));
            assert_no_secrets_painted(&drawn, &format!("{tag}@{size:?}"));
        }
    }

    app.map.panel.sub_view = super::MapSubView::Tree;
    let mut time = 0.0;
    let _ = run_app_frame(&mut app, Layout::WINDOW, time, Vec::new());
    press_key(&mut app, Layout::WINDOW, &mut time, egui::Key::ArrowDown);
    assert!(app.map.panel.selected.is_some());
    press_key(&mut app, Layout::WINDOW, &mut time, egui::Key::ArrowRight);
    let _ = run_app_frame(&mut app, Layout::WINDOW, time + 0.05, Vec::new());

    let local_origin = app
        .session
        .analysis()
        .url_map()
        .origins()
        .keys()
        .find(|origin| origin.host() == "127.0.0.1")
        .cloned()
        .ok_or("missing local origin")?;
    let users_key = http_inspector_analysis::url_map::ViewNodeKey {
        origin: local_origin,
        path: vec![
            http_inspector_analysis::url::PathSegmentPattern::Literal("api".to_owned()),
            http_inspector_analysis::url::PathSegmentPattern::Literal("v2".to_owned()),
            http_inspector_analysis::url::PathSegmentPattern::Literal("users".to_owned()),
        ],
    };
    app.handle_map_action(
        &app.context.clone(),
        super::MapAction::ShowInRequests(http_inspector_analysis::url_map::RequestScope::subtree(
            users_key,
        )),
    );
    assert_eq!(app.layout.main_view, MainView::Requests);
    assert_eq!(app.filtered_records().len(), 2);

    let min_viewport = egui::Rect::from_min_size(
        egui::Pos2::ZERO,
        egui::vec2(Layout::MIN_WINDOW[0], Layout::MIN_WINDOW[1]),
    );
    let filtered_drawn = render_settled(&mut app, Layout::MIN_WINDOW);
    assert_no_text_overlap(&filtered_drawn, min_viewport, "requests-map-filter@640x420");
    assert!(
        filtered_drawn
            .iter()
            .any(|item| item.text.contains("Map filter:"))
    );

    app.clear_session();
    assert_eq!(app.session.records().len(), 0);
    assert_eq!(app.session.analysis().url_map().node_count(), 0);
    assert!(app.requests.map_path_filter.is_none());
    Ok(())
}

#[tokio::test]
async fn map_panes_have_headers_and_tree_rows() -> Result<(), Box<dyn std::error::Error>> {
    let exchanges = timeout(Duration::from_secs(5), capture_sample_exchanges()).await??;
    let mut app = test_app(egui::Context::default());
    load_synthetic_map(&mut app, exchanges)?;
    app.layout.main_view = MainView::Map;
    app.map.panel.sub_view = super::MapSubView::Tree;
    let drawn = render_settled(&mut app, Layout::WINDOW);
    let tree = text_top(&drawn, "Tree")?;
    let graph = text_top(&drawn, "Graph")?;
    assert!(
        (tree - graph).abs() < 2.0,
        "Tree and Graph share the header"
    );
    assert!(
        tree < Layout::TOOLBAR_HEIGHT + Layout::PANE_HEADER_HEIGHT,
        "the tabs sit in the pane header under the toolbar"
    );
    text_top(&drawn, "No node selected")?;
    // Origin rows are tree rows: consecutive roots after a collapsed one are
    // one tree row apart.
    let mut roots: Vec<f32> = drawn
        .iter()
        .filter(|item| item.text.starts_with("http://") || item.text.starts_with("https://"))
        .map(|item| item.rect.top())
        .collect();
    roots.sort_by(f32::total_cmp);
    assert_ne!(roots, Vec::<f32>::new());
    for pair in roots.windows(2) {
        if let [a, b] = pair {
            let gap = b - a;
            let rows = (gap / Layout::TREE_ROW_HEIGHT).round();
            assert!(
                rows.mul_add(-Layout::TREE_ROW_HEIGHT, gap).abs() < 1.0,
                "roots {a} and {b} are not on the {} grid",
                Layout::TREE_ROW_HEIGHT
            );
        }
    }

    app.map.panel.sub_view = super::MapSubView::Graph;
    let drawn = render_settled(&mut app, Layout::WINDOW);
    for label in ["Legend", "Edges ▼", "Relayout", "Export ▼"] {
        text_top(&drawn, label)?;
    }
    Ok(())
}
