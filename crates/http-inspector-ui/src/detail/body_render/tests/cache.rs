//! Body view cache tests: rebuilds, tree state, gutters, and warnings.

use super::super::*;
use super::support::run;
use crate::detail::body_cache::BodyCoverage;
use crate::detail::body_cache::fixtures::{media, partial_capture, source};
use crate::style::theme::Theme;

#[test]
fn css_preview_caches_gutter_and_warns_when_truncated() {
    let ctx = egui::Context::default();
    let mut cache = BodyViewCache::default();
    let css = BodySource {
        media_type: media("text/css"),
        coverage: BodyCoverage::PreviewOnly,
        ..source(1, b"a{color:red}")
    };
    run(&mut cache, &ctx, &css, ViewMode::Pretty);
    run(&mut cache, &ctx, &css, ViewMode::Pretty);
    assert_eq!(total_builds(&cache), 1);
    if let Some(Content::Ready {
        job,
        lines,
        notices,
        ..
    }) = &cache.response.shown
    {
        assert_eq!(job.text, "a{\n  color:red\n}");
        let texts: Vec<_> = lines
            .as_deref()
            .unwrap_or_default()
            .iter()
            .map(|line| line.text.as_str())
            .collect();
        assert_eq!(texts, ["a{", "  color:red", "}"]);
        assert_eq!(notices, &[partial_capture()]);
    } else {
        assert_eq!(total_builds(&cache), 0, "expected prepared CSS content");
    }
    run(&mut cache, &ctx, &css, ViewMode::Raw);
    if let Some(Content::Ready { job, lines, .. }) = &cache.response.shown {
        assert_eq!(job.text.as_bytes(), css.bytes);
        let texts: Vec<_> = lines
            .as_deref()
            .unwrap_or_default()
            .iter()
            .map(|line| line.text.as_str())
            .collect();
        assert_eq!(texts, ["a{color:red}"]);
    }
}

#[test]
fn rebuilds_only_when_the_body_or_view_changes() {
    let ctx = egui::Context::default();
    let mut cache = BodyViewCache::default();
    let first = 1;
    let body = br#"{"a":[1,2]}"#;
    run(&mut cache, &ctx, &source(first, body), ViewMode::Pretty);
    run(&mut cache, &ctx, &source(first, body), ViewMode::Pretty);
    assert_eq!(total_builds(&cache), 1);
    run(&mut cache, &ctx, &source(first, body), ViewMode::Raw);
    assert_eq!(total_builds(&cache), 2);
    let request = BodySource {
        side: BodySide::Request,
        ..source(first, body)
    };
    run(&mut cache, &ctx, &request, ViewMode::Raw);
    run(&mut cache, &ctx, &source(first, body), ViewMode::Raw);
    assert_eq!(total_builds(&cache), 3, "each side keeps its own entry");
    run(&mut cache, &ctx, &source(2, body), ViewMode::Raw);
    assert_eq!(total_builds(&cache), 4);
    // The theme buttons switch the theme in the middle of a frame.
    let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
        ui.ctx().set_theme(Theme::Light);
        let _ = cache.show(ui, &source(2, body), ViewMode::Raw, Language::English);
    });
    output.textures_delta.clear();
    assert_eq!(total_builds(&cache), 5);
    let text_color = match &cache.response.shown {
        Some(Content::Ready { job, .. }) => job.sections.first().map(|s| s.format.color),
        _ => None,
    };
    assert_eq!(
        text_color,
        Some(ctx.style_of(Theme::Light).visuals.text_color()),
        "colors follow the new theme in the frame it is switched"
    );
}

fn total_builds(cache: &BodyViewCache) -> u64 {
    cache.request.cache.builds + cache.response.cache.builds
}

#[test]
fn trees_keep_parse_and_open_rows_across_modes_and_themes() -> Result<(), String> {
    for (content_type, body) in [
        ("application/json", &br#"{"b":{"c":1},"a":2,"b":1e2}"#[..]),
        ("application/xml", b"<a><b><c>1</c></b><d/></a>"),
    ] {
        let ctx = egui::Context::default();
        ctx.set_theme(Theme::Dark);
        let mut cache = BodyViewCache::default();
        let body = BodySource {
            media_type: media(content_type),
            ..source(1, body)
        };
        run(&mut cache, &ctx, &body, ViewMode::Tree);
        assert!(matches!(&cache.response.shown, Some(Content::Tree { .. })));
        let open = |cache: &mut BodyViewCache| {
            cache
                .response
                .tree
                .as_ref()
                .map_or_else(Vec::new, TreeView::open_rows)
        };
        let initial = open(&mut cache);
        cache
            .response
            .tree
            .as_mut()
            .ok_or("missing tree")?
            .collapse_all();
        run(&mut cache, &ctx, &body, ViewMode::Raw);
        ctx.set_theme(Theme::Light);
        run(&mut cache, &ctx, &body, ViewMode::Tree);
        assert_eq!(
            cache.response.cache.tree_builds, 1,
            "{content_type} parsed once"
        );
        assert_eq!(
            total_builds(&cache),
            3,
            "the text view still follows the theme"
        );
        assert!(open(&mut cache).iter().all(|open| !open));
        assert_ne!(
            open(&mut cache),
            initial,
            "{content_type} kept its rows closed"
        );
        let longer = BodySource {
            coverage: BodyCoverage::PreviewOnly,
            ..body
        };
        run(&mut cache, &ctx, &longer, ViewMode::Tree);
        run(&mut cache, &ctx, &source(2, body.bytes), ViewMode::Tree);
        assert_eq!(
            cache.response.cache.tree_builds, 3,
            "other bytes build a new tree"
        );
    }
    let ctx = egui::Context::default();
    let mut cache = BodyViewCache::default();
    run(&mut cache, &ctx, &source(3, b"[1,"), ViewMode::Tree);
    assert!(matches!(
        &cache.response.shown,
        Some(Content::Ready { notices, .. })
            if notices.iter().any(|notice| notice.text.starts_with("Showing Pretty"))
    ));
    Ok(())
}

#[test]
fn numbers_script_lines_and_warns_about_partial_capture() {
    let ctx = egui::Context::default();
    let mut cache = BodyViewCache::default();
    let script = BodySource {
        media_type: media("application/javascript"),
        coverage: BodyCoverage::PreviewOnly,
        ..source(1, b"f(function(){a();b()}); x()")
    };
    run(&mut cache, &ctx, &script, ViewMode::Pretty);
    let (lines, notices) = match &cache.response.shown {
        Some(Content::Ready { lines, notices, .. }) => (lines.as_deref(), notices.clone()),
        _ => (None, Vec::new()),
    };
    let texts: Vec<_> = lines
        .unwrap_or_default()
        .iter()
        .map(|line| line.text.as_str())
        .collect();
    assert_eq!(texts, ["f(function(){", "  a();", "  b()", "});", "x()"]);
    assert_eq!(notices, [partial_capture()]);
    run(&mut cache, &ctx, &script, ViewMode::Raw);
    assert!(matches!(
        &cache.response.shown,
        Some(Content::Ready { lines: Some(lines), .. }) if lines.len() == 1
    ));
    run(
        &mut cache,
        &ctx,
        &source(2, br#"{"a":1}"#),
        ViewMode::Pretty,
    );
    assert!(matches!(
        &cache.response.shown,
        Some(Content::Ready { lines: None, .. })
    ));
}
