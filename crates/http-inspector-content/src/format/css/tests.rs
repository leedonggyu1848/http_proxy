use super::*;
use crate::format::NoticeLevel;

#[test]
fn nested_rules_and_declarations_have_indented_lines() {
    let out =
        pretty("@media screen{a:hover{color:#fff;width:2px;display:block;&:focus{color: red}}}");
    assert!(
        out.styled
            .text()
            .contains("    color:#fff;\n    width:2px;")
    );
    assert!(out.styled.text().contains("    &:focus{\n      color: red"));
    assert_eq!(out.notices, []);
    for kind in [
        TokenKind::Tag,
        TokenKind::Literal,
        TokenKind::Key,
        TokenKind::Number,
        TokenKind::AttributeValue,
    ] {
        assert!(out.styled.pieces().any(|(_, k)| k == kind));
    }
}

#[test]
fn preserves_strings_urls_comments_and_escapes() {
    let text = r#"a{content:"a;{}\"b";background:url(data:image/svg+xml;a{b});x:url( "a;b" );}/*# sourceMappingURL=a.map */"#;
    let pieces = lex(text);
    assert_eq!(pieces.iter().map(|p| p.raw).collect::<String>(), text);
    let out = pretty(text);
    for protected in [
        r#""a;{}\"b""#,
        "url(data:image/svg+xml;a{b})",
        "url( \"a;b\" )",
        "/*# sourceMappingURL=a.map */",
    ] {
        assert!(out.styled.text().contains(protected), "{protected}");
    }
}

#[test]
fn multiline_comments_and_escaped_identifiers_keep_their_spelling() {
    let text = "/* first\n second */a\\:b{content:\"한글\";color:rebeccapurple!important}";
    let out = pretty(text);
    assert!(out.styled.text().contains("/* first\n second */"));
    assert!(out.styled.text().contains("a\\:b"));
    assert!(
        out.styled
            .pieces()
            .any(|(s, k)| s.contains("rebeccapurple") && k == TokenKind::Literal)
    );
    assert_eq!(out.notices, []);
}

#[test]
fn custom_property_blocks_keep_internal_whitespace() {
    let out = pretty("a{--theme:{a:b;c:d};color:var(--theme)}");
    assert!(out.styled.text().contains("--theme:{a:b;c:d};"));
    assert_eq!(out.notices, []);
}

#[test]
fn partial_and_bad_input_keeps_available_text() {
    for text in [
        "a{color:red",
        "a{content:\"abc",
        "/* unfinished",
        "a{color:red)}",
        "a{color red;}",
    ] {
        let out = pretty(text);
        assert!(
            matches!(out.notices.as_slice(), [notice] if notice.level == NoticeLevel::Warning),
            "{text}"
        );
        assert_ne!(out.styled.text(), "");
    }
}

#[test]
fn visually_indents_multiline_values_strings_and_comments_without_altering_text() {
    let css = "a{background:linear-gradient(\nred,\nblue\n);content:\"first\\\nsecond\\\nthird\";/* c1\nc2 */}";
    let out = pretty(css);
    let text = out.styled.text();
    assert!(text.contains("linear-gradient(\nred,\nblue\n);"), "{text}");
    assert!(text.contains("\"first\\\nsecond\\\nthird\""), "{text}");
    assert!(text.contains("/* c1\nc2 */"), "{text}");

    let indents = out.styled.indents();
    let align_for = |needle: &str| {
        let pos = text.find(needle)?;
        indents
            .iter()
            .find(|indent| indent.offset == pos)
            .map(|indent| indent.align_to.as_str())
    };
    assert_eq!(align_for("red,"), Some("  background:"));
    assert_eq!(align_for("blue"), Some("  background:"));
    assert_eq!(align_for("second\\"), Some("  content:\""));
    assert_eq!(align_for("third\""), Some("  content:\""));
    assert_eq!(align_for("c2 */"), Some("  /* "));
}
