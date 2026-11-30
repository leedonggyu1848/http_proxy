use super::*;

fn kinds(document: &Document<'_>) -> Vec<&'static str> {
    document
        .nodes
        .iter()
        .map(|node| match node.kind {
            NodeKind::Element(_) => "element",
            NodeKind::Text => "text",
            NodeKind::Entity => "entity",
            NodeKind::CData => "cdata",
            NodeKind::Comment => "comment",
            NodeKind::Instruction => "instruction",
        })
        .collect()
}

#[test]
fn node_ranges_cover_the_source() -> Result<(), XmlFormatError> {
    let text =
        "<?xml version=\"1.0\"?>\n<a x='1'><!-- c --><b>t &amp; u</b><![CDATA[<raw>]]><c/></a>";
    let document = Document::parse(text)?;
    let mut rebuilt = String::new();
    for node in &document.nodes {
        rebuilt.push_str(document.slice(&node.range));
        if let NodeKind::Element(Element {
            end_tag: Some(end), ..
        }) = &node.kind
        {
            // Closing tags follow their last child; check them separately.
            assert!(document.slice(end).starts_with("</"));
        }
    }
    assert_eq!(
        rebuilt,
        "<?xml version=\"1.0\"?>\n<a x='1'><!-- c --><b>t &amp; u<![CDATA[<raw>]]><c/>"
    );
    assert_eq!(
        kinds(&document),
        [
            "instruction",
            "text",
            "element",
            "comment",
            "element",
            "text",
            "entity",
            "text",
            "cdata",
            "element"
        ]
    );
    assert!(document.incomplete.is_none());
    Ok(())
}

#[test]
fn stops_at_truncated_or_malformed_input() -> Result<(), XmlFormatError> {
    let truncated = Document::parse("<rss><channel><title>Hi</title><item")?;
    assert!(truncated.incomplete.is_some());
    let unclosed = Document::parse("<rss><channel><title>Hi</title>")?;
    assert!(matches!(
        unclosed.incomplete,
        Some(XmlFormatError::UnclosedElement { ref name }) if name == "channel"
    ));
    assert_eq!(
        unclosed
            .incomplete
            .as_ref()
            .map(ToString::to_string)
            .as_deref(),
        Some("<channel> is not closed")
    );
    let mismatched = Document::parse("<a><b></a>")?;
    assert!(matches!(
        mismatched.incomplete,
        Some(XmlFormatError::Syntax { .. })
    ));
    assert!(
        mismatched
            .incomplete
            .as_ref()
            .map(ToString::to_string)
            .is_some_and(|reason| reason.contains("byte"))
    );
    assert!(matches!(
        Document::parse("plain text"),
        Err(XmlFormatError::NoElements)
    ));
    assert!(matches!(
        Document::parse(""),
        Err(XmlFormatError::NoElements)
    ));
    Ok(())
}

#[test]
fn limits_depth_and_node_count() -> Result<(), XmlFormatError> {
    let deep = "<a>".repeat(MAX_DEPTH + 10);
    let document = Document::parse(&deep)?;
    assert_eq!(document.nodes.len(), MAX_DEPTH);
    assert!(matches!(
        document.incomplete,
        Some(XmlFormatError::TooDeep {
            max_depth: MAX_DEPTH
        })
    ));
    assert!(
        document
            .incomplete
            .as_ref()
            .map(ToString::to_string)
            .is_some_and(|reason| reason.contains("nested deeper"))
    );
    let wide = format!("<r>{}</r>", "<i/>".repeat(MAX_NODES + 10));
    let document = Document::parse(&wide)?;
    assert_eq!(document.nodes.len(), MAX_NODES);
    assert!(matches!(
        document.incomplete,
        Some(XmlFormatError::TooManyNodes {
            max_nodes: MAX_NODES
        })
    ));
    assert!(
        document
            .incomplete
            .as_ref()
            .map(ToString::to_string)
            .is_some_and(|reason| reason.contains("nodes"))
    );
    Ok(())
}

#[test]
fn never_resolves_dtd_or_external_entities() -> Result<(), XmlFormatError> {
    let text = concat!(
        "<!DOCTYPE r [<!ENTITY xxe SYSTEM \"file:///etc/passwd\">",
        "<!ENTITY a \"aaaaaaaaaa\"><!ENTITY b \"&a;&a;&a;&a;&a;&a;&a;&a;\">]>",
        "<r>&xxe;&b;</r>"
    );
    let document = Document::parse(text)?;
    assert_eq!(
        kinds(&document),
        ["instruction", "element", "entity", "entity"]
    );
    let entities = document
        .nodes
        .iter()
        .filter(|node| node.kind == NodeKind::Entity)
        .map(|node| document.slice(&node.range))
        .collect::<Vec<_>>();
    assert_eq!(entities, ["&xxe;", "&b;"]);
    assert!(document.incomplete.is_none());
    Ok(())
}

#[test]
fn tracks_xml_space_preserve() -> Result<(), XmlFormatError> {
    let document =
        Document::parse("<a xml:space=\"preserve\"><b><c xml:space='default'/></b></a>")?;
    let preserve = document
        .nodes
        .iter()
        .filter_map(|node| match &node.kind {
            NodeKind::Element(element) => Some(element.preserve),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(preserve, [true, true, false]);
    Ok(())
}
