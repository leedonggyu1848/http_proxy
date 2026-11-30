use super::*;
use crate::ui::style::theme::{Palette, Theme};

#[test]
fn splits_layout_into_lines_with_their_colors() {
    let ctx = egui::Context::default();
    let mut styled = Styled::default();
    styled.push("/* a\r\nb */", TokenKind::Comment);
    styled.push("\n\nc", TokenKind::Text);
    let palette = SyntaxPalette::for_theme(Theme::Light);
    let lines = line_jobs(
        &ctx,
        &styled,
        &palette,
        Palette::for_theme(Theme::Light).text,
        &crate::ui::style::fonts::code(),
    );
    let texts: Vec<_> = lines.iter().map(|line| line.text.as_str()).collect();
    assert_eq!(texts, ["/* a", "b */", "", "c"]);
    assert!(
        lines
            .get(1)
            .and_then(|line| line.sections.first())
            .is_some_and(|section| section.format.italics)
    );
}

#[test]
fn layout_keeps_text_and_marks_comments() {
    let ctx = egui::Context::default();
    let mut styled = Styled::default();
    styled.push("<!-- a -->", TokenKind::Comment);
    styled.push(" b", TokenKind::Text);
    let palette = SyntaxPalette::for_theme(Theme::Dark);
    let job = layout_job(
        &ctx,
        &styled,
        &palette,
        Palette::for_theme(Theme::Dark).text,
        &crate::ui::style::fonts::code(),
    );
    assert_eq!(job.text, "<!-- a --> b");
    assert_eq!(job.sections.len(), 2);
    assert!(
        job.sections
            .first()
            .is_some_and(|section| section.format.italics)
    );
    assert_eq!(
        job.sections.get(1).map(|section| section.format.color),
        Some(Palette::for_theme(Theme::Dark).text)
    );
}

fn char_x(galley: &egui::Galley, text: &str, needle: &str) -> Result<f32, String> {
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

#[test]
fn aligns_multiline_continuation_glyphs_to_value_column_without_changing_text() -> Result<(), String>
{
    let ctx = egui::Context::default();
    let palette = SyntaxPalette::for_theme(Theme::Light);
    let font = crate::ui::style::fonts::code_large();
    let mut result: Result<(), String> = Ok(());

    let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
        result = (|| {
            let mut styled = Styled::default();
            styled.push("    <메모>", TokenKind::Tag);
            styled.push_multiline("첫째줄\n\n둘째줄\r\n셋째줄", TokenKind::Text, "    <메모>");
            styled.push("</메모>\n    <next>ok</next>", TokenKind::Tag);

            let job = layout_job(
                ui.ctx(),
                &styled,
                &palette,
                Palette::for_theme(Theme::Light).text,
                &font,
            );
            assert_eq!(job.text, styled.text());

            let galley = ui.fonts_mut(|fonts| fonts.layout_job(job));
            let x1 = char_x(&galley, styled.text(), "첫째줄")?;
            let x2 = char_x(&galley, styled.text(), "둘째줄")?;
            let x3 = char_x(&galley, styled.text(), "셋째줄")?;
            let x_next = char_x(&galley, styled.text(), "<next>")?;

            assert!(
                x1 > x_next,
                "value {x1} should be right of next tag {x_next}"
            );
            assert!((x1 - x2).abs() < 0.5, "x1={x1}, x2={x2}");
            assert!((x1 - x3).abs() < 0.5, "x1={x1}, x3={x3}");

            let lines = line_jobs(
                ui.ctx(),
                &styled,
                &palette,
                Palette::for_theme(Theme::Light).text,
                &font,
            );
            let line_texts: Vec<_> = lines.iter().map(|line| line.text.as_str()).collect();
            assert_eq!(
                line_texts,
                [
                    "    <메모>첫째줄",
                    "",
                    "둘째줄",
                    "셋째줄</메모>",
                    "    <next>ok</next>",
                ]
            );
            let first_line = lines.first().ok_or("missing line 0")?;
            let second_line = lines.get(2).ok_or("missing line 2")?;
            let third_line = lines.get(3).ok_or("missing line 3")?;
            let g0 = ui.fonts_mut(|fonts| fonts.layout_job(first_line.clone()));
            let g2 = ui.fonts_mut(|fonts| fonts.layout_job(second_line.clone()));
            let g3 = ui.fonts_mut(|fonts| fonts.layout_job(third_line.clone()));
            let first_x = char_x(&g0, &first_line.text, "첫째줄")?;
            let second_x = char_x(&g2, &second_line.text, "둘째줄")?;
            let third_x = char_x(&g3, &third_line.text, "셋째줄")?;
            assert!((first_x - second_x).abs() < 0.5, "{first_x} vs {second_x}");
            assert!((first_x - third_x).abs() < 0.5, "{first_x} vs {third_x}");
            Ok(())
        })();
    });
    output.textures_delta.clear();
    result
}
