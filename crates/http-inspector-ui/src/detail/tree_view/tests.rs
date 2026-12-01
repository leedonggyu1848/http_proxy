use super::*;
use http_inspector_app::content::format::{BodyFormat, tree};

fn view(format: BodyFormat, text: &str) -> Result<TreeView, String> {
    tree::build(format, text)
        .ok_or("no tree")?
        .map(|model| TreeView::new(Arc::new(model)))
        .map_err(|error| error.to_string())
}

fn paths(view: &TreeView, indexes: &[usize]) -> Vec<String> {
    indexes
        .iter()
        .filter_map(|&index| view.model.node(index)?.path.clone())
        .collect()
}

#[test]
fn search_opens_the_rows_above_each_match() -> Result<(), String> {
    let mut view = view(
        BodyFormat::Json,
        r#"{"data":{"items":[{"id":42}]},"a.b":"long"}"#,
    )?;
    view.set_all(false);
    assert_eq!(view.visible(), [0]);
    view.search("42");
    let matched = view
        .matched
        .iter()
        .position(|matched| *matched)
        .ok_or("missing match")?;
    assert_eq!(paths(&view, &[matched]), ["$.data.items[0].id"]);
    assert!(view.visible().contains(&matched));
    view.search("");
    assert!(view.matched.iter().all(|matched| !matched));
    Ok(())
}

#[test]
fn search_matches_containers_by_name_only() -> Result<(), String> {
    let mut view = view(BodyFormat::Json, r#"{"keys":{"x":1},"y":"keys"}"#)?;
    view.search("KEYS");
    assert_eq!(
        paths(
            &view,
            &(0..view.matched.len())
                .filter(|&index| view.matched.get(index) == Some(&true))
                .collect::<Vec<_>>()
        ),
        ["$.keys", "$.y"],
        "the root's `{{2 keys}}` summary is not searched"
    );
    Ok(())
}

#[test]
fn xml_trees_search_expand_and_collapse() -> Result<(), String> {
    let mut view = view(
        BodyFormat::Xml,
        "<rss><channel><item><title>Alpha</title></item><item><title>Beta</title></item></channel></rss>",
    )?;
    assert_eq!(
        paths(&view, &view.visible()),
        [
            "/rss",
            "/rss/channel",
            "/rss/channel/item[1]",
            "/rss/channel/item[2]"
        ],
        "two levels start open"
    );
    view.set_all(true);
    assert_eq!(view.visible().len(), 6);
    view.set_all(false);
    assert_eq!(view.visible(), [0]);
    view.search("beta");
    assert_eq!(
        paths(&view, &view.visible()),
        [
            "/rss",
            "/rss/channel",
            "/rss/channel/item[1]",
            "/rss/channel/item[2]",
            "/rss/channel/item[2]/title"
        ]
    );
    Ok(())
}

#[test]
fn theme_change_relays_labels_and_keeps_open_rows() -> Result<(), String> {
    let ctx = egui::Context::default();
    let font = fonts::code();
    let mut view = view(BodyFormat::Json, r#"{"a":{"b":{"c":1}}}"#)?;
    view.set_all(false);
    view.toggle(0);
    view.prepare_labels(&ctx, Theme::Dark, &font);
    let color = |view: &TreeView| {
        view.labels
            .as_ref()
            .and_then(|labels| labels.jobs.first())
            .and_then(|job| job.sections.first())
            .map(|section| section.format.color)
    };
    let dark = color(&view);
    view.prepare_labels(&ctx, Theme::Light, &font);
    assert_ne!(color(&view), dark, "labels follow the theme");
    assert_eq!(view.open, [true, false, false, false]);
    Ok(())
}
