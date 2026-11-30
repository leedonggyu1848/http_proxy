use super::*;
use crate::format::tree::ROW_TEXT;

fn rows(tree: &TreeModel, parent: Option<usize>) -> Vec<(String, Option<String>, usize)> {
    tree.children(parent)
        .into_iter()
        .filter_map(|index| {
            let node = tree.node(index)?;
            Some((
                node.label.text().to_owned(),
                node.path.clone(),
                tree.child_count(index),
            ))
        })
        .collect()
}

#[test]
fn builds_rows_with_paths_and_child_counts() -> Result<(), Box<dyn std::error::Error>> {
    let tree = build(concat!(
        "<?xml version=\"1.0\"?>\n<rss version=\"2.0\"><channel><title>News</title>",
        "<item><title>A</title></item><!-- x --><item><title>B</title><n:x/></item>",
        "</channel></rss>"
    ))?;
    assert_eq!(tree.incomplete, None);
    assert_eq!(
        rows(&tree, None),
        [
            ("<?xml version=\"1.0\"?>".to_owned(), None, 0),
            (
                "<rss version=\"2.0\">".to_owned(),
                Some("/rss".to_owned()),
                1
            ),
        ]
    );
    let rss = tree.children(None).get(1).copied();
    let channel = rss.and_then(|rss| tree.children(Some(rss)).first().copied());
    let Some(channel_node) = channel.and_then(|index| tree.node(index)) else {
        return Err("missing channel".into());
    };
    assert_eq!(channel_node.depth, 1);
    assert_eq!(channel_node.summary.as_deref(), Some("… 4 children"));
    assert_eq!(
        rows(&tree, channel),
        [
            (
                "<title>News</title>".to_owned(),
                Some("/rss/channel/title".to_owned()),
                0
            ),
            (
                "<item>".to_owned(),
                Some("/rss/channel/item[1]".to_owned()),
                1
            ),
            ("<!-- x -->".to_owned(), None, 0),
            (
                "<item>".to_owned(),
                Some("/rss/channel/item[2]".to_owned()),
                2
            ),
        ]
    );
    let second = channel.and_then(|channel| tree.children(Some(channel)).get(3).copied());
    let paths = second.map(|item| {
        rows(&tree, Some(item))
            .into_iter()
            .map(|(_, path, _)| path)
            .collect::<Vec<_>>()
    });
    let value = second
        .and_then(|item| tree.node(item))
        .map(|item| item.value.as_str());
    assert_eq!(value, Some("<item><title>B</title><n:x/></item>"));
    assert_eq!(
        paths,
        Some(vec![
            Some("/rss/channel/item[2]/title".to_owned()),
            Some("/rss/channel/item[2]/n:x".to_owned()),
        ])
    );
    Ok(())
}

#[test]
fn keeps_partial_trees_and_elides_long_rows() -> Result<(), XmlFormatError> {
    let long = "word ".repeat(100);
    let text = format!("<a><b>{long}</b><c>\n  mixed <d/></c><e");
    let tree = build(&text)?;
    assert!(tree.incomplete.is_some());
    let a = tree.children(None).first().copied();
    let children = a.map_or_else(Vec::new, |a| rows(&tree, Some(a)));
    let labels = children
        .iter()
        .map(|(label, _, count)| (label.chars().count(), *count))
        .collect::<Vec<_>>();
    assert_eq!(
        labels,
        [(ROW_TEXT + "<b>".len() + 1 + "</b>".len(), 0), (3, 2)]
    );
    assert_eq!(
        a.and_then(|a| tree.node(a)).map(|a| a.value.as_str()),
        text.strip_suffix("<e"),
        "a cut-off element's value runs to its last descendant"
    );
    assert!(build("not xml").is_err());
    Ok(())
}
