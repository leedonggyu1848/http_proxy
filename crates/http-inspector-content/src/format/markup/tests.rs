use super::*;

fn kinds(styled: &Styled, kind: TokenKind) -> Vec<&str> {
    styled
        .pieces()
        .filter(|(_, piece_kind)| *piece_kind == kind)
        .map(|(text, _)| text)
        .collect()
}

#[test]
fn indents_minified_html() -> Result<(), MarkupFormatError> {
    let styled = pretty(concat!(
        "<!DOCTYPE html><html lang=en><head><meta charset=\"utf-8\">",
        "<title>Test page</title><!-- note --></head><body>",
        "<p class='a b' hidden>Hi <b>there</b></p><br/><div></div></body></html>"
    ))?;
    assert_eq!(
        styled.text(),
        concat!(
            "<!DOCTYPE html>\n<html lang=en>\n  <head>\n    <meta charset=\"utf-8\">\n",
            "    <title>Test page</title>\n    <!-- note -->\n  </head>\n  <body>\n",
            "    <p class='a b' hidden>\n      Hi\n      <b>there</b>\n    </p>\n",
            "    <br />\n    <div></div>\n  </body>\n</html>"
        )
    );
    assert_eq!(
        kinds(&styled, TokenKind::AttributeName),
        ["lang", "charset", "class", "hidden"]
    );
    assert_eq!(
        kinds(&styled, TokenKind::AttributeValue),
        ["en", "\"utf-8\"", "'a b'"]
    );
    assert_eq!(kinds(&styled, TokenKind::Comment), ["<!-- note -->"]);
    Ok(())
}

#[test]
fn keeps_script_content_and_xml_declarations() -> Result<(), MarkupFormatError> {
    let styled = pretty("<?xml version=\"1.0\"?><feed><script>if (a<b) {}</script><e/></feed>")?;
    assert_eq!(
        styled.text(),
        "<?xml version=\"1.0\"?>\n<feed>\n  <script>if (a<b) {}</script>\n  <e />\n</feed>"
    );
    Ok(())
}

#[test]
fn keeps_whitespace_of_pre_textarea_and_script_content() -> Result<(), MarkupFormatError> {
    let pre = "\n  first\n\n    indented <b>bold</b>\n";
    let textarea = "  line 1\n\n  line 2 ";
    let script = "\n  if (a) {\n    b();\n  }\n";
    let styled = pretty(&format!(
        "<body><PRE class=x>{pre}</PRE><textarea>{textarea}</textarea><script>{script}</script></body>"
    ))?;
    assert_eq!(
        styled.text(),
        format!(
            "<body>\n  <PRE class=x>{pre}</PRE>\n  <textarea>{textarea}</textarea>\n  <script>{script}</script>\n</body>"
        )
    );
    assert_eq!(
        pretty(&format!("<pre>{pre}"))?.text(),
        format!("<pre>{pre}"),
        "content cut before the closing tag is kept as well"
    );
    Ok(())
}

#[test]
fn formats_truncated_and_unbalanced_markup() -> Result<(), MarkupFormatError> {
    assert_eq!(pretty("<div><a href=\"/x")?.text(), "<div>\n  <a href=\"/x");
    assert_eq!(pretty("</p></p><!-- cut")?.text(), "</p>\n</p>\n<!-- cut");
    Ok(())
}

#[test]
fn keeps_stray_characters_in_tags_as_written() -> Result<(), MarkupFormatError> {
    let styled = pretty("<p =x a=\"1\"b=2 'c'>t</p>")?;
    assert_eq!(styled.text(), "<p =x a=\"1\"b=2 'c'>t</p>");
    assert_eq!(
        kinds(&styled, TokenKind::AttributeName),
        ["x", "a", "b", "c"]
    );
    assert_eq!(kinds(&styled, TokenKind::AttributeValue), ["\"1\"", "2"]);
    assert_eq!(
        kinds(&styled, TokenKind::Punctuation),
        ["=", "=", "=", "'", "'"]
    );
    Ok(())
}

#[test]
fn rejects_text_without_tags() {
    assert_eq!(
        pretty("plain text, 1 < 2"),
        Err(MarkupFormatError::NoTagsFound)
    );
}

#[test]
fn aligns_multiline_attributes_verbatim_and_comments_without_padding_text()
-> Result<(), MarkupFormatError> {
    let html = concat!(
        "<div><a title=\"first\nsecond\nthird\">link</a>",
        "<textarea>t1\nt2\nt3</textarea>",
        "<!-- c1\nc2\nc3 -->",
        "<p>next</p></div>"
    );
    let styled = pretty(html)?;
    assert!(
        styled
            .text()
            .contains("  <a title=\"first\nsecond\nthird\">")
    );
    assert!(styled.text().contains("  <textarea>t1\nt2\nt3</textarea>"));
    let align_for = |needle: &str| -> Option<&str> {
        let offset = styled.text().find(needle)?;
        styled
            .indents()
            .iter()
            .find(|indent| indent.offset == offset)
            .map(|indent| indent.align_to.as_str())
    };
    assert_eq!(align_for("second\n"), Some("  <a title=\""));
    assert_eq!(align_for("third\""), Some("  <a title=\""));
    assert_eq!(align_for("t2\n"), Some("  <textarea>"));
    assert_eq!(align_for("t3</textarea>"), Some("  <textarea>"));
    assert_eq!(align_for("c2\n"), Some("  <!-- "));
    assert_eq!(align_for("c3 -->"), Some("  <!-- "));
    Ok(())
}

#[test]
fn pads_short_trailing_indent_before_closing_tag_without_mutating_text()
-> Result<(), Box<dyn std::error::Error>> {
    let html = "<div><section><textarea>\nline1\nline2\n  </textarea><p>next</p></section></div>";
    let styled = pretty(html)?;
    assert!(
        styled
            .text()
            .contains("    <textarea>\nline1\nline2\n  </textarea>")
    );
    let tail_start = styled
        .text()
        .find("\n  </textarea>")
        .map(|pos| pos + 1)
        .ok_or("missing closing textarea tail")?;
    let tail_indent = styled
        .indents()
        .iter()
        .find(|indent| indent.offset == tail_start)
        .map(|indent| indent.align_to.as_str());
    assert_eq!(tail_indent, Some("  "));
    Ok(())
}
