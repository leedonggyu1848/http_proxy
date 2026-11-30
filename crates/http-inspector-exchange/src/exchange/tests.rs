use super::*;

#[test]
fn retained_headers_preserve_duplicates_and_ignore_name_case() {
    let headers = HeaderPreview::new(
        vec![
            CapturedHeader::new("content-encoding".into(), "gzip".into()),
            CapturedHeader::new("content-encoding".into(), "br".into()),
        ],
        true,
    );
    assert_eq!(
        headers.get("Content-Encoding").collect::<Vec<_>>(),
        ["gzip", "br"]
    );
    assert_eq!(headers.get("missing").next(), None);
    assert_eq!(HeaderPreview::default().get("content-type").next(), None);
}

#[test]
fn body_lifecycle_round_trips_through_u8() {
    for (encoded, state) in [
        (0, BodyLifecycle::Streaming),
        (1, BodyLifecycle::Complete),
        (2, BodyLifecycle::Interrupted),
        (3, BodyLifecycle::Cancelled),
    ] {
        assert_eq!(state.to_u8(), encoded);
        assert_eq!(BodyLifecycle::from_u8(state.to_u8()), state);
    }
}

#[test]
fn body_retention_round_trips_through_u8() {
    for (encoded, state) in [
        (0, BodyRetention::Prefix),
        (1, BodyRetention::Truncated),
        (2, BodyRetention::Omitted),
    ] {
        assert_eq!(state.to_u8(), encoded);
        assert_eq!(BodyRetention::from_u8(state.to_u8()), state);
    }
}

#[test]
fn only_complete_streams_with_every_observed_byte_are_whole() {
    use BodyLifecycle::{Cancelled, Complete, Interrupted, Streaming};
    use BodyRetention::{Omitted, Prefix, Truncated};

    for (bytes, observed_bytes, lifecycle, retention, complete) in [
        (&b""[..], 0, Complete, Prefix, true),
        (b"abc", 3, Complete, Prefix, true),
        (b"abc", 3, Streaming, Prefix, false),
        (b"abc", 3, Interrupted, Prefix, false),
        (b"abc", 3, Cancelled, Prefix, false),
        (b"abc", 3, Complete, Truncated, false),
        (b"", 0, Complete, Omitted, false),
        (b"abc", 4, Complete, Prefix, false),
        (b"abc", 2, Complete, Prefix, false),
    ] {
        let snapshot = BodySnapshot {
            bytes: bytes.to_vec(),
            observed_bytes,
            lifecycle,
            retention,
        };
        assert_eq!(snapshot.is_complete(), complete, "{snapshot:?}");
    }
}

#[test]
fn a_busy_preview_is_distinct_from_a_complete_empty_body() -> Result<(), &'static str> {
    let writer = BodyPreviewWriter::new(8);
    writer.complete();
    let preview = writer.preview();
    let guard = preview
        .inner
        .prefix
        .lock()
        .map_err(|_| "poisoned preview")?;
    assert!(preview.snapshot().is_none());
    drop(guard);
    assert!(
        preview
            .snapshot()
            .is_some_and(|snapshot| snapshot.is_complete())
    );
    Ok(())
}

#[test]
fn budgeted_previews_share_and_return_memory() {
    static BUDGET: RetentionBudget = RetentionBudget::new(10);
    let first = BodyPreviewWriter::with_budget(8, Some(&BUDGET));
    first.observe(b"abcdef");
    assert_eq!(BUDGET.available(), 4);

    let second = BodyPreviewWriter::with_budget(8, Some(&BUDGET));
    second.observe(b"123456");
    let snapshot = second.preview().snapshot();
    assert_eq!(
        snapshot.as_ref().map(BodySnapshot::bytes),
        Some(&b"1234"[..])
    );
    assert_eq!(
        snapshot.map(|snapshot| snapshot.retention()),
        Some(BodyRetention::Truncated)
    );
    assert_eq!(BUDGET.available(), 0);

    let view = first.preview();
    drop(first);
    assert_eq!(BUDGET.available(), 0, "a clone still holds the bytes");
    drop(view);
    drop(second);
    assert_eq!(BUDGET.available(), 10);
}
