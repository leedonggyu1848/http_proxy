use super::pairs::{PairRow, join_pairs};
use super::*;

fn edit(table: &mut PairTable, index: usize, change: impl FnOnce(&mut PairRow)) {
    let row = table.rows.get_mut(index);
    assert!(row.is_some(), "missing row {index}");
    if let Some(row) = row {
        change(row);
    }
}

#[test]
fn large_bodies_are_summarized_instead_of_edited() {
    assert_eq!(BodyView::new(b"a=1").text.as_deref(), Some("a=1"));
    assert!(
        BodyView::new(&vec![b'a'; EDITABLE_BODY_BYTES + 1])
            .text
            .is_none()
    );
    assert!(BodyView::new(&[0xff]).text.is_none());
}

#[test]
fn json_check_is_cached_until_the_body_changes() {
    let mut view = BodyView::new(b"{");
    assert!(view.json_error(b"{").is_some());
    // A cached result is reused even when given other bytes; callers rebuild on change.
    assert!(view.json_error(b"{}").is_some());
    assert!(BodyView::new(b"{}").json_error(b"{}").is_none());
}

fn joined(text: &str, syntax: PairSyntax) -> String {
    join_pairs(&syntax.rows(text), syntax.joiner())
}

#[test]
fn preserves_encoded_query_and_cookie_values() {
    assert_eq!(
        joined("a=x%26y&a=two%20words", PairSyntax::UrlEncoded),
        "a=x%26y&a=two%20words"
    );
    assert_eq!(
        joined("session=a=b; theme=dark", PairSyntax::Cookie),
        "session=a=b; theme=dark"
    );
}

#[test]
fn opening_a_table_does_not_change_the_text() {
    for (text, syntax) in [
        ("flag&a=1&&b=2", PairSyntax::UrlEncoded),
        ("a=1;flag; b=2 ", PairSyntax::Cookie),
    ] {
        let mut table = PairTable::default();
        table.sync(text, syntax);
        table.sync(text, syntax);
        assert_eq!(table.source.as_deref(), Some(text));
        assert_eq!(table.rows.len(), 3);
    }
}

#[test]
fn editing_query_rows_preserves_fragments_for_request_validation()
-> Result<(), Box<dyn std::error::Error>> {
    use http_inspector_app::exchange::{BodyLifecycle, ExchangeBuilder};
    use http_inspector_app::replay::ReplayUrlError;

    let exchange = ExchangeBuilder::http(http::Method::GET, "http://example.test/p")?
        .request_body(Vec::new(), BodyLifecycle::Complete)
        .in_flight()?;
    let mut draft = ReplayDraft::new(exchange)?;
    for (original, actual_query) in [
        ("http://example.test/p#section?x=1", ""),
        (
            "http://example.test/p?flag&&empty=#section?x=1",
            "flag&&empty=",
        ),
    ] {
        draft.url = original.to_owned();
        edit_query(&mut draft.url, |query| {
            assert_eq!(query, actual_query);
            false
        });
        assert_eq!(draft.url, original);
        edit_query(&mut draft.url, |query| {
            "a=b".clone_into(query);
            true
        });
        assert_eq!(draft.url, "http://example.test/p?a=b#section?x=1");
        assert!(matches!(
            draft.request("127.0.0.1:8080".parse()?),
            Err(ReplayError::Url(ReplayUrlError::CredentialsOrFragment))
        ));
        edit_query(&mut draft.url, |query| {
            query.clear();
            true
        });
        assert_eq!(draft.url, "http://example.test/p#section?x=1");
    }
    Ok(())
}

#[test]
fn disabled_rows_can_be_enabled_again() {
    let mut text = "a=1; b=2".to_owned();
    let mut table = PairTable::default();
    table.sync(&text, PairSyntax::Cookie);
    edit(&mut table, 0, |row| row.enabled = false);
    table.apply(&mut text, PairSyntax::Cookie);
    assert_eq!(text, "b=2");
    table.sync(&text, PairSyntax::Cookie);
    assert_eq!(table.rows.len(), 2);
    edit(&mut table, 0, |row| row.enabled = true);
    table.apply(&mut text, PairSyntax::Cookie);
    assert_eq!(text, "a=1; b=2");
}

#[test]
fn editing_one_row_keeps_other_rows_verbatim() {
    let mut text = "flag&a=1".to_owned();
    let mut table = PairTable::default();
    table.sync(&text, PairSyntax::UrlEncoded);
    edit(&mut table, 1, |row| {
        row.value = "2".to_owned();
        row.raw = None;
    });
    table.apply(&mut text, PairSyntax::UrlEncoded);
    assert_eq!(text, "flag&a=2");
}

#[test]
fn empty_added_rows_are_not_sent() {
    let mut text = "a=1".to_owned();
    let mut table = PairTable::default();
    table.sync(&text, PairSyntax::Cookie);
    table.rows.push(PairRow {
        enabled: true,
        name: String::new(),
        value: String::new(),
        raw: None,
    });
    table.apply(&mut text, PairSyntax::Cookie);
    assert_eq!(text, "a=1");
}
