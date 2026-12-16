use std::error::Error;

use http_inspector_app::analysis::endpoint_schema::{
    BodyAnalysis, BodyObservation, EndpointKey, EndpointSchema, EndpointSchemas,
    ResponseObservation, TypeCounts, ValueKind, ValueShape, observe_exchange,
};
use http_inspector_app::analysis::url_map::{
    SortDirection, TreeFilter, TreeSortField, UrlMap, build_view_roots, find_view_node,
};
use http_inspector_app::exchange::{BodySide, MemoryBodySource};
use http_inspector_app::test_support::{endpoint_doc_exchanges, get_exchanges};

use super::doc::*;
use super::*;
use crate::i18n::Language;

fn fixture() -> Result<(UrlMap, EndpointSchemas), Box<dyn Error>> {
    let mut map = UrlMap::new();
    let mut schemas = EndpointSchemas::new();
    let exchanges = endpoint_doc_exchanges()?;
    for (index, exchange) in exchanges.iter().enumerate() {
        let node = map.observe_exchange(exchange).ok_or("missing node")?;
        let mut bodies = MemoryBodySource::new();
        if index == 0 {
            bodies = bodies.with_body(
                exchange.id(),
                BodySide::Response,
                r#"{"items":[{"gift":true,"note":null}],"next":"c"}"#,
            );
        } else if index == 1 {
            bodies = bodies.with_body(
                exchange.id(),
                BodySide::Response,
                r#"{"items":[{"gift":false}],"next":"d"}"#,
            );
        } else if index == 2 {
            bodies = bodies.with_body(
                exchange.id(),
                BodySide::Response,
                r#"{"error":"bad gateway"}"#,
            );
        }
        schemas.record(
            &EndpointKey {
                node,
                method: exchange.request().method().clone(),
            },
            &observe_exchange(exchange, &bodies),
        );
    }
    Ok((map, schemas))
}

#[test]
fn subtree_counts_and_default_work_with_both_id_projections() -> Result<(), Box<dyn Error>> {
    let (map, schemas) = fixture()?;
    for fold_ids in [false, true] {
        let roots = build_view_roots(
            &map,
            &TreeFilter {
                fold_ids,
                ..TreeFilter::default()
            },
            TreeSortField::Name,
            SortDirection::Asc,
        );
        let root = roots.first().ok_or("missing root")?;
        let api = root.children.first().ok_or("missing api")?;
        let v1 = api.children.first().ok_or("missing v1")?;
        let rows = collect(v1, &schemas);
        assert_eq!(rows.len(), 3);
        let first = rows.first().ok_or("missing first endpoint")?;
        assert_eq!(
            (first.method.as_str(), first.requests, first.errors),
            ("GET", 3, 1)
        );
        assert_eq!(relative_path(&v1.key, &first.key), "/orders");
        assert_eq!(default_selection(&rows), Some(0));
        assert_eq!(rows.iter().map(|row| row.requests).sum::<u64>(), 5);
        let endpoint = find_view_node(&roots, &first.key).ok_or("missing endpoint")?;
        assert_eq!(relative_path(&endpoint.key, &endpoint.key), "/");
        assert_eq!(collect(endpoint, &schemas).len(), 1);
    }
    Ok(())
}

#[test]
fn folded_ids_merge_raw_nodes_and_ties_sort_by_path() -> Result<(), Box<dyn Error>> {
    let mut map = UrlMap::new();
    let mut schemas = EndpointSchemas::new();
    for exchange in get_exchanges(&["/api/v1/users/42", "/api/v1/users/43"])? {
        let node = map.observe_exchange(&exchange).ok_or("missing node")?;
        schemas.record(
            &EndpointKey {
                node,
                method: exchange.request().method().clone(),
            },
            &observe_exchange(&exchange, &MemoryBodySource::new()),
        );
    }
    for (fold_ids, expected_count, expected_path) in [(false, 2, "/42"), (true, 1, "/{id}")] {
        let roots = build_view_roots(
            &map,
            &TreeFilter {
                fold_ids,
                ..TreeFilter::default()
            },
            TreeSortField::Name,
            SortDirection::Asc,
        );
        let users = roots
            .first()
            .and_then(|root| root.children.first())
            .and_then(|api| api.children.first())
            .and_then(|v1| v1.children.first())
            .ok_or("missing users")?;
        let rows = collect(users, &schemas);
        assert_eq!(rows.len(), expected_count);
        let first = rows.first().ok_or("missing endpoint")?;
        assert_eq!(relative_path(&users.key, &first.key), expected_path);
        assert_eq!(first.requests, if fold_ids { 2 } else { 1 });
    }
    assert_eq!(default_selection(&[]), None);
    Ok(())
}

#[test]
fn presence_boundaries_and_status_selection() -> Result<(), Box<dyn Error>> {
    let (map, schemas) = fixture()?;
    let mut counts = TypeCounts::default();
    assert_eq!(presence_label(Language::Korean, 0, 1, &counts), "0/1 선택");
    assert_eq!(presence_label(Language::Korean, 1, 2, &counts), "1/2 선택");
    assert_eq!(presence_label(Language::Korean, 2, 2, &counts), "");
    assert_eq!(presence_label(Language::Korean, 0, 0, &counts), "");
    counts.record(ValueShape::plain(ValueKind::Null));
    counts.record(ValueShape::plain(ValueKind::String));
    assert_eq!(
        presence_label(Language::Korean, 1, 2, &counts),
        "1/2 선택 · null"
    );
    counts.record(ValueShape::plain(ValueKind::Integer));
    assert_eq!(
        presence_label(Language::English, 1, 2, &counts),
        "1/2 optional · null · mixed"
    );
    assert_eq!(
        format_presence(Language::Korean, Presence::Items(3), &[]),
        "3개"
    );
    assert_eq!(
        format_presence(Language::English, Presence::Items(1), &[]),
        "1 item"
    );
    assert_eq!(
        format_presence(Language::English, Presence::Items(3), &[]),
        "3 items"
    );
    let exchange = endpoint_doc_exchanges()?.remove(0);
    let mut lookup = map;
    let node = lookup
        .observe_exchange(&exchange)
        .ok_or("missing GET node")?;
    let (_, schema) = schemas
        .node_endpoints(node)
        .find(|(method, _)| *method == "GET")
        .ok_or("missing GET")?;
    assert_eq!(default_status(schema), Some(200));
    assert_eq!(
        response_statuses(schema)
            .iter()
            .find(|tab| tab.status == 502)
            .map(|tab| tab.is_error),
        Some(true)
    );
    let group = schema
        .responses()
        .iter()
        .find(|(key, _)| key.status == 200)
        .map(|(_, group)| group)
        .ok_or("missing 200 group")?;
    let rows = field_rows(group, 2);
    let note_row = rows
        .iter()
        .find(|row| row.name == "note")
        .ok_or("missing note")?;
    assert_eq!(note_row.presence_label(Language::Korean), "1/2 선택 · null");
    assert!(rows.iter().all(|row| !row.type_text.contains("SECRET")));
    let params = param_rows(
        schema,
        &{
            let roots = build_view_roots(
                &lookup,
                &TreeFilter::default(),
                TreeSortField::Name,
                SortDirection::Asc,
            );
            roots.first().ok_or("missing root")?.key.clone()
        },
        Language::Korean,
    );
    let text = format!("{params:?}");
    assert!(text.contains("page"));
    assert!(!text.contains("SECRET_TRACE"));
    assert!(!text.contains("SECRET_TOKEN"));
    assert!(!text.contains("SECRET_SKU"));
    Ok(())
}

#[test]
fn equal_statuses_choose_lower_and_missing_responses_count_as_errors() -> Result<(), Box<dyn Error>>
{
    let exchange = endpoint_doc_exchanges()?.remove(0);
    let base = observe_exchange(&exchange, &MemoryBodySource::new());
    let mut schema = EndpointSchema::default();
    let mut ok = base.clone();
    ok.response = ResponseObservation::Received {
        status: 200,
        body: BodyObservation {
            content_type: None,
            analysis: BodyAnalysis::Empty,
        },
    };
    schema.record(&ok);
    let mut bad = ok.clone();
    bad.response = ResponseObservation::Received {
        status: 502,
        body: BodyObservation {
            content_type: None,
            analysis: BodyAnalysis::Empty,
        },
    };
    schema.record(&bad);
    assert_eq!(default_status(&schema), Some(200));
    let mut missing = base;
    missing.response = ResponseObservation::Missing;
    schema.record(&missing);
    assert_eq!(schema.metrics().errors(), 2);
    Ok(())
}

#[test]
fn omitted_response_groups_still_count_toward_errors() -> Result<(), Box<dyn Error>> {
    let exchange = endpoint_doc_exchanges()?.remove(0);
    let mut observation = observe_exchange(&exchange, &MemoryBodySource::new());
    let mut schema = EndpointSchema::default();
    for status in 400..433 {
        observation.response = ResponseObservation::Received {
            status,
            body: BodyObservation {
                content_type: None,
                analysis: BodyAnalysis::Empty,
            },
        };
        schema.record(&observation);
    }
    assert!(schema.omitted_groups() > 0);
    assert_eq!(schema.metrics().errors(), 33);
    Ok(())
}

#[test]
fn non_object_root_emits_root_row_and_endpoint_copy_uses_proper_plurals()
-> Result<(), Box<dyn Error>> {
    use crate::i18n::map::{
        OmittedItem, endpoint_evidence, endpoint_omitted_note, endpoint_requests_without_body,
    };

    let exchange = endpoint_doc_exchanges()?.remove(0);
    let bodies = MemoryBodySource::new().with_body(
        exchange.id(),
        BodySide::Response,
        r#"[{"id":1},{"id":2}]"#,
    );
    let mut schema = EndpointSchema::default();
    schema.record(&observe_exchange(&exchange, &bodies));
    let group = schema
        .responses()
        .values()
        .next()
        .ok_or("missing response group")?;
    let rows = field_rows(group, 2);
    let first = rows.first().ok_or("missing root row")?;
    assert_eq!(
        (first.depth, first.name.as_str(), first.type_text.as_str()),
        (0, "$", "array")
    );
    assert!(first.expandable);
    assert!(rows.iter().any(|row| row.name == "[ ]" && row.depth == 1));
    assert!(rows.iter().any(|row| row.name == "id" && row.depth == 2));

    assert_eq!(
        endpoint_evidence(Language::Korean, 2, 2, 0, 0, 1),
        "요청 2 · 본문 샘플 2 · 값은 표시하지 않음"
    );
    assert_eq!(
        endpoint_evidence(Language::Korean, 3, 2, 1, 1, 1),
        "요청 3 · 본문 샘플 2 · 값은 표시하지 않음 · 제외 1 · 응답 없음 1"
    );
    assert_eq!(
        endpoint_evidence(Language::English, 1, 1, 0, 0, 1),
        "1 request · 1 body sample · values hidden"
    );
    assert_eq!(
        endpoint_evidence(Language::English, 2, 0, 1, 2, 1),
        "2 requests · 0 body samples · values hidden · 1 excluded · 2 without response"
    );
    assert_eq!(
        endpoint_requests_without_body(Language::English, 1),
        "1 request without a body"
    );
    assert_eq!(
        endpoint_requests_without_body(Language::English, 2),
        "2 requests without a body"
    );
    assert_eq!(
        endpoint_omitted_note(Language::English, 1, OmittedItem::Query),
        "1 more query parameter not kept (limit reached)"
    );
    assert_eq!(
        endpoint_omitted_note(Language::English, 3, OmittedItem::Header),
        "3 more headers not kept (limit reached)"
    );
    Ok(())
}

#[test]
fn endpoint_list_filters_by_visible_method_and_url_but_never_by_values()
-> Result<(), Box<dyn Error>> {
    let (map, schemas) = fixture()?;
    let roots = build_view_roots(
        &map,
        &TreeFilter::default(),
        TreeSortField::Name,
        SortDirection::Asc,
    );
    let rows = collect_roots(&roots, &schemas);
    let mut filter = EndpointFilter {
        query: " PoSt  /API/v1  CaRt ".into(),
        ..Default::default()
    };
    let first = filter.indices(&rows);
    assert_eq!(first.len(), 1);
    assert_eq!(
        first
            .first()
            .and_then(|&i| rows.get(i))
            .map(|r| r.method.as_str()),
        Some("POST")
    );
    filter.query = "SECRET".into();
    assert_eq!(filter.indices(&rows), [] as [usize; 0]);
    filter.query.clear();
    filter.errors_only = true;
    assert_eq!(filter.indices(&rows), [0]);
    Ok(())
}

#[test]
fn sort_compares_ratios_and_missing_times_stay_last() -> Result<(), Box<dyn Error>> {
    let (map, schemas) = fixture()?;
    let roots = build_view_roots(
        &map,
        &TreeFilter::default(),
        TreeSortField::Name,
        SortDirection::Asc,
    );
    let rows = collect_roots(&roots, &schemas);
    let make = |requests, errors, millis: Option<u64>| -> Result<_, &'static str> {
        let mut row = rows.first().ok_or("missing endpoint")?.clone();
        row.requests = requests;
        row.errors = errors;
        row.average = millis.map(Duration::from_millis);
        Ok(row)
    };
    let rows = [
        make(200, 11, Some(90))?,
        make(20, 5, None)?,
        make(2, 2, Some(12))?,
    ];
    let mut filter = EndpointFilter::default();
    filter.sort_by(EndpointOrder::ErrorRate);
    assert_eq!(filter.indices(&rows), [2, 1, 0]);
    filter.sort_by(EndpointOrder::Errors);
    assert_eq!(filter.indices(&rows), [0, 1, 2]);
    filter.sort_by(EndpointOrder::Average);
    assert_eq!(filter.indices(&rows), [0, 2, 1]);
    filter.sort_by(EndpointOrder::Average);
    assert_eq!(filter.indices(&rows), [2, 0, 1]);
    assert_eq!(error_rate(0, 0), "—");
    assert_eq!(error_rate(0, 10), "0%");
    assert_eq!(error_rate(1, 3), "33.3%");
    assert_eq!(error_rate(1, 10_000), "<0.1%");
    assert_eq!(error_rate(9_999, 10_000), ">99.9%");
    assert_eq!(error_rate(u64::MAX, u64::MAX), "100%");
    Ok(())
}
