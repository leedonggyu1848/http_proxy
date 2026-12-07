use super::*;
use crate::style::tokens::Category;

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
            tokens.category(Category::Plum),
        ] {
            assert_readable_on_data(theme, foreground);
        }
    }
}

#[test]
fn marks_meet_three_to_one_on_every_surface() {
    // Dots, ticks, and focus rings are non-text contrast (WCAG 1.4.11).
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
fn timeline_marks_and_ruler_text_meet_contrast() {
    use super::super::tokens::contrast_ratio;
    for theme in [Theme::Light, Theme::Dark] {
        let tokens = ThemeTokens::for_theme(theme);
        let selected = tokens.surfaces.pane.blend(tokens.surfaces.selected);
        for background in [tokens.surfaces.pane, selected] {
            for mark in [
                tokens.accent.primary,
                tokens.status.warn,
                tokens.status.error,
            ] {
                assert!(
                    contrast_ratio(mark, background) >= 3.0,
                    "{theme:?}: {mark:?}"
                );
            }
        }
        assert!(contrast_ratio(tokens.text.secondary, tokens.surfaces.base) >= 3.0);
        assert!(contrast_ratio(tokens.text.secondary, tokens.surfaces.chrome) >= 4.5);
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
        // The scrollbar thumb under the pointer, and the check mark on a
        // hovered box, stay visible (non-text 3:1).
        let widgets = visuals(theme).widgets;
        let thumb = contrast_ratio(tokens.text.muted, pane);
        assert!(thumb >= 3.0, "{theme:?}: hovered thumb {thumb}");
        let mark = contrast_ratio(widgets.hovered.fg_stroke.color, tokens.text.muted);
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
fn egui_conversion_round_trips() {
    for preference in [
        egui::ThemePreference::System,
        egui::ThemePreference::Light,
        egui::ThemePreference::Dark,
    ] {
        assert_eq!(to_egui(from_egui(preference)), preference);
    }
}
