use super::*;
use crate::ui::style::tokens::Category;

#[test]
fn status_text_meets_aa_on_all_widget_backgrounds() {
    for theme in [Theme::Light, Theme::Dark] {
        let palette = Palette::for_theme(theme);
        let visuals = visuals(theme);
        for foreground in [
            palette.text,
            palette.secondary,
            visuals.text_color(),
            visuals.weak_text_color(),
            visuals.hyperlink_color,
            // egui draws selected text and selected rows in this color.
            visuals.selection.stroke.color,
        ] {
            assert_readable(theme, foreground);
        }
        let tokens = ThemeTokens::for_theme(theme);
        let syntax = SyntaxPalette::for_theme(theme);
        for foreground in [
            syntax.key,
            syntax.string,
            syntax.number,
            syntax.literal,
            syntax.punctuation,
            syntax.tag,
            syntax.comment,
            palette.warning,
            palette.error,
            tokens.category(Category::BlueSlate),
            tokens.category(Category::Teal),
            tokens.category(Category::Indigo),
            tokens.category(Category::Ochre),
        ] {
            assert_readable_on_data(theme, foreground);
        }
    }
}

#[test]
fn marks_meet_three_to_one_on_every_surface() {
    // Dots, ticks, waterfall bars, and focus rings are non-text contrast (WCAG 1.4.11).
    for theme in [Theme::Light, Theme::Dark] {
        let tokens = ThemeTokens::for_theme(theme);
        for mark in [
            tokens.accent.primary,
            tokens.accent.secondary,
            tokens.status.ok,
            tokens.status.warn,
            tokens.status.error,
            tokens.text.primary,
            tokens.text.secondary,
            tokens.category(Category::Gray),
        ] {
            assert_contrast(theme, mark, &text_backgrounds(theme), 3.0);
        }
    }
}

#[test]
fn workbench_shell_combinations_meet_contrast() {
    use super::super::tokens::contrast_ratio;
    for theme in [Theme::Light, Theme::Dark] {
        let tokens = ThemeTokens::for_theme(theme);
        let surfaces = tokens.surfaces;
        // The filter magnifier is an inactive icon in `text.muted`
        // (non-text, 3:1) on the input surface.
        let icon = contrast_ratio(tokens.text.muted, surfaces.input);
        assert!(icon >= 3.0, "{theme:?}: magnifier {icon}");
        // The short error at the right end of an input is text.
        let error = contrast_ratio(tokens.status.error, surfaces.input);
        assert!(error >= 4.5, "{theme:?}: input error {error}");
        // Tab and toggle bars on chrome, and on the selected segment.
        for background in [surfaces.chrome, surfaces.chrome.blend(surfaces.selected)] {
            let bar = contrast_ratio(tokens.accent.primary, background);
            assert!(bar >= 3.0, "{theme:?}: active bar {bar}");
        }
        // Focus rings around inputs, tabs, and segments.
        for background in [surfaces.chrome, surfaces.input, surfaces.pane] {
            let ring = contrast_ratio(tokens.accent.secondary, background);
            assert!(ring >= 3.0, "{theme:?}: focus ring {ring}");
        }
        // Text on the selected and hovered segments and Ghost buttons.
        for background in [
            surfaces.chrome.blend(surfaces.selected),
            surfaces.chrome.blend(surfaces.hover),
        ] {
            for text in [tokens.text.primary, tokens.text.secondary] {
                let ratio = contrast_ratio(text, background);
                assert!(
                    ratio >= 4.5,
                    "{theme:?}: {text:?} on {background:?}: {ratio}"
                );
            }
        }
    }
}

#[test]
fn inspector_combinations_meet_contrast() {
    use super::super::tokens::contrast_ratio;
    for theme in [Theme::Light, Theme::Dark] {
        let tokens = ThemeTokens::for_theme(theme);
        let pane = tokens.surfaces.pane;
        let matched = pane.blend(tokens.surfaces.cross_highlight);
        let colors = MatchColors::for_theme(theme);
        // Search matches: text on the cross-highlight background, and
        // the underline of the current match (non-text, 3:1).
        let text = contrast_ratio(colors.text, matched);
        assert!(text >= 4.5, "{theme:?}: match text {text}");
        let underline = contrast_ratio(colors.current, matched);
        assert!(underline >= 3.0, "{theme:?}: current match {underline}");
        // Line numbers, chevrons, and inactive graph edges in `text.muted`
        // on the pane and menu (`elevated`), the uses D8 allows it.
        for background in [pane, tokens.surfaces.elevated] {
            let muted = contrast_ratio(tokens.text.muted, background);
            assert!(muted >= 3.0, "{theme:?}: muted on {background:?} {muted}");
        }
        // The active path of the relationship graph.
        let active = contrast_ratio(tokens.accent.primary, pane);
        assert!(active >= 3.0, "{theme:?}: active path {active}");
        // Syntax colors are picked from the category and text tokens.
        let syntax = SyntaxPalette::for_theme(theme);
        assert_eq!(syntax.key, tokens.category(Category::BlueSlate));
        assert_eq!(syntax.string, tokens.category(Category::Indigo));
        assert_eq!(syntax.number, tokens.category(Category::Ochre));
        assert_eq!(syntax.punctuation, tokens.text.secondary);
    }
}

#[test]
fn scrollbars_float_with_an_opaque_thumb_and_no_track() {
    let scroll = scroll_style();
    assert!(scroll.floating);
    assert!((scroll.bar_width - Layout::SCROLLBAR_WIDTH).abs() < f32::EPSILON);
    assert!((scroll.floating_width - Layout::SCROLLBAR_WIDTH).abs() < f32::EPSILON);
    assert!(scroll.dormant_background_opacity.abs() < f32::EPSILON);
    assert!(scroll.interact_background_opacity.abs() < f32::EPSILON);
    assert!((scroll.dormant_handle_opacity - 1.0).abs() < f32::EPSILON);
    assert!((scroll.interact_handle_opacity - 1.0).abs() < f32::EPSILON);
    // The thumb and checkbox boxes are opaque in every state and change
    // under the pointer.
    for theme in [Theme::Light, Theme::Dark] {
        let widgets = visuals(theme).widgets;
        let tokens = ThemeTokens::for_theme(theme);
        assert_eq!(widgets.inactive.bg_fill, tokens.borders.control);
        for state in [widgets.hovered, widgets.active] {
            assert_eq!(state.bg_fill, tokens.text.muted, "{theme:?}");
            assert_eq!(state.bg_fill.a(), u8::MAX);
        }
        // The thumb under the pointer, and the check mark on a hovered
        // box, stay visible (non-text 3:1).
        let pane = tokens.surfaces.pane;
        let thumb = super::super::tokens::contrast_ratio(tokens.text.muted, pane);
        assert!(thumb >= 3.0, "{theme:?}: hovered thumb {thumb}");
        let mark = super::super::tokens::contrast_ratio(
            widgets.hovered.fg_stroke.color,
            tokens.text.muted,
        );
        assert!(mark >= 3.0, "{theme:?}: check mark on hover {mark}");
    }
}

#[test]
fn success_is_never_a_text_color() {
    for theme in [Theme::Light, Theme::Dark] {
        let palette = Palette::for_theme(theme);
        assert_eq!(palette.status(Some(Tone::Success)), palette.text);
        assert_eq!(palette.status(None), palette.text);
        assert_eq!(palette.status(Some(Tone::Danger)), palette.error);
    }
}

#[test]
fn invalid_settings_use_system() {
    assert_eq!(parse("invalid"), egui::ThemePreference::System);
    assert_eq!(parse(""), egui::ThemePreference::System);
    assert_eq!(parse("Light\n"), egui::ThemePreference::Light);
}

#[test]
fn selection_survives_restart() -> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("theme");
    for (preference, expected) in [
        (egui::ThemePreference::System, "System\n"),
        (egui::ThemePreference::Light, "Light\n"),
        (egui::ThemePreference::Dark, "Dark\n"),
    ] {
        save_theme(&path, preference)?;
        let saved = std::fs::read_to_string(&path)?;
        assert_eq!(saved, expected);
        assert_eq!(parse(&saved), preference);
    }
    Ok(())
}
