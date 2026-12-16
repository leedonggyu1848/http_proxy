use std::error::Error;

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
