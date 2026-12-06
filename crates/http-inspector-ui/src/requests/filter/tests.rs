use std::io::Write as _;

use http::header::{CONTENT_ENCODING, CONTENT_TYPE};
use http::{HeaderValue, Method, StatusCode};
use http_inspector_app::analysis::search::{MatchOptions, SearchScope};
use http_inspector_app::exchange::BodyLifecycle;
use http_inspector_app::exchange::{ExchangeBuilder, ResponseFixture};

use super::*;

#[test]
fn endpoint_evictions_are_marked_as_estimates_even_at_zero() {
    assert_eq!(
        map_retention_label(5, 0, true, Language::English),
        "(5 retained · ≈0 older removed)"
    );
    assert_eq!(
        map_retention_label(5, 2, true, Language::English),
        "(5 retained · ≈2 older removed)"
    );
    assert_eq!(
        map_retention_label(5, 2, false, Language::English),
        "(5 retained · 2 older removed)"
    );
    assert_eq!(
        map_retention_label(5, 0, false, Language::English),
        "(5 matching)"
    );
    assert_eq!(
        map_retention_label(5, 0, false, Language::Korean),
        "(5건 일치)"
    );
}

#[test]
fn empty_list_explains_the_next_step() {
    let address = std::net::SocketAddr::from(([127, 0, 0, 1], 18080));
    assert!(
        empty_list_text(0, Some(address), Language::English).contains("http://127.0.0.1:18080")
    );
    assert!(empty_list_text(0, None, Language::English).contains("stopped"));
    assert!(empty_list_text(3, Some(address), Language::English).contains("match the filter"));
    assert!(empty_list_text(0, Some(address), Language::Korean).contains("http://127.0.0.1:18080"));
    assert!(empty_list_text(0, None, Language::Korean).contains("중지됨"));
}

#[test]
fn request_search_filters_decoded_bodies() -> Result<(), Box<dyn std::error::Error>> {
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(br#"{"error":"Quota Exceeded"}"#)?;
    let gzip = encoder.finish()?;

    let record = ExchangeBuilder::http(Method::POST, "http://api.example.test/submit")?
        .header(
            CONTENT_TYPE,
            HeaderValue::from_static("application/x-www-form-urlencoded"),
        )
        .request_body("orderId=REQ-123", BodyLifecycle::Complete)
        .respond(
            ResponseFixture::new(StatusCode::TOO_MANY_REQUESTS)
                .header(CONTENT_TYPE, HeaderValue::from_static("application/json"))
                .header(CONTENT_ENCODING, HeaderValue::from_static("gzip"))
                .body(gzip, BodyLifecycle::Complete),
        )?;

    let mut records = RecordList::new(4);
    let id = record.id();
    let _evicted = records.push(record);
    let context = egui::Context::default();
    let mut search = RequestSearch::new(&context);
    let options = MatchOptions::default();
    search.search_now(("quota", SearchScope::All, options), &records, &context);
    assert!(search.shows(id));
    search.search_now(
        ("quota exceeded!", SearchScope::All, options),
        &records,
        &context,
    );
    assert!(!search.shows(id));
    search.search_now(("", SearchScope::All, options), &records, &context);
    assert!(search.shows(id));
    Ok(())
}

#[test]
fn request_search_counts_partially_searched_previews() -> Result<(), Box<dyn std::error::Error>> {
    let body = format!(
        "{}tail-word",
        "a".repeat(http_inspector_app::exchange::capture::BODY_PREVIEW_BYTES + 100)
    );
    let record = ExchangeBuilder::http(Method::GET, "http://api.example.test/large")?.respond(
        ResponseFixture::new(StatusCode::OK)
            .header(CONTENT_TYPE, HeaderValue::from_static("text/plain"))
            .body(body, BodyLifecycle::Complete),
    )?;

    let mut records = RecordList::new(4);
    let id = record.id();
    let _evicted = records.push(record);
    let context = egui::Context::default();
    let mut search = RequestSearch::new(&context);
    search.search_now(
        ("tail-word", SearchScope::All, MatchOptions::default()),
        &records,
        &context,
    );
    assert!(!search.shows(id));
    assert_eq!(search.partially_searched(), 1);
    Ok(())
}

#[test]
fn empty_list_copy_requires_running_proxy_and_no_captured_records() {
    let address = SocketAddr::from(([127, 0, 0, 1], 18080));
    assert_eq!(empty_list_copy_address(0, Some(address)), Some(address));
    assert_eq!(empty_list_copy_address(1, Some(address)), None);
    assert_eq!(empty_list_copy_address(0, None), None);
    assert_eq!(empty_list_copy_address(3, Some(address)), None);
}

#[test]
fn empty_list_coverage_notice_requires_captured_records_and_coverage() {
    let coverage = SearchCoverage {
        partial: 2,
        binary: 1,
        undecodable: 0,
    };
    assert_eq!(
        empty_list_coverage_notice(0, Some(coverage), Language::English),
        None
    );
    assert_eq!(empty_list_coverage_notice(3, None, Language::English), None);
    assert_eq!(
        empty_list_coverage_notice(3, Some(SearchCoverage::default()), Language::English),
        None
    );
    assert_eq!(
        empty_list_coverage_notice(3, Some(coverage), Language::English).as_deref(),
        Some("2 bodies were searched only in their first 8 KiB, 1 binary body was skipped.")
    );
    assert_eq!(
        empty_list_coverage_notice(3, Some(coverage), Language::Korean).as_deref(),
        Some("본문 2건은 앞 8 KiB만, 바이너리 1건은 건너뛰고 검색했습니다.")
    );
}
