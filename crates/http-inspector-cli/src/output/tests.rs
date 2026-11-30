use super::*;

#[test]
fn documents_start_with_the_schema_version() {
    let document = with_schema(&json!({ "records": [] }));
    assert_eq!(document, json!({ "schema": 1, "records": [] }));
}

#[test]
fn text_body_sends_notices_to_stderr() {
    let (out, notes) = body(&json!({
        "view": "pretty",
        "text": "{}",
        "notices": [{ "level": "warning", "text": "Still receiving; showing what arrived" }],
        "truncated": false,
    }));
    assert_eq!(out, "{}\n");
    assert_eq!(notes, "note: Still receiving; showing what arrived\n");
}
