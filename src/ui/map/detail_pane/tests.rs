use http_inspector_app::analysis::filter::RecordFilter;
use http_inspector_app::analysis::url::{OriginKey, PathSegmentPattern};
use http_inspector_app::analysis::url_map::ViewNodeKey;

use super::*;
use crate::ui::detail::search::RequestSearch;
use crate::ui::requests::filter::visible_records;

fn capture_paths(
    paths: [&str; 3],
) -> Result<([Exchange; 3], OriginKey), Box<dyn std::error::Error>> {
    use http_inspector_app::test_support::{FIXTURE_HOST, FIXTURE_PORT, get_exchanges};
    let exchanges = get_exchanges(&paths)?
        .try_into()
        .map_err(|_| "expected exactly 3 exchanges")?;
    let origin = OriginKey::new("http", FIXTURE_HOST, Some(FIXTURE_PORT));
    Ok((exchanges, origin))
}

fn literal_key(origin: &OriginKey, segs: &[&str]) -> RequestScope {
    RequestScope::subtree(ViewNodeKey {
        origin: origin.clone(),
        path: segs
            .iter()
            .map(|s| PathSegmentPattern::Literal((*s).to_owned()))
            .collect(),
    })
}

fn assert_key_change_and_clear_invalidate(
    cache: &mut RecordMatchCache,
    orders_key: &RequestScope,
    records: &mut RecordList<Exchange>,
    second_id: RecordId,
) {
    // Key change + clear invalidation.
    assert!(!cache.is_fresh_for(orders_key, records));
    cache.sync(orders_key, records, false);
    assert_eq!(cache.matched_count(), 1);
    assert!(cache.contains(second_id));

    records.clear(0);
    assert!(!cache.is_fresh_for(orders_key, records));
    cache.sync(orders_key, records, true);
    assert_eq!(cache.matched_count(), 0);
    assert_eq!(cache.newest_previews.len(), 0);
}

#[test]
fn record_match_cache_invalidates_on_push_eviction_clear_key_and_preview_changes()
-> Result<(), Box<dyn std::error::Error>> {
    let (exchanges, origin) = capture_paths([
        "/api/users?token=SECRET_CACHE_1",
        "/api/orders?page=1",
        "/api/users?token=SECRET_CACHE_2",
    ])?;
    let [first, second, third] = exchanges;
    let users_key = literal_key(&origin, &["api", "users"]);
    let orders_key = literal_key(&origin, &["api", "orders"]);

    let mut records = RecordList::new(2);
    let (first_id, second_id, third_id) = (first.id(), second.id(), third.id());
    let _ = records.push(first);
    let _ = records.push(second);

    let mut cache = RecordMatchCache::default();
    assert!(!cache.is_fresh_for(&users_key, &records));

    // Hit without previews, then transition build_previews false -> true.
    cache.sync(&users_key, &records, false);
    assert!(cache.is_fresh_for(&users_key, &records));
    assert_eq!(cache.matched_count(), 1);
    assert!(cache.contains(first_id) && !cache.contains(second_id));
    assert_eq!(cache.newest_previews.len(), 0);

    cache.sync(&users_key, &records, true);
    assert!(cache.has_previews && cache.newest_previews.len() == 1);
    assert!(cache.newest_previews.iter().all(|(_, text)| {
        let rendered = text.as_english();
        !rendered.contains("SECRET_CACHE_1") && rendered.contains("?token")
    }));

    // Overflow eviction invalidates cache; stale visible_records falls back accurately.
    assert_eq!(records.push(third).map(|e| e.id()), Some(first_id));
    assert!(!cache.is_fresh_for(&users_key, &records));
    let search = RequestSearch::new(&egui::Context::default());
    let fallback = visible_records(
        &records,
        RecordFilter::All,
        &search,
        Some(&users_key),
        Some(&cache),
    );
    assert_eq!(fallback.len(), 1);
    assert_eq!(fallback.first().map(|r| r.id()), Some(third_id));

    cache.sync(&users_key, &records, true);
    assert!(cache.is_fresh_for(&users_key, &records));
    assert!(!cache.contains(first_id) && cache.contains(third_id));
    assert!(
        cache
            .newest_previews
            .iter()
            .all(|(_, text)| !text.as_english().contains("SECRET_CACHE_2"))
    );

    assert_key_change_and_clear_invalidate(&mut cache, &orders_key, &mut records, second_id);
    Ok(())
}
