use super::*;

#[test]
fn each_level_indents_by_the_tree_indent() {
    assert!((content_left(1) - content_left(0) - Layout::TREE_INDENT).abs() < f32::EPSILON);
    assert!(
        (content_left(0) - (Space::SM + Layout::CHEVRON_SIZE + Space::XS)).abs() < f32::EPSILON
    );
    assert!(
        (content_left(MAX_INDENT + 10) - content_left(MAX_INDENT)).abs() < f32::EPSILON,
        "very deep rows stop indenting"
    );
}

#[test]
fn rows_are_tree_height_and_report_expansion() -> Result<(), Box<dyn std::error::Error>> {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut rects = Vec::new();
    let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
        for (depth, disclosure) in [(0, Disclosure::Open), (1, Disclosure::Leaf)] {
            let shown = row(
                ui,
                TreeRow::new(depth, "row")
                    .disclosure(disclosure)
                    .clickable(),
                |ui| {
                    ui.label("text");
                },
            );
            rects.push(shown.response.rect);
        }
    });
    output.textures_delta.clear();
    for rect in &rects {
        assert!(
            (rect.height() - Layout::TREE_ROW_HEIGHT).abs() < 0.5,
            "{rect:?}"
        );
    }
    let [first, second] = rects.as_slice() else {
        return Err("expected two rows".into());
    };
    assert!(
        (second.top() - first.bottom()).abs() < 0.5,
        "rows meet without a gap"
    );
    let tree = output
        .platform_output
        .accesskit_update
        .ok_or("missing accessibility tree")?;
    let mut items: Vec<_> = tree
        .nodes
        .iter()
        .filter(|(_, node)| node.role() == egui::Role::TreeItem)
        .map(|(_, node)| node.is_expanded())
        .collect();
    items.sort_unstable();
    assert_eq!(items, [None, Some(true)]);
    Ok(())
}

/// Rows of the painted galley whose text is `text`, as strings.
fn painted_rows(shapes: &[egui::epaint::ClippedShape], text: &str) -> Vec<(String, f32)> {
    shapes
        .iter()
        .filter_map(|clipped| match &clipped.shape {
            egui::Shape::Text(shape) if shape.galley.text() == text => Some(shape),
            _ => None,
        })
        .flat_map(|shape| {
            shape.galley.rows.iter().map(|row| {
                let line: String = row.row.glyphs.iter().map(|glyph| glyph.chr).collect();
                (line, shape.pos.x + row.rect().right())
            })
        })
        .collect()
}

#[test]
fn values_wrap_at_spaces_and_long_tokens_stay_in_the_column() {
    const SPACED: &str = "Failed at Tunnel relay: Connection reset by peer (os error 104)";
    const TOKEN: &str = "span-0123456789abcdefspan0123456789abcdefspan0123456789abcdef";
    let ctx = egui::Context::default();
    let mut value_column = 0.0;
    let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
        ui.allocate_ui(egui::vec2(320.0, 400.0), |ui| {
            ui.set_width(320.0);
            for value in [SPACED, TOKEN] {
                key_value(
                    ui,
                    96.0,
                    "key",
                    egui::RichText::new(value).font(fonts::data()),
                );
            }
            value_column = ui.max_rect().right();
        });
    });
    output.textures_delta.clear();
    let spaced = painted_rows(&output.shapes, SPACED);
    assert!(spaced.len() > 1, "the value wraps: {spaced:?}");
    let mut consumed = 0;
    for (line, _) in &spaced {
        consumed += line.len();
        let next = SPACED.get(consumed..consumed + 1).unwrap_or(" ");
        let last = line.chars().last().unwrap_or(' ');
        assert!(
            last == ' ' || next == " ",
            "row {line:?} breaks inside a word"
        );
    }
    let token = painted_rows(&output.shapes, TOKEN);
    assert!(token.len() > 1, "a long token wraps: {token:?}");
    for (line, right) in &token {
        assert!(
            *right <= value_column + 0.5,
            "{line:?} runs past the column"
        );
    }
}
