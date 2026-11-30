use super::*;

fn kinds(styled: &Styled, kind: TokenKind) -> Vec<&str> {
    styled
        .pieces()
        .filter(|(_, piece_kind)| *piece_kind == kind)
        .map(|(text, _)| text)
        .collect()
}

#[test]
fn indents_minified_json_and_classifies_tokens() -> Result<(), JsonFormatError> {
    let styled =
        pretty(r#"{"name":"a\"b","n":-1.5e3,"ok":true,"none":null,"list":[1,{}],"empty":[]}"#)?;
    assert_eq!(
        styled.text(),
        "{\n  \"name\": \"a\\\"b\",\n  \"n\": -1.5e3,\n  \"ok\": true,\n  \"none\": null,\n  \"list\": [\n    1,\n    {}\n  ],\n  \"empty\": []\n}"
    );
    assert_eq!(
        kinds(&styled, TokenKind::Key),
        [
            "\"name\"",
            "\"n\"",
            "\"ok\"",
            "\"none\"",
            "\"list\"",
            "\"empty\""
        ]
    );
    assert_eq!(kinds(&styled, TokenKind::String), ["\"a\\\"b\""]);
    assert_eq!(kinds(&styled, TokenKind::Number), ["-1.5e3", "1"]);
    assert_eq!(kinds(&styled, TokenKind::Literal), ["true", "null"]);
    Ok(())
}

#[test]
fn formats_truncated_json_as_far_as_it_goes() -> Result<(), JsonFormatError> {
    let styled = pretty(r#"{"items":[{"id":1,"name":"unfinish"#)?;
    assert_eq!(
        styled.text(),
        "{\n  \"items\": [\n    {\n      \"id\": 1,\n      \"name\": \"unfinish"
    );
    assert_eq!(pretty("[tr")?.text(), "[\n  tr");
    assert_eq!(pretty("]]")?.text(), "]\n]");
    assert_eq!(pretty("  ")?.text(), "");
    Ok(())
}

#[test]
fn bounds_indentation_for_deep_tree_fallback() {
    let text = "[".repeat(4096);
    assert!(matches!(
        pretty(&text),
        Err(JsonFormatError::PreviewNestingTooDeep)
    ));
}

#[test]
fn rejects_text_that_is_not_json() {
    let err = pretty("{\"a\": <b>}").err();
    assert!(matches!(
        err,
        Some(JsonFormatError::UnexpectedChar {
            found: '<',
            offset: 6
        })
    ));
    assert_eq!(
        err.as_ref().map(ToString::to_string).as_deref(),
        Some("unexpected '<' at byte 6")
    );
    assert!(matches!(
        pretty("hello"),
        Err(JsonFormatError::UnexpectedWord { ref word, offset: 0 }) if word == "hello"
    ));
    assert!(matches!(
        pretty("[tr, 1]"),
        Err(JsonFormatError::UnexpectedWord { ref word, offset: 1 }) if word == "tr"
    ));
}

#[test]
fn aligns_multiline_json_strings_visually_without_changing_text() -> Result<(), JsonFormatError> {
    let input = "{\"outer\":{\"note\":\"first\nsecond\nthird\",\"next\":1}}";
    let styled = pretty(input)?;
    assert_eq!(
        styled.text(),
        "{\n  \"outer\": {\n    \"note\": \"first\nsecond\nthird\",\n    \"next\": 1\n  }\n}"
    );
    let align_for = |needle: &str| -> Option<&str> {
        let offset = styled.text().find(needle)?;
        styled
            .indents()
            .iter()
            .find(|indent| indent.offset == offset)
            .map(|indent| indent.align_to.as_str())
    };
    assert_eq!(align_for("second"), Some("    \"note\": \""));
    assert_eq!(align_for("third"), Some("    \"note\": \""));
    Ok(())
}
