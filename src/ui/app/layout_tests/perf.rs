//! Manual performance measurements at scale (ignored by default).

use super::support::{render_settled, run_app_frame, test_app};
use crate::ui::app::{InspectorApp, Layout, MAX_RECORDS, MainView};
use eframe::egui;
use http_inspector_analysis::pipeline::AnalysisPipeline;
use http_inspector_analysis::url_map::UrlMap;
use http_inspector_core::interception::{ProxyConfig, ProxyHandle};
use http_inspector_exchange::Exchange;
use std::time::Duration;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};

fn seed_scale_workload(map: &mut UrlMap, count: usize) -> Duration {
    use http_inspector_analysis::url::{parse_origin_header, parse_url};
    use http_inspector_analysis::url_map::{ObservedInput, StatusBucket};
    use std::time::{Instant, SystemTime};

    let hosts = [
        "app.example.com",
        "api.example.com",
        "auth.example.com",
        "static.example.com",
        "cdn.tracker.net",
        "metrics.analytics.io",
        "payments.partner.org",
        "media.storage.net",
    ];
    let resources = ["users", "orders", "items", "events", "sessions", "comments"];
    let base_time = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let start = Instant::now();
    for i in 0..count {
        let host = hosts
            .get(i % hosts.len())
            .copied()
            .unwrap_or("app.example.com");
        let resource = resources
            .get((i / 7) % resources.len())
            .copied()
            .unwrap_or("items");
        let sub_id = i;
        let url_str = match i % 4 {
            0 => format!("https://{host}/api/v1/{resource}/{sub_id}?page={}", i % 10),
            1 => format!("https://{host}/api/v1/{resource}/{sub_id}/details"),
            2 => format!("https://{host}/assets/chunk-{sub_id:04}.js"),
            _ => format!("https://{host}/pages/section-{}/view-{}", i % 80, i % 120),
        };
        let Some(target) = parse_url(&url_str) else {
            continue;
        };
        let _ = map.observe(ObservedInput {
            target,
            method: http::Method::GET,
            status: StatusBucket::S2xx,
            content_type: Some("application/json".to_owned()),
            bytes: 512,
            duration: Some(Duration::from_millis(20)),
            started_at: base_time + Duration::from_millis(u64::try_from(i).unwrap_or(0)),
            referer: (i % 3 == 0)
                .then(|| parse_url("https://app.example.com/dashboard"))
                .flatten(),
            origin_header: (i % 5 == 0)
                .then(|| parse_origin_header("https://app.example.com"))
                .flatten(),
            redirect_location: (i % 17 == 0)
                .then(|| parse_url("https://auth.example.com/login"))
                .flatten(),
        });
    }
    start.elapsed()
}

fn measure_frames(app: &mut InspectorApp, time: &mut f64, frames: usize) -> Vec<Duration> {
    let mut samples = Vec::with_capacity(frames);
    for _ in 0..frames {
        *time += 0.016;
        let start = std::time::Instant::now();
        let _ = run_app_frame(app, Layout::WINDOW, *time, Vec::new());
        samples.push(start.elapsed());
    }
    samples.sort();
    samples
}

async fn capture_bulk_exchanges(
    count: usize,
) -> Result<(Vec<Exchange>, http_inspector_analysis::url::OriginKey), Box<dyn std::error::Error>> {
    let upstream = TcpListener::bind("127.0.0.1:0").await?;
    let address = upstream.local_addr()?;
    let server_task = tokio::spawn(async move {
        let Ok((mut socket, _)) = upstream.accept().await else {
            return;
        };
        let body = b"{\"ok\":true}";
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n",
            body.len()
        );
        let mut head = Vec::with_capacity(512);
        let mut byte = [0; 1];
        for _ in 0..count {
            head.clear();
            while !head.ends_with(b"\r\n\r\n") {
                if socket.read_exact(&mut byte).await.is_err() {
                    return;
                }
                head.extend_from_slice(&byte);
            }
            if socket.write_all(response.as_bytes()).await.is_err()
                || socket.write_all(body).await.is_err()
            {
                return;
            }
        }
    });

    let mut proxy = ProxyHandle::start(ProxyConfig::loopback(0))?;
    let mut client = TcpStream::connect(proxy.local_addr()).await?;
    let mut captured = Vec::with_capacity(count);
    let mut resp_buf = Vec::with_capacity(256);
    let mut byte = [0; 1];
    for i in 0..count {
        let req = format!(
            "GET http://{address}/api/v1/users/{i}/orders?page={} HTTP/1.1\r\nHost: {address}\r\nConnection: keep-alive\r\n\r\n",
            i % 10
        );
        client.write_all(req.as_bytes()).await?;
        resp_buf.clear();
        while !resp_buf.ends_with(b"\r\n\r\n") {
            client.read_exact(&mut byte).await?;
            resp_buf.extend_from_slice(&byte);
        }
        let mut body_sink = [0; 11];
        client.read_exact(&mut body_sink).await?;
        if let Some(record) = proxy.receive().await {
            captured.push(record);
        }
    }
    drop(client);
    let _ = server_task.await;
    proxy.stop()?;
    let origin =
        http_inspector_analysis::url::OriginKey::new("http", "127.0.0.1", Some(address.port()));
    Ok((captured, origin))
}

#[tokio::test]
#[ignore = "manual performance measurement; run in release mode with --ignored --nocapture"]
#[allow(clippy::print_stderr, reason = "manual performance measurement output")]
async fn measure_map_ui_frame_time_at_scale() -> Result<(), Box<dyn std::error::Error>> {
    let mut app = test_app(egui::Context::default());
    let (exchanges, local_origin) = capture_bulk_exchanges(MAX_RECORDS).await?;
    let mut url_map = UrlMap::new();
    for record in exchanges {
        let _ = url_map.observe_exchange(&record);
        let _evicted = app.session.service.records_mut().push(record);
    }
    let _ = url_map.sync_live();
    let insert_elapsed = seed_scale_workload(&mut url_map, 3_000);
    app.session
        .service
        .set_analysis(AnalysisPipeline::seeded(url_map));
    let node_count = app.session.analysis().url_map().node_count();
    let retained_count = app.session.records().len();

    let selected_key = http_inspector_analysis::url_map::ViewNodeKey {
        origin: local_origin,
        path: Vec::new(),
    };
    app.layout.main_view = MainView::Map;
    app.map.panel.sub_view = super::MapSubView::Tree;
    app.map.panel.selected = Some(selected_key.clone());

    let mut time = 0.0;
    let tree_cold = measure_frames(&mut app, &mut time, 1);
    let tree_frames = measure_frames(&mut app, &mut time, 60);

    app.map.panel.sub_view = super::MapSubView::Graph;
    let graph_frames = measure_frames(&mut app, &mut time, 60);

    app.handle_map_action(
        &app.context.clone(),
        super::MapAction::ShowInRequests(http_inspector_analysis::url_map::RequestScope::subtree(
            selected_key,
        )),
    );
    let req_cold = measure_frames(&mut app, &mut time, 1);
    let req_frames = measure_frames(&mut app, &mut time, 60);

    let ms = |d: Option<&Duration>| d.map_or(0.0, |dur| dur.as_secs_f64() * 1_000.0);
    eprintln!(
        "URL map realistic scale measurement ({retained_count} retained records + 3,000 synthetic = 5,000 requests, {node_count} nodes):\n  \
         insert_3000_synth={:.2}ms ({:.2}us/req)\n  \
         tree_selected_cold={:.3}ms | steady p50={:.3}ms p95={:.3}ms max={:.3}ms\n  \
         graph_steady p50={:.3}ms p95={:.3}ms max={:.3}ms\n  \
         requests_map_filter_cold={:.3}ms | steady p50={:.3}ms p95={:.3}ms max={:.3}ms",
        insert_elapsed.as_secs_f64() * 1_000.0,
        insert_elapsed.as_secs_f64() * 1_000_000.0 / 3_000.0,
        ms(tree_cold.first()),
        ms(tree_frames.get(30)),
        ms(tree_frames.get(57)),
        ms(tree_frames.last()),
        ms(graph_frames.get(30)),
        ms(graph_frames.get(57)),
        ms(graph_frames.last()),
        ms(req_cold.first()),
        ms(req_frames.get(30)),
        ms(req_frames.get(57)),
        ms(req_frames.last()),
    );
    Ok(())
}

#[test]
#[ignore = "manual performance measurement; run in release mode with --ignored --nocapture"]
#[allow(clippy::print_stderr, reason = "manual performance measurement output")]
fn measure_structured_filter_at_scale() -> Result<(), Box<dyn std::error::Error>> {
    use http::header::{CONTENT_TYPE, HeaderValue};
    use http::{Method, StatusCode};
    use http_inspector_analysis::search::{MatchOptions, SearchScope};
    use http_inspector_exchange::{ExchangeBuilder, ResponseFixture};
    use std::hint::black_box;
    use std::time::Instant;

    let mut app = test_app(egui::Context::default());
    for id in 0..MAX_RECORDS {
        let method = if id % 4 == 0 {
            Method::GET
        } else {
            Method::POST
        };
        let status = if id % 2 == 0 {
            StatusCode::OK
        } else {
            StatusCode::NOT_FOUND
        };
        let route = if id % 4 == 3 {
            "static/users"
        } else {
            "api/users"
        };
        let record =
            ExchangeBuilder::http(method, format!("http://api.example.test/{route}/{id}"))?
                .respond(
                    ResponseFixture::new(status)
                        .header(CONTENT_TYPE, HeaderValue::from_static("application/json")),
                )?;
        let _evicted = app.session.service.records_mut().push(record);
    }
    let context = app.context.clone();
    app.requests.search.search_now(
        (
            "method:POST url:/users status:4xx -path:/static/ res-header:content-type=json",
            SearchScope::All,
            MatchOptions::default(),
        ),
        app.session.records(),
        &context,
    );
    let expected = MAX_RECORDS / 4;
    assert_eq!(app.session.records().len(), MAX_RECORDS);
    assert_eq!(app.filtered_records().len(), expected);
    let mut filter = Vec::new();
    for _ in 0..60 {
        let start = Instant::now();
        let rows = black_box(app.filtered_records());
        filter.push(start.elapsed());
        assert_eq!(rows.len(), expected);
    }
    filter.sort_unstable();

    let expected_count = format!("{expected} of {MAX_RECORDS} requests");
    assert!(
        render_settled(&mut app, Layout::WINDOW)
            .iter()
            .any(|item| item.text == expected_count)
    );
    let frame = measure_frames(&mut app, &mut 0.0, 60);
    for (label, samples) in [("filter", filter), ("egui frame", frame)] {
        let ms = |duration: Option<&Duration>| {
            duration.map_or(f64::NAN, |duration| duration.as_secs_f64() * 1_000.0)
        };
        eprintln!(
            "{label}: 60 samples, min={:.3} ms median={:.3} ms p95={:.3} ms max={:.3} ms",
            ms(samples.first()),
            ms(samples.get(30)),
            ms(samples.get(57)),
            ms(samples.last())
        );
        assert!(
            samples
                .get(30)
                .is_some_and(|time| *time < Duration::from_millis(16))
        );
    }
    Ok(())
}
