use super::*;
use crate::format::tree::ROW_TEXT;
fn summary(node: &TreeNode) -> &str {
    node.label
        .text()
        .strip_prefix(&format!("{}: ", node.name))
        .unwrap_or_default()
}

#[test]
fn summaries_and_paths() -> Result<(), Box<dyn std::error::Error>> {
    let tree = build(r#"{"data":{"items":[{"id":42}]},"a.b":"long"}"#)?;
    assert_eq!(tree.nodes().first().map(summary), Some("{2 keys}"));
    assert_eq!(
        tree.nodes().get(2).map(summary),
        Some("[1 items]"),
        "arrays count items"
    );
    assert_eq!(child_path("$", "a.b"), "$[\"a.b\"]");
    let id = tree
        .nodes()
        .iter()
        .find(|node| node.value == "42")
        .ok_or("missing leaf")?;
    assert_eq!(id.path.as_deref(), Some("$.data.items[0].id"));
    assert_eq!(id.label.text(), "\"id\": 42");
    assert_eq!(tree.child_count(0), 2);
    Ok(())
}

#[test]
fn elides_long_values_only_on_the_row() -> Result<(), Box<dyn std::error::Error>> {
    let long = "x".repeat(ROW_TEXT * 2);
    let tree = build(&format!("[\"{long}\"]"))?;
    let leaf = tree.node(1).ok_or("missing leaf")?;
    assert!(summary(leaf).ends_with('…'));
    assert_eq!(summary(leaf).chars().count(), ROW_TEXT + 1);
    assert_eq!(leaf.value, format!("\"{long}\""));
    Ok(())
}

#[test]
fn preserves_member_order_duplicates_and_source_values() -> Result<(), JsonFormatError> {
    let text =
        r#"{ "b":12345678901234567890123, "a":1e2, "b":-0, "nested": {"z": 1E+9999, "z":2} }"#;
    let tree = build(text)?;
    assert_eq!(
        tree.nodes()
            .iter()
            .map(|node| node.name.as_str())
            .collect::<Vec<_>>(),
        [
            "$",
            "\"b\"",
            "\"a\"",
            "\"b\"",
            "\"nested\"",
            "\"z\"",
            "\"z\""
        ]
    );
    assert_eq!(
        tree.nodes()
            .iter()
            .map(|node| node.value.as_str())
            .collect::<Vec<_>>(),
        [
            text,
            "12345678901234567890123",
            "1e2",
            "-0",
            r#"{"z": 1E+9999, "z":2}"#,
            "1E+9999",
            "2"
        ]
    );
    assert_eq!(tree.nodes().first().map(summary), Some("{4 keys}"));
    assert_eq!(
        tree.nodes()
            .iter()
            .filter(|node| node.path.as_deref() == Some("$.b"))
            .count(),
        2
    );
    Ok(())
}

#[test]
fn validates_grammar_without_numeric_conversion() -> Result<(), JsonFormatError> {
    for text in [
        "0",
        "-0",
        "1e2",
        "-12.30E-002",
        "12345678901234567890123",
        "1e99999",
    ] {
        let tree = build(text)?;
        assert_eq!(
            tree.nodes().first().map(|node| node.value.as_str()),
            Some(text)
        );
    }
    for text in [
        "01",
        "-",
        "1.",
        "1e",
        "1e+",
        "1e2.3",
        "--1",
        "true false",
        "[1 2]",
        "{true:2}",
        r#"{"a":1,}"#,
        r#"{"a" 1}"#,
        "[}",
        "[tr",
        "\"bad\\x\"",
        "\u{a0}0",
        "0\u{a0}",
        "[0,\u{a0}1]",
    ] {
        assert!(build(text).is_err(), "accepted {text:?}");
    }
    let tree = build(r#"{"\u0061.b": ["\u0061",false,null]}"#)?;
    assert_eq!(
        tree.nodes().get(1).and_then(|node| node.path.as_deref()),
        Some("$[\"a.b\"]")
    );
    assert_eq!(
        tree.nodes().get(2).map(|node| node.value.as_str()),
        Some(r#""\u0061""#)
    );
    Ok(())
}

#[test]
fn rejects_invalid_truncated_and_excessive_input() {
    for text in [
        "{",
        "[true,]",
        &format!("{}0{}", "[".repeat(150), "]".repeat(150)),
        &format!("[{}0]", "0,".repeat(MAX_NODES)),
    ] {
        assert!(build(text).is_err());
    }
}
