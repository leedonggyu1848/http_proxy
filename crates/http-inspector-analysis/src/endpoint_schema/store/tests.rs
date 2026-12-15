use std::error::Error;
use std::fmt::Write as _;

use http::header::CONTENT_TYPE;
use http::{HeaderValue, StatusCode};
use http_inspector_exchange::{
    BodyLifecycle, BodySide, ExchangeBuilder, MemoryBodySource, ResponseFixture,
};

use super::*;
use crate::endpoint_schema::observe_exchange;
use crate::url_map::UrlMap;

#[test]
fn endpoint_cap_does_not_create_empty_node_entries() -> Result<(), Box<dyn Error>> {
    let mut map = UrlMap::new();
    let mut schemas = EndpointSchemas::new();
    let bodies = MemoryBodySource::new();
    let first = ExchangeBuilder::http(Method::GET, "http://fixture.test/0")?
        .respond(ResponseFixture::new(StatusCode::NO_CONTENT))?;
    let observation = observe_exchange(&first, &bodies);

    for index in 0..MAX_ENDPOINTS {
        let exchange = ExchangeBuilder::http(Method::GET, format!("http://fixture.test/{index}"))?
            .respond(ResponseFixture::new(StatusCode::NO_CONTENT))?;
        let node = map
            .observe_exchange(&exchange)
            .ok_or("missing URL map node")?;
        schemas.record(
            &EndpointKey {
                node,
                method: Method::GET,
            },
            &observation,
        );
    }

    let omitted = ExchangeBuilder::http(Method::GET, "http://fixture.test/overflow")?
        .respond(ResponseFixture::new(StatusCode::NO_CONTENT))?;
    let omitted_node = map
        .observe_exchange(&omitted)
        .ok_or("missing URL map node")?;
    schemas.record(
        &EndpointKey {
            node: omitted_node,
            method: Method::GET,
        },
        &observation,
    );
    assert!(!schemas.by_node.contains_key(&omitted_node));
    assert_eq!(schemas.by_node.len(), MAX_ENDPOINTS);

    let first_node = map.observe_exchange(&first).ok_or("missing URL map node")?;
    schemas.record(
        &EndpointKey {
            node: first_node,
            method: Method::POST,
        },
        &observation,
    );
    schemas.record(
        &EndpointKey {
            node: first_node,
            method: Method::GET,
        },
        &observation,
    );
    assert_eq!(schemas.omitted_endpoints(), 2);
    assert_eq!(schemas.request_count(&[first_node], &Method::GET), 2);
    assert_eq!(schemas.request_count(&[first_node], &Method::POST), 0);
    Ok(())
}

#[test]
fn node_endpoints_borrows_recorded_methods() -> Result<(), Box<dyn Error>> {
    let mut map = UrlMap::new();
    let exchange = ExchangeBuilder::http(Method::GET, "http://fixture.test/a")?
        .respond(ResponseFixture::new(StatusCode::OK))?;
    let node = map.observe_exchange(&exchange).ok_or("missing node")?;
    let mut schemas = EndpointSchemas::new();
    schemas.record(
        &EndpointKey {
            node,
            method: Method::GET,
        },
        &observe_exchange(&exchange, &MemoryBodySource::new()),
    );
    assert_eq!(
        schemas
            .node_endpoints(node)
            .map(|(method, schema)| (method, schema.requests()))
            .collect::<Vec<_>>(),
        [("GET", 1)]
    );
    let other = ExchangeBuilder::http(Method::GET, "http://fixture.test/b")?
        .respond(ResponseFixture::new(StatusCode::OK))?;
    let other_node = map.observe_exchange(&other).ok_or("missing other node")?;
    assert_eq!(schemas.node_endpoints(other_node).count(), 0);
    Ok(())
}

fn record_json_post(
    map: &mut UrlMap,
    schemas: &mut EndpointSchemas,
    url: &str,
    body: &str,
) -> Result<(NodeId, RecordId), Box<dyn Error>> {
    let exchange = ExchangeBuilder::http(Method::POST, url)?
        .header(CONTENT_TYPE, HeaderValue::from_static("application/json"))
        .request_body(body.to_owned(), BodyLifecycle::Complete)
        .respond(ResponseFixture::new(StatusCode::OK))?;
    let bodies = MemoryBodySource::new().with_body(exchange.id(), BodySide::Request, body);
    let node = map.observe_exchange(&exchange).ok_or("missing node")?;
    let key = EndpointKey {
        node,
        method: Method::POST,
    };
    schemas.record_retained(exchange.id(), &key, observe_exchange(&exchange, &bodies));
    Ok((node, exchange.id()))
}

fn post_entry(schemas: &EndpointSchemas, node: NodeId) -> Result<&EndpointEntry, Box<dyn Error>> {
    schemas
        .by_node
        .get(&node)
        .and_then(|methods| methods.get("POST"))
        .ok_or_else(|| "missing POST entry".into())
}

#[test]
fn lazy_history_eviction_and_batch_removal_preserve_history() -> Result<(), Box<dyn Error>> {
    let mut map = UrlMap::new();
    let mut schemas = EndpointSchemas::new();
    let mut records = Vec::new();
    let mut node = None;
    for index in 0..5_u32 {
        let (placed, id) = record_json_post(
            &mut map,
            &mut schemas,
            "http://api.test/batch",
            &format!(r#"{{"f{index}":1}}"#),
        )?;
        node = Some(placed);
        records.push(id);
    }
    let node = node.ok_or("missing node")?;

    // Pure retained endpoint does not duplicate schema into `historical`.
    assert!(post_entry(&schemas, node)?.historical.is_none());
    assert_eq!(post_entry(&schemas, node)?.retained.len(), 5);

    // Evicting one record lazily creates `historical` and removes it in O(1).
    let evicted_id = *records.first().ok_or("missing r0")?;
    schemas.evict_record(evicted_id);
    assert!(post_entry(&schemas, node)?.historical.is_some());
    assert_eq!(post_entry(&schemas, node)?.retained.len(), 4);

    // Batch-removing three retained records bumps version once and preserves f0 + f4.
    let version_before = schemas.version();
    let batch: HashSet<RecordId> = records
        .get(1..4)
        .ok_or("missing batch slice")?
        .iter()
        .copied()
        .collect();
    assert!(schemas.remove_records(&batch));
    assert_eq!(schemas.version(), version_before + 1);
    assert_eq!(schemas.request_count(&[node], &Method::POST), 2);
    let merged = schemas.merged(&[node]);
    let (_, schema) = merged.first().ok_or("missing surviving schema")?;
    let fields = schema
        .request_bodies()
        .get("application/json")
        .ok_or("missing json body")?
        .fields()
        .fields();
    assert!(fields.contains_key("f0"));
    assert!(fields.contains_key("f4"));
    for dropped in ["f1", "f2", "f3"] {
        assert!(!fields.contains_key(dropped));
    }

    // Removing the last retained record drops `historical` and keeps pure-history `aggregate`.
    let last_id = *records.get(4).ok_or("missing r4")?;
    assert!(schemas.remove_records(&HashSet::from([last_id])));
    let entry = post_entry(&schemas, node)?;
    assert!(entry.historical.is_none());
    assert!(entry.retained.is_empty());
    assert_eq!(entry.aggregate.requests(), 1);
    Ok(())
}

#[test]
fn retained_after_full_eviction_splits_and_drops_history_cleanly() -> Result<(), Box<dyn Error>> {
    let mut map = UrlMap::new();
    let mut schemas = EndpointSchemas::new();
    let (node, first) = record_json_post(
        &mut map,
        &mut schemas,
        "http://api.test/history",
        r#"{"old":1}"#,
    )?;
    schemas.evict_record(first);
    assert!(post_entry(&schemas, node)?.historical.is_none());
    assert_eq!(schemas.request_count(&[node], &Method::POST), 1);

    let (_, second) = record_json_post(
        &mut map,
        &mut schemas,
        "http://api.test/history",
        r#"{"new":2}"#,
    )?;
    assert!(post_entry(&schemas, node)?.historical.is_some());
    assert_eq!(schemas.request_count(&[node], &Method::POST), 2);

    assert!(schemas.remove_records(&HashSet::from([second])));
    assert!(post_entry(&schemas, node)?.historical.is_none());
    assert_eq!(schemas.request_count(&[node], &Method::POST), 1);
    Ok(())
}

fn json_object_with_fields(prefix: &str, count: usize) -> String {
    let mut body = String::from("{");
    for index in 0..count {
        if index > 0 {
            body.push(',');
        }
        let _ = write!(body, r#""{prefix}_{index:03}":1"#);
    }
    body.push('}');
    body
}

fn multipart_with_parts(prefix: &str, count: usize) -> String {
    let mut body = String::new();
    for index in 0..count {
        let _ = write!(
            body,
            "--b\r\nContent-Disposition: form-data; name=\"{prefix}_{index:02}\"\r\n\r\nv\r\n"
        );
    }
    body.push_str("--b--\r\n");
    body
}

fn make_post_observation(
    url: &str,
    content_type: &'static str,
    body: String,
) -> Result<(http_inspector_exchange::Exchange, EndpointObservation), Box<dyn Error>> {
    let exchange = ExchangeBuilder::http(Method::POST, url)?
        .header(CONTENT_TYPE, HeaderValue::from_static(content_type))
        .request_body(body.clone(), BodyLifecycle::Complete)
        .respond(ResponseFixture::new(StatusCode::OK))?;
    let bodies = MemoryBodySource::new().with_body(exchange.id(), BodySide::Request, body);
    let observation = observe_exchange(&exchange, &bodies);
    Ok((exchange, observation))
}

#[test]
fn capped_field_deletion_preserves_original_ingestion_order_over_record_id_order()
-> Result<(), Box<dyn Error>> {
    // `slow` is created first (lowest RecordId) but settles after `first` and `middle`.
    let (slow_ex, slow_obs) = make_post_observation(
        "http://api.test/capped-fields",
        "application/json",
        json_object_with_fields("s", 150),
    )?;
    let (first_ex, first_obs) = make_post_observation(
        "http://api.test/capped-fields",
        "application/json",
        json_object_with_fields("a", 150),
    )?;
    let (mid_ex, mid_obs) = make_post_observation(
        "http://api.test/capped-fields",
        "application/json",
        json_object_with_fields("m", 150),
    )?;
    let (last_ex, last_obs) = make_post_observation(
        "http://api.test/capped-fields",
        "application/json",
        json_object_with_fields("z", 150),
    )?;
    assert!(slow_ex.id().value() < first_ex.id().value());

    let mut map = UrlMap::new();
    let node = map.observe_exchange(&first_ex).ok_or("missing node")?;
    let key = EndpointKey {
        node,
        method: Method::POST,
    };

    let mut schemas = EndpointSchemas::new();
    schemas.record_retained(first_ex.id(), &key, first_obs.clone());
    schemas.record_retained(mid_ex.id(), &key, mid_obs);
    schemas.record_retained(slow_ex.id(), &key, slow_obs.clone());
    schemas.record_retained(last_ex.id(), &key, last_obs.clone());

    assert!(schemas.remove_records(&HashSet::from([mid_ex.id()])));

    // Rebuilt schema must match recording survivors in exact ingestion order: first -> slow -> last.
    let mut expected = EndpointSchemas::new();
    expected.record(&key, &first_obs);
    expected.record(&key, &slow_obs);
    expected.record(&key, &last_obs);
    assert_eq!(schemas.merged(&[node]), expected.merged(&[node]));

    // Verify RecordId numerical order (slow -> first -> last) would differ under the 256-field cap.
    let mut by_record_id = EndpointSchemas::new();
    by_record_id.record(&key, &slow_obs);
    by_record_id.record(&key, &first_obs);
    by_record_id.record(&key, &last_obs);
    assert_ne!(schemas.merged(&[node]), by_record_id.merged(&[node]));
    Ok(())
}

#[test]
fn capped_multipart_deletion_preserves_original_ingestion_order_over_record_id_order()
-> Result<(), Box<dyn Error>> {
    let ct = "multipart/form-data; boundary=b";
    let (slow_ex, slow_obs) = make_post_observation(
        "http://api.test/capped-parts",
        ct,
        multipart_with_parts("s", 40),
    )?;
    let (first_ex, first_obs) = make_post_observation(
        "http://api.test/capped-parts",
        ct,
        multipart_with_parts("a", 40),
    )?;
    let (mid_ex, mid_obs) = make_post_observation(
        "http://api.test/capped-parts",
        ct,
        multipart_with_parts("m", 40),
    )?;
    let (last_ex, last_obs) = make_post_observation(
        "http://api.test/capped-parts",
        ct,
        multipart_with_parts("z", 40),
    )?;
    assert!(slow_ex.id().value() < first_ex.id().value());

    let mut map = UrlMap::new();
    let node = map.observe_exchange(&first_ex).ok_or("missing node")?;
    let key = EndpointKey {
        node,
        method: Method::POST,
    };

    let mut schemas = EndpointSchemas::new();
    schemas.record_retained(first_ex.id(), &key, first_obs.clone());
    schemas.record_retained(mid_ex.id(), &key, mid_obs);
    schemas.record_retained(slow_ex.id(), &key, slow_obs.clone());
    schemas.record_retained(last_ex.id(), &key, last_obs.clone());

    assert!(schemas.remove_records(&HashSet::from([mid_ex.id()])));

    let mut expected = EndpointSchemas::new();
    expected.record(&key, &first_obs);
    expected.record(&key, &slow_obs);
    expected.record(&key, &last_obs);
    assert_eq!(schemas.merged(&[node]), expected.merged(&[node]));

    let mut by_record_id = EndpointSchemas::new();
    by_record_id.record(&key, &slow_obs);
    by_record_id.record(&key, &first_obs);
    by_record_id.record(&key, &last_obs);
    assert_ne!(schemas.merged(&[node]), by_record_id.merged(&[node]));
    Ok(())
}

#[test]
fn removing_an_endpoint_invalidates_cached_membership() -> Result<(), Box<dyn Error>> {
    let mut map = UrlMap::new();
    let mut schemas = EndpointSchemas::new();
    let (keep, first) = record_json_post(&mut map, &mut schemas, "http://api.test/keep", "{}")?;
    let _ = record_json_post(&mut map, &mut schemas, "http://api.test/keep", "{}")?;
    let (_, gone) = record_json_post(&mut map, &mut schemas, "http://api.test/gone", "{}")?;

    // Shrinking an endpoint keeps the cached node and method pairs valid.
    let version = schemas.version();
    assert!(schemas.remove_records(&HashSet::from([first])));
    assert!(schemas.same_endpoints_since(version));
    assert_eq!(
        schemas.get(keep, "POST").map(EndpointSchema::requests),
        Some(1)
    );

    // Dropping the last record removes the endpoint, so cached rows must rebuild.
    let version = schemas.version();
    assert!(schemas.remove_records(&HashSet::from([gone])));
    assert!(!schemas.same_endpoints_since(version));
    Ok(())
}
