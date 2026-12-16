use super::*;

#[test]
fn grid_counts_whole_cells_and_keeps_one() {
    let metrics = CellMetrics {
        width: 7.0,
        height: 15.0,
    };
    let size = metrics.grid(egui::vec2(700.0, 150.0));
    assert_eq!((size.rows(), size.cols()), (10, 100));
    let size = metrics.grid(egui::vec2(6.0, 14.9));
    assert_eq!((size.rows(), size.cols()), (1, 1));
    let size = metrics.grid(egui::vec2(706.9, 164.0));
    assert_eq!((size.rows(), size.cols()), (10, 100));
}

fn render(draw: impl Fn(&Canvas<'_>)) -> Vec<egui::Shape> {
    let context = egui::Context::default();
    context.set_theme(egui::Theme::Dark);
    let mut output = context.run_ui(egui::RawInput::default(), |ui| {
        draw(&Canvas {
            ui,
            rect: ui.max_rect(),
            metrics: CellMetrics {
                width: 8.0,
                height: 16.0,
            },
            palette: Palette::of(ui),
        });
    });
    output.textures_delta.clear();
    output.shapes.into_iter().map(|shape| shape.shape).collect()
}

#[test]
fn missing_marks_fit_one_cell_and_keep_color_and_weight() -> Result<(), &'static str> {
    for (mark, width, check) in [
        ("✔", StrokeWidth::ICON, true),
        ("✘", StrokeWidth::ICON, false),
        ("✓", StrokeWidth::STRUCTURAL, true),
        ("✗", StrokeWidth::STRUCTURAL, false),
    ] {
        let color = Palette::for_theme(egui::Theme::Dark).warning;
        let shapes = render(|canvas| canvas.text(1, 2, mark, color));
        let [
            egui::Shape::LineSegment {
                points: [a, b],
                stroke,
            },
            egui::Shape::LineSegment {
                points: [c, d],
                stroke: second,
            },
        ] = shapes.as_slice()
        else {
            return Err("expected two strokes for the missing glyph");
        };
        assert_eq!(*stroke, egui::Stroke::new(width, color));
        assert_eq!(stroke, second);
        let cell = egui::Rect::from_min_max(egui::pos2(16.0, 16.0), egui::pos2(24.0, 32.0));
        for point in [a, b, c, d] {
            assert!(cell.shrink(width / 2.0).contains(*point));
        }
        if check {
            assert_eq!(b, c);
            assert!(a.x < b.x && b.x < d.x && d.y < a.y && a.y < b.y);
        } else {
            assert!(a.x < b.x && a.y < b.y && c.x < d.x && c.y > d.y);
            assert_eq!(a.lerp(*b, 0.5), cell.center());
            assert_eq!(c.lerp(*d, 0.5), cell.center());
        }
    }
    Ok(())
}

#[test]
fn other_text_uses_the_original_glyphs() {
    for text in ["abc", "A", "한", "✔\u{fe0e}", "✓✗"] {
        let shapes = render(|canvas| canvas.text(0, 0, text, canvas.palette.text));
        assert!(
            matches!(shapes.as_slice(), [egui::Shape::Text(drawn)] if drawn.galley.text() == text)
        );
    }
}

#[test]
fn marks_keep_the_shell_text_and_use_ansi_and_cursor_colors() {
    let mut parser = vt100::Parser::default();
    parser.process("\x1b[31m✔\x1b[7m✘\r".as_bytes());
    let screen = parser.screen();
    let shapes = render(|canvas| {
        canvas.row(screen, 0, 2);
        canvas.cursor(screen, true);
    });
    let colors: Vec<_> = shapes
        .iter()
        .filter_map(|shape| match shape {
            egui::Shape::LineSegment { stroke, .. } => Some(stroke.color),
            _ => None,
        })
        .collect();
    let palette = Palette::for_theme(egui::Theme::Dark);
    let pane = palette.surfaces.pane;
    assert_eq!(
        colors,
        [palette.error, palette.error, pane, pane, pane, pane]
    );
    assert_eq!(screen.contents(), "✔✘");
}

#[test]
fn cursor_covers_the_whole_character_on_either_half() -> Result<(), &'static str> {
    for (input, start, width, glyph) in [
        ("A한B\r", 0u16, 1u16, "A"),
        ("A한B\r\x1b[1C", 1, 2, "한"),
        ("A한B\r\x1b[2C", 1, 2, "한"),
        ("A한B", 4, 1, ""),
        ("\x1b[79G한", 78, 2, "한"),
        ("\x1b[80GA", 79, 1, "A"),
    ] {
        let mut parser = vt100::Parser::default();
        parser.process(input.as_bytes());
        let rect = egui::Rect::from_min_size(
            egui::pos2(f32::from(start) * 8.0, 0.0),
            egui::vec2(f32::from(width) * 8.0, 16.0),
        );
        for focused in [true, false] {
            let shapes = render(|canvas| canvas.cursor(parser.screen(), focused));
            let [egui::Shape::Rect(cursor), overlay @ ..] = shapes.as_slice() else {
                return Err("missing cursor");
            };
            assert_eq!(cursor.rect, rect);
            if focused && !glyph.is_empty() {
                assert!(
                    matches!(overlay, [egui::Shape::Text(text)] if text.pos == rect.min && text.galley.text() == glyph)
                );
            } else {
                assert_eq!(overlay, []);
            }
        }
    }
    Ok(())
}
