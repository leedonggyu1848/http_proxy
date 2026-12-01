//! Multiline value alignment and search highlight tests.

use super::super::*;
use super::support::{cached_text_galley, run};
use crate::detail::body_cache::fixtures::{media, source};
use eframe::egui::Galley;
use http_inspector_app::analysis::search::Query;
use http_inspector_app::content::format::tree;

fn glyph_x(galley: &Galley, text: &str, needle: &str) -> Result<f32, String> {
    let byte_index = text
        .find(needle)
        .ok_or_else(|| format!("needle {needle:?} not found in {text:?}"))?;
    let char_index = text
        .get(..byte_index)
        .ok_or_else(|| format!("invalid byte offset {byte_index}"))?
        .chars()
        .count();
    Ok(galley
        .pos_from_cursor(egui::text::CCursor::new(char_index))
        .min
        .x)
}

fn assert_three_lines_aligned(
    galley: &Galley,
    text: &str,
    lines: [&str; 3],
    next_field: &str,
) -> Result<(), String> {
    let first_x = glyph_x(galley, text, lines[0])?;
    let second_x = glyph_x(galley, text, lines[1])?;
    let third_x = glyph_x(galley, text, lines[2])?;
    let next_x = glyph_x(galley, text, next_field)?;
    assert!((first_x - second_x).abs() < 0.5, "{first_x} vs {second_x}");
    assert!((first_x - third_x).abs() < 0.5, "{first_x} vs {third_x}");
    assert!(first_x > next_x, "value {first_x} <= next field {next_x}");
    Ok(())
}

#[test]
fn aligns_nested_xml_html_and_json_multiline_values() -> Result<(), String> {
    let ctx = egui::Context::default();
    let mut cache = BodyViewCache::default();

    let xml_bytes =
        b"<root><item title=\"attr1\nattr2\"><note>line1\nline2\nline3</note><next>ok</next></item></root>";
    let xml = BodySource {
        media_type: media("application/xml"),
        ..source(10, xml_bytes)
    };
    run(&mut cache, &ctx, &xml, ViewMode::Pretty);
    let (job, galley) = cached_text_galley(&cache)?;
    assert!(job.text.contains("line1\nline2\nline3"), "{}", job.text);
    assert!(job.text.contains("\"attr1\nattr2\""), "{}", job.text);
    assert_three_lines_aligned(&galley, &job.text, ["line1", "line2", "line3"], "<next>")?;
    let attr_first_x = glyph_x(&galley, &job.text, "attr1")?;
    let attr_second_x = glyph_x(&galley, &job.text, "attr2")?;
    assert!((attr_first_x - attr_second_x).abs() < 0.5);

    let html_bytes =
        b"<section><textarea name=\"bio\">alpha\nbeta\ngamma</textarea><p>after</p></section>";
    let html = BodySource {
        media_type: media("text/html"),
        ..source(11, html_bytes)
    };
    run(&mut cache, &ctx, &html, ViewMode::Pretty);
    let (job, galley) = cached_text_galley(&cache)?;
    assert!(job.text.contains("alpha\nbeta\ngamma"), "{}", job.text);
    assert_three_lines_aligned(&galley, &job.text, ["alpha", "beta", "gamma"], "<p>")?;

    let json_bytes = b"{\"outer\":{\"note\":\"one\ntwo\nthree\",\"next\":1}}";
    let json = BodySource {
        media_type: media("application/json"),
        ..source(12, json_bytes)
    };
    run(&mut cache, &ctx, &json, ViewMode::Pretty);
    let (job, galley) = cached_text_galley(&cache)?;
    assert!(job.text.contains("\"one\ntwo\nthree\""), "{}", job.text);
    assert_three_lines_aligned(&galley, &job.text, ["one", "two", "three"], "\"next\"")?;
    Ok(())
}

#[test]
fn preserves_raw_and_tree_copy_values() -> Result<(), String> {
    let ctx = egui::Context::default();
    let mut cache = BodyViewCache::default();

    let xml_bytes = b"<root><note>line1\nline2\nline3</note></root>";
    let xml = BodySource {
        media_type: media("application/xml"),
        ..source(13, xml_bytes)
    };
    run(&mut cache, &ctx, &xml, ViewMode::Raw);
    let (raw_job, _) = cached_text_galley(&cache)?;
    assert_eq!(raw_job.text.as_bytes(), xml_bytes);
    assert!(
        raw_job
            .sections
            .iter()
            .all(|section| section.leading_space == 0.0)
    );

    let xml_tree = tree::build(
        BodyFormat::Xml,
        std::str::from_utf8(xml_bytes).map_err(|e| e.to_string())?,
    )
    .ok_or("missing XML tree")?
    .map_err(|e| e.to_string())?;
    assert!(
        xml_tree
            .nodes()
            .iter()
            .any(|node| node.value == "<note>line1\nline2\nline3</note>")
    );

    let valid_json = r#"{"note":"line1\n  line2\nline3"}"#;
    let json_tree = tree::build(BodyFormat::Json, valid_json)
        .ok_or("missing JSON tree")?
        .map_err(|e| e.to_string())?;
    assert!(
        json_tree
            .nodes()
            .iter()
            .any(|node| node.value == r#""line1\n  line2\nline3""#)
    );
    Ok(())
}

#[test]
fn aligns_js_line_numbered_multiline_values_and_keeps_raw_unpadded() -> Result<(), String> {
    let ctx = egui::Context::default();
    let mut cache = BodyViewCache::default();

    let js_bytes = b"const cfg={a:{msg:`row1\nrow2\nrow3`,next:1}};";
    let js = BodySource {
        media_type: media("application/javascript"),
        ..source(14, js_bytes)
    };
    run(&mut cache, &ctx, &js, ViewMode::Pretty);
    let js_lines = match &cache.response.shown {
        Some(Content::Ready {
            lines: Some(lines), ..
        }) => lines.clone(),
        _ => return Err("expected line-numbered JS body".to_owned()),
    };
    let row1_idx = js_lines
        .iter()
        .position(|line| line.text.contains("row1"))
        .ok_or("missing row1")?;
    let first_line = js_lines.get(row1_idx).ok_or("missing row1 line")?;
    let second_line = js_lines.get(row1_idx + 1).ok_or("missing row2 line")?;
    let third_line = js_lines.get(row1_idx + 2).ok_or("missing row3 line")?;
    assert_eq!(second_line.text, "row2");
    assert_eq!(third_line.text, "row3`,");
    let mut check: Result<(), String> = Ok(());
    let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
        check = (|| {
            let g1 = ui.fonts_mut(|f| f.layout_job(first_line.clone()));
            let g2 = ui.fonts_mut(|f| f.layout_job(second_line.clone()));
            let g3 = ui.fonts_mut(|f| f.layout_job(third_line.clone()));
            let first_x = glyph_x(&g1, &first_line.text, "row1")?;
            let second_x = glyph_x(&g2, &second_line.text, "row2")?;
            let third_x = glyph_x(&g3, &third_line.text, "row3")?;
            assert!((first_x - second_x).abs() < 0.5, "{first_x} vs {second_x}");
            assert!((first_x - third_x).abs() < 0.5, "{first_x} vs {third_x}");
            Ok(())
        })();
    });
    output.textures_delta.clear();
    check?;

    run(&mut cache, &ctx, &js, ViewMode::Raw);
    let Some(Content::Ready { job, lines, .. }) = &cache.response.shown else {
        return Err("expected raw JS body".to_owned());
    };
    assert_eq!(job.text.as_bytes(), js_bytes);
    assert!(
        lines
            .as_deref()
            .unwrap_or_default()
            .iter()
            .flat_map(|line| &line.sections)
            .all(|section| section.leading_space == 0.0)
    );
    Ok(())
}

#[test]
fn preserves_multiline_alignment_with_active_search_highlights() -> Result<(), String> {
    let ctx = egui::Context::default();
    let mut cache = BodyViewCache::default();
    let query = Query {
        generation: 1,
        terms: http_inspector_app::analysis::search::TextTerms::single(
            http_inspector_app::analysis::search::Matcher::new(
                "line",
                http_inspector_app::analysis::search::MatchOptions::default(),
            )
            .map_err(|e| e.to_string())?,
        ),
        scope: http_inspector_app::analysis::search::SearchScope::All,
    };
    let xml = BodySource {
        media_type: media("application/xml"),
        search: Some(&query),
        ..source(
            20,
            b"<root><note>line1\nline2\nline3</note><other>line4</other></root>",
        )
    };
    run(&mut cache, &ctx, &xml, ViewMode::Pretty);
    let (job, galley) = cached_text_galley(&cache)?;
    assert!(job.text.contains("line1\nline2\nline3"));
    let x1 = glyph_x(&galley, &job.text, "line1")?;
    let x2 = glyph_x(&galley, &job.text, "line2")?;
    let x3 = glyph_x(&galley, &job.text, "line3")?;
    assert!((x1 - x2).abs() < 0.5, "x1={x1}, x2={x2}");
    assert!((x1 - x3).abs() < 0.5, "x1={x1}, x3={x3}");
    Ok(())
}

#[test]
fn clamps_multiline_continuation_indent_in_narrow_viewport() -> Result<(), String> {
    let ctx = egui::Context::default();
    let mut cache = BodyViewCache::default();
    let xml = BodySource {
        media_type: media("application/xml"),
        ..source(
            21,
            b"<root><very_long_nested_field_name_for_narrow_window>first\nsecond\nthird</very_long_nested_field_name_for_narrow_window></root>",
        )
    };
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(640.0, 420.0),
        )),
        ..Default::default()
    };
    let mut output = ctx.run_ui(input, |ui| {
        ui.set_max_width(240.0);
        let _ = cache.show(ui, &xml, ViewMode::Pretty, Language::English);
    });
    output.textures_delta.clear();

    let (job, galley) = cached_text_galley(&cache)?;
    let x_second = glyph_x(&galley, &job.text, "second")?;
    let x_third = glyph_x(&galley, &job.text, "third")?;
    assert!(
        x_second > 0.0,
        "continuation should remain visibly indented"
    );
    assert!(
        x_second <= 120.5,
        "indent {x_second} should be clamped to at most half of narrow width"
    );
    assert!(
        (x_second - x_third).abs() < 0.5,
        "clamped continuations must still align: x_second={x_second}, x_third={x_third}"
    );
    Ok(())
}

#[test]
fn trailing_newline_does_not_enable_break_anywhere_on_wide_viewport() -> Result<(), String> {
    let ctx = egui::Context::default();
    let mut cache = BodyViewCache::default();
    let truncated_xml = BodySource {
        media_type: media("application/xml"),
        coverage: crate::detail::body_cache::BodyCoverage::PreviewOnly,
        ..source(
            22,
            b"<root><note>first\nsecond\nalpha beta gamma delta epsilon zeta\n",
        )
    };
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1000.0, 600.0),
        )),
        ..Default::default()
    };
    let mut output = ctx.run_ui(input, |ui| {
        ui.set_max_width(300.0);
        let _ = cache.show(ui, &truncated_xml, ViewMode::Pretty, Language::English);
    });
    output.textures_delta.clear();

    let (job, galley) = cached_text_galley(&cache)?;
    assert!(
        !galley.job.wrap.break_anywhere,
        "normal trailing newline row must not trigger break_anywhere"
    );
    let first_x = glyph_x(&galley, &job.text, "first")?;
    let second_x = glyph_x(&galley, &job.text, "second")?;
    assert!((first_x - second_x).abs() < 0.5, "{first_x} vs {second_x}");
    let row_texts: Vec<String> = galley.rows.iter().map(|row| row.text()).collect();
    assert!(
        row_texts.iter().any(|row| row.contains("epsilon")),
        "words should stay intact on word-boundary wraps: {row_texts:?}"
    );
    Ok(())
}

#[test]
fn aligns_closing_tag_when_source_tail_indent_is_shorter_than_depth() -> Result<(), String> {
    let ctx = egui::Context::default();
    let mut cache = BodyViewCache::default();

    let xml = BodySource {
        media_type: media("application/xml"),
        ..source(
            23,
            b"<root><outer><note>first\nsecond\nthird\n  </note><next>ok</next></outer></root>",
        )
    };
    run(&mut cache, &ctx, &xml, ViewMode::Pretty);
    let (job, galley) = cached_text_galley(&cache)?;
    assert!(job.text.contains("\n  </note>"), "{}", job.text);
    let open_x = glyph_x(&galley, &job.text, "<note>")?;
    let close_x = glyph_x(&galley, &job.text, "</note>")?;
    let next_x = glyph_x(&galley, &job.text, "<next>")?;
    assert!((open_x - close_x).abs() < 0.5, "{open_x} vs {close_x}");
    assert!((open_x - next_x).abs() < 0.5, "{open_x} vs {next_x}");

    let html = BodySource {
        media_type: media("text/html"),
        ..source(
            24,
            b"<div><section><textarea>\nline1\nline2\n  </textarea><p>next</p></section></div>",
        )
    };
    run(&mut cache, &ctx, &html, ViewMode::Pretty);
    let (job, galley) = cached_text_galley(&cache)?;
    assert!(job.text.contains("\n  </textarea>"), "{}", job.text);
    let html_open_x = glyph_x(&galley, &job.text, "<textarea>")?;
    let html_close_x = glyph_x(&galley, &job.text, "</textarea>")?;
    let html_next_x = glyph_x(&galley, &job.text, "<p>")?;
    assert!(
        (html_open_x - html_close_x).abs() < 0.5,
        "{html_open_x} vs {html_close_x}"
    );
    assert!(
        (html_open_x - html_next_x).abs() < 0.5,
        "{html_open_x} vs {html_next_x}"
    );
    Ok(())
}

#[test]
fn row_view_moves_to_a_match_on_the_last_row() -> Result<(), String> {
    let ctx = egui::Context::default();
    let mut cache = BodyViewCache::default();
    let query = Query {
        generation: 1,
        terms: http_inspector_app::analysis::search::TextTerms::single(
            http_inspector_app::analysis::search::Matcher::new(
                "NEEDLE",
                http_inspector_app::analysis::search::MatchOptions::default(),
            )
            .map_err(|e| e.to_string())?,
        ),
        scope: http_inspector_app::analysis::search::SearchScope::All,
    };
    let mut body = "plain row of text 0123456789\n".repeat(2_000);
    body.push_str("last NEEDLE row");
    let text = BodySource {
        search: Some(&query),
        ..source(30, body.as_bytes())
    };
    run(&mut cache, &ctx, &text, ViewMode::Raw);
    run(&mut cache, &ctx, &text, ViewMode::Raw);
    let Some(Content::Rows(rows)) = &cache.response.shown else {
        return Err("expected a row view".to_owned());
    };
    let last = rows.text.row_count() - 1;
    assert_eq!(rows.text.row_text(last), "last NEEDLE row");
    assert!(
        rows.laid_out_rows.contains(&last),
        "laid out {:?}, last row {last}",
        rows.laid_out_rows
    );
    assert!(rows.laid_out_rows.len() < 64);
    let mut job = LayoutJob::default();
    job.append(rows.text.row_text(last), 0.0, egui::TextFormat::default());
    rows.matches
        .as_ref()
        .ok_or("expected search matches")?
        .mark_line(&mut job, last);
    assert!(
        job.sections
            .iter()
            .any(|section| section.format.background != egui::Color32::TRANSPARENT),
        "the visible match is marked"
    );
    Ok(())
}

#[test]
fn row_view_scroll_resets_for_another_record_and_stays_for_a_mode_switch() -> Result<(), String> {
    let ctx = egui::Context::default();
    let mut cache = BodyViewCache::default();
    let query = Query {
        generation: 1,
        terms: http_inspector_app::analysis::search::TextTerms::single(
            http_inspector_app::analysis::search::Matcher::new(
                "NEEDLE",
                http_inspector_app::analysis::search::MatchOptions::default(),
            )
            .map_err(|e| e.to_string())?,
        ),
        scope: http_inspector_app::analysis::search::SearchScope::All,
    };
    let mut body = "plain row of text 0123456789\n".repeat(2_000);
    body.push_str("last NEEDLE row");
    let laid_out = |cache: &BodyViewCache| match &cache.response.shown {
        Some(Content::Rows(rows)) => Ok(rows.laid_out_rows.clone()),
        _ => Err("expected a row view".to_owned()),
    };
    // Moving to the match scrolls record 40 near its end.
    let searched = BodySource {
        search: Some(&query),
        ..source(40, body.as_bytes())
    };
    run(&mut cache, &ctx, &searched, ViewMode::Raw);
    run(&mut cache, &ctx, &searched, ViewMode::Raw);
    assert!(laid_out(&cache)?.start > 1_000);

    // The same body in another mode keeps its position.
    let plain = source(40, body.as_bytes());
    run(&mut cache, &ctx, &plain, ViewMode::Pretty);
    run(&mut cache, &ctx, &plain, ViewMode::Pretty);
    assert!(laid_out(&cache)?.start > 1_000);

    // Another record opens at the top.
    let other = source(41, body.as_bytes());
    run(&mut cache, &ctx, &other, ViewMode::Pretty);
    run(&mut cache, &ctx, &other, ViewMode::Pretty);
    assert_eq!(laid_out(&cache)?.start, 0);

    // Coming back to record 40 opens it at the top as well.
    run(&mut cache, &ctx, &plain, ViewMode::Pretty);
    run(&mut cache, &ctx, &plain, ViewMode::Pretty);
    assert_eq!(laid_out(&cache)?.start, 0);
    Ok(())
}
