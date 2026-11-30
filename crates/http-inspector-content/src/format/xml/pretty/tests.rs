use super::*;

fn text(input: &str) -> Result<String, XmlFormatError> {
    Ok(pretty(input)?.styled.text().to_owned())
}

fn kinds(styled: &Styled, kind: TokenKind) -> Vec<&str> {
    styled
        .pieces()
        .filter(|(_, piece_kind)| *piece_kind == kind)
        .map(|(text, _)| text)
        .collect()
}

#[test]
fn indents_one_line_rss() -> Result<(), XmlFormatError> {
    let rss = concat!(
        "<?xml version=\"1.0\"?><rss version=\"2.0\"><channel><title>News</title>",
        "<!-- latest --><item><title>A &amp; B</title><guid isPermaLink=\"false\">1</guid>",
        "</item><item/></channel></rss>"
    );
    assert_eq!(
        text(rss)?,
        concat!(
            "<?xml version=\"1.0\"?>\n",
            "<rss version=\"2.0\">\n",
            "  <channel>\n",
            "    <title>News</title>\n",
            "    <!-- latest -->\n",
            "    <item>\n",
            "      <title>A &amp; B</title>\n",
            "      <guid isPermaLink=\"false\">1</guid>\n",
            "    </item>\n",
            "    <item/>\n",
            "  </channel>\n",
            "</rss>"
        )
    );
    Ok(())
}

#[test]
fn keeps_text_cdata_comments_and_preserved_space() -> Result<(), XmlFormatError> {
    let input = concat!(
        "<doc><p>  two  spaces <b>bold</b> tail </p>",
        "<code xml:space=\"preserve\">\n  <line> x </line>\n</code>",
        "<!--  keep\n   this  --><s><![CDATA[ <not a tag> ]]></s></doc>"
    );
    assert_eq!(
        text(input)?,
        concat!(
            "<doc>\n",
            "  <p>  two  spaces <b>bold</b> tail </p>\n",
            "  <code xml:space=\"preserve\">\n  <line> x </line>\n</code>\n",
            "  <!--  keep\n   this  -->\n",
            "  <s><![CDATA[ <not a tag> ]]></s>\n",
            "</doc>"
        )
    );
    Ok(())
}

#[test]
fn classifies_xml_tokens() -> Result<(), XmlFormatError> {
    let soap = concat!(
        "<?xml version=\"1.0\"?><soap:Envelope xmlns:soap=\"urn:s\" a=\"x &lt; y\">",
        "<soap:Body><!--c--><m>&#65;<![CDATA[d]]></m></soap:Body></soap:Envelope>"
    );
    let Formatted { styled, notices } = pretty(soap)?;
    assert_eq!(notices, []);
    assert_eq!(
        kinds(&styled, TokenKind::Instruction),
        ["<?xml version=\"1.0\"?>"]
    );
    assert_eq!(
        kinds(&styled, TokenKind::Namespace),
        ["soap", "xmlns", "soap", "soap", "soap"]
    );
    assert_eq!(
        kinds(&styled, TokenKind::Tag),
        [
            "<",
            "Envelope",
            ">",
            "<",
            "Body>",
            "<m>",
            "</m>",
            "</",
            "Body>",
            "</",
            "Envelope>"
        ]
    );
    assert_eq!(kinds(&styled, TokenKind::AttributeName), ["soap", "a"]);
    assert_eq!(
        kinds(&styled, TokenKind::AttributeValue),
        ["\"urn:s\"", "\"x ", " y\""]
    );
    assert_eq!(kinds(&styled, TokenKind::Entity), ["&lt;", "&#65;"]);
    assert_eq!(kinds(&styled, TokenKind::Comment), ["<!--c-->"]);
    assert_eq!(kinds(&styled, TokenKind::CData), ["<![CDATA[d]]>"]);
    Ok(())
}

#[test]
fn normalizes_space_inside_tags_only() -> Result<(), XmlFormatError> {
    assert_eq!(
        text("<a\n   x = \"1  2\"\n   y='3'  >t</a  >")?,
        "<a x=\"1  2\" y='3'>t</a  >"
    );
    Ok(())
}

#[test]
fn shows_truncated_and_malformed_xml_as_far_as_read() -> Result<(), XmlFormatError> {
    let Formatted { styled, notices } = pretty("<feed><entry><id>1</id></entry><entry><id>2")?;
    assert_eq!(
        styled.text(),
        "<feed>\n  <entry>\n    <id>1</id>\n  </entry>\n  <entry>\n    <id>2"
    );
    assert!(matches!(notices.as_slice(), [notice] if notice.text.contains("<id> is not closed")));
    let Formatted { styled, notices } = pretty("<a><b>1</b><c></a><d/>")?;
    assert_eq!(styled.text(), "<a>\n  <b>1</b>\n  <c>");
    assert!(matches!(notices.as_slice(), [notice] if notice.text.contains("incomplete")));
    assert!(pretty("{\"json\": true}").is_err());
    Ok(())
}

#[test]
fn leaves_entities_of_a_dtd_unexpanded() -> Result<(), XmlFormatError> {
    let input = "<!DOCTYPE r [<!ENTITY e SYSTEM \"file:///etc/passwd\">]><r>&e;</r>";
    let Formatted { styled, notices } = pretty(input)?;
    assert_eq!(notices, []);
    assert_eq!(
        styled.text(),
        "<!DOCTYPE r [<!ENTITY e SYSTEM \"file:///etc/passwd\">]>\n<r>&e;</r>"
    );
    assert_eq!(kinds(&styled, TokenKind::Entity), ["&e;"]);
    Ok(())
}

#[test]
fn aligns_multiline_element_text_attributes_cdata_and_comments_without_padding_text()
-> Result<(), XmlFormatError> {
    let xml = concat!(
        "<root><outer>",
        "<note>first\nsecond\nthird</note>",
        "<item attr=\"a1 &amp;\na2\na3\" second=\"b1\nb2\"/>",
        "<data><![CDATA[c1\nc2\nc3]]></data>",
        "<!-- m1\nm2\nm3 -->",
        "<next>ok</next>",
        "</outer></root>"
    );
    let styled = pretty(xml)?.styled;
    // Source newlines and spaces inside values stay untouched in styled.text().
    assert!(
        styled
            .text()
            .contains("    <note>first\nsecond\nthird</note>")
    );
    assert!(
        styled
            .text()
            .contains("    <item attr=\"a1 &amp;\na2\na3\" second=\"b1\nb2\"/>")
    );
    assert!(
        styled
            .text()
            .contains("    <data><![CDATA[c1\nc2\nc3]]></data>")
    );
    assert!(styled.text().contains("    <!-- m1\nm2\nm3 -->"));

    let align_for = |needle: &str| -> Option<&str> {
        let offset = styled.text().find(needle)?;
        styled
            .indents()
            .iter()
            .find(|indent| indent.offset == offset)
            .map(|indent| indent.align_to.as_str())
    };
    assert_eq!(align_for("second\n"), Some("    <note>"));
    assert_eq!(align_for("third</note>"), Some("    <note>"));
    assert_eq!(align_for("a2\n"), Some("    <item attr=\""));
    assert_eq!(align_for("a3\""), Some("    <item attr=\""));
    assert_eq!(align_for("b2\""), Some("    <item attr=\"a3\" second=\""));
    assert_eq!(align_for("c2\n"), Some("    <data><![CDATA["));
    assert_eq!(align_for("c3]]>"), Some("    <data><![CDATA["));
    assert_eq!(align_for("m2\n"), Some("    <!-- "));
    assert_eq!(align_for("m3 -->"), Some("    <!-- "));
    Ok(())
}

#[test]
fn indents_multiline_element_starting_with_newline_and_aligns_closing_tag()
-> Result<(), XmlFormatError> {
    let xml = "<root><outer><note>\nline1\nline2\nline3\n</note><next>ok</next></outer></root>";
    let styled = pretty(xml)?.styled;
    assert!(
        styled
            .text()
            .contains("    <note>\nline1\nline2\nline3\n</note>")
    );
    let align_for = |needle: &str| -> Option<&str> {
        let offset = styled.text().find(needle)?;
        styled
            .indents()
            .iter()
            .find(|indent| indent.offset == offset)
            .map(|indent| indent.align_to.as_str())
    };
    assert_eq!(align_for("line1"), Some("      "));
    assert_eq!(align_for("line2"), Some("      "));
    assert_eq!(align_for("line3"), Some("      "));
    assert_eq!(align_for("</note>"), Some("    "));
    Ok(())
}

#[test]
fn pads_short_trailing_indent_before_closing_tag_without_mutating_text()
-> Result<(), Box<dyn std::error::Error>> {
    let short_tail =
        "<root><outer><note>first\nsecond\nthird\n  </note><next>ok</next></outer></root>";
    let styled = pretty(short_tail)?.styled;
    assert!(
        styled
            .text()
            .contains("    <note>first\nsecond\nthird\n  </note>")
    );
    let tail_start = styled
        .text()
        .find("\n  </note>")
        .map(|pos| pos + 1)
        .ok_or("missing closing tag tail")?;
    let tail_indent = styled
        .indents()
        .iter()
        .find(|indent| indent.offset == tail_start)
        .map(|indent| indent.align_to.as_str());
    assert_eq!(tail_indent, Some("  "));

    let full_tail = "<root><outer><note>first\nsecond\n    </note><next>ok</next></outer></root>";
    let full = pretty(full_tail)?.styled;
    let full_start = full
        .text()
        .find("\n    </note>")
        .map(|pos| pos + 1)
        .ok_or("missing full closing tag tail")?;
    assert!(
        full.indents()
            .iter()
            .all(|indent| indent.offset != full_start)
    );
    Ok(())
}
