//! Raw theme colors: surface, text, accent, status, syntax, and category tokens
//! per theme, plus the [`Tone`] and [`Category`] choices widgets pick from.

#![expect(
    clippy::disallowed_methods,
    reason = "design tokens define raw theme colors"
)]

use eframe::egui::{Color32, Theme};

/// Syntax colors of a body view, picked from the category and text tokens
/// so that no screen defines its own hue (D6, D9). Each one keeps 4.5:1 on
/// the data surfaces (D7, D8). Color only adds to cues already in the text:
/// keys end with `:` or `=`, strings and attribute values keep their quotes,
/// tags keep their angle brackets, namespace prefixes end with `:`, entities
/// keep `&` and `;`, `CDATA` and instructions keep their `<![CDATA[` and `<?`
/// delimiters, and comments are also italic.
#[derive(Clone, Copy, Debug)]
pub(crate) struct SyntaxPalette {
    pub(crate) key: Color32,
    pub(crate) string: Color32,
    pub(crate) number: Color32,
    pub(crate) literal: Color32,
    pub(crate) punctuation: Color32,
    pub(crate) tag: Color32,
    pub(crate) comment: Color32,
}

impl SyntaxPalette {
    /// Keys and tags in Cat-1, strings in Cat-3, numbers and literals in
    /// Cat-4, as in the approved workbench concept; punctuation and comments
    /// in `text.secondary` because `text.muted` is not a text color (D8).
    pub(crate) const fn for_theme(theme: Theme) -> Self {
        let tokens = ThemeTokens::for_theme(theme);
        Self {
            key: tokens.category(Category::BlueSlate),
            string: tokens.category(Category::Indigo),
            number: tokens.category(Category::Ochre),
            literal: tokens.category(Category::Ochre),
            punctuation: tokens.text.secondary,
            tag: tokens.category(Category::BlueSlate),
            comment: tokens.text.secondary,
        }
    }
}

/// How search matches look in laid-out text: every match on the
/// `surfaces.cross_highlight` background with no border (D24), its text in
/// `text.primary` because category and status colors are not read on that
/// background (D8), and the match the user moved to underlined in
/// `accent.secondary`, the focus color (D3).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct MatchColors {
    pub(crate) background: Color32,
    pub(crate) text: Color32,
    pub(crate) current: Color32,
}

impl MatchColors {
    pub(crate) const fn for_theme(theme: Theme) -> Self {
        let tokens = ThemeTokens::for_theme(theme);
        Self {
            background: tokens.surfaces.cross_highlight,
            text: tokens.text.primary,
            current: tokens.accent.secondary,
        }
    }
}

/// Surface colors from the base canvas up to popups.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Surfaces {
    /// The lowest canvas and inactive areas.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "The base canvas shows only between docked panes, which the shell step adds"
        )
    )]
    pub(crate) base: Color32,
    /// Main work panes: the request table, details, raw viewers, graphs.
    pub(crate) pane: Color32,
    /// Toolbar, panel headers, table headers, and the status bar.
    pub(crate) chrome: Color32,
    /// Drop-downs, tooltips, popups, and outline buttons.
    pub(crate) elevated: Color32,
    /// Text inputs: `base` in the dark theme and `elevated` in the light one.
    pub(crate) input: Color32,
    /// Rows, buttons, and tree items under the pointer (translucent).
    pub(crate) hover: Color32,
    /// Selected rows and toggles that are on (translucent).
    pub(crate) selected: Color32,
    /// Items related to the selection in another pane, and ranges in raw
    /// viewers (translucent).
    pub(crate) cross_highlight: Color32,
}

/// Hairline colors.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Borders {
    /// Pane borders, toolbar and status bar edges, and the line under table
    /// headers.
    pub(crate) structural: Color32,
    /// Table row lines, tree guides, and gutter edges.
    pub(crate) subtle: Color32,
    /// Inputs, selects, outline buttons, and scrollbar thumbs.
    pub(crate) control: Color32,
}

/// Text colors from the strongest to the weakest.
#[derive(Clone, Copy, Debug)]
pub(crate) struct TextColors {
    /// Data values, active tabs, body text, and selected rows.
    pub(crate) primary: Color32,
    /// Column headers, labels, hosts, and status bar metadata.
    pub(crate) secondary: Color32,
    /// Below 4.5:1 on some surfaces: inactive icons, key-value colons, line
    /// number gutters, and hints of inputs that have their own label.
    pub(crate) muted: Color32,
    /// Text of disabled controls.
    #[expect(
        dead_code,
        reason = "egui dims disabled controls itself; the token is kept for custom widgets"
    )]
    pub(crate) disabled: Color32,
}

/// Point colors. Never used for text: see `docs/ui-design-system.md`, "대비".
#[derive(Clone, Copy, Debug)]
pub(crate) struct Accents {
    /// Selection bars, bars of toggles that are on, active paths, chart lines.
    pub(crate) primary: Color32,
    /// Focus rings, cross highlights, and splitter hover.
    pub(crate) secondary: Color32,
}

/// State colors.
#[derive(Clone, Copy, Debug)]
pub(crate) struct StatusColors {
    /// Connected or running. Dots only, never text.
    pub(crate) ok: Color32,
    /// 4xx responses, cancellations, and delays.
    pub(crate) warn: Color32,
    /// 5xx responses, failed connections, and a stopped proxy.
    pub(crate) error: Color32,
}

/// Colors of the one primary action button of a screen.
#[derive(Clone, Copy, Debug)]
pub(crate) struct PrimaryAction {
    pub(crate) fill: Color32,
    pub(crate) text: Color32,
    pub(crate) stroke: Color32,
}

/// Every raw color of one theme.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ThemeTokens {
    pub(crate) surfaces: Surfaces,
    pub(crate) borders: Borders,
    pub(crate) text: TextColors,
    pub(crate) accent: Accents,
    pub(crate) status: StatusColors,
    pub(crate) primary_action: PrimaryAction,
    /// Colors of [`Category`], in declaration order.
    categories: [Color32; 5],
}

const DARK: ThemeTokens = ThemeTokens {
    surfaces: Surfaces {
        base: Color32::from_rgb(0x0B, 0x10, 0x17),
        pane: Color32::from_rgb(0x0F, 0x16, 0x20),
        chrome: Color32::from_rgb(0x14, 0x1D, 0x29),
        elevated: Color32::from_rgb(0x1A, 0x25, 0x34),
        input: Color32::from_rgb(0x0B, 0x10, 0x17),
        // rgba(148,163,184,0.08), rgba(45,212,191,0.10), rgba(56,189,248,0.18)
        hover: Color32::from_rgba_unmultiplied_const(148, 163, 184, 20),
        selected: Color32::from_rgba_unmultiplied_const(45, 212, 191, 26),
        cross_highlight: Color32::from_rgba_unmultiplied_const(56, 189, 248, 46),
    },
    borders: Borders {
        structural: Color32::from_rgb(0x1E, 0x2A, 0x3B),
        subtle: Color32::from_rgb(0x16, 0x20, 0x2E),
        control: Color32::from_rgb(0x27, 0x36, 0x4B),
    },
    text: TextColors {
        primary: Color32::from_rgb(0xE2, 0xE8, 0xF0),
        secondary: Color32::from_rgb(0x94, 0xA3, 0xB8),
        muted: Color32::from_rgb(0x64, 0x74, 0x8B),
        disabled: Color32::from_rgb(0x47, 0x55, 0x69),
    },
    accent: Accents {
        primary: Color32::from_rgb(0x2D, 0xD4, 0xBF),
        secondary: Color32::from_rgb(0x38, 0xBD, 0xF8),
    },
    status: StatusColors {
        ok: Color32::from_rgb(0x34, 0xD3, 0x99),
        warn: Color32::from_rgb(0xD9, 0xA0, 0x5B),
        error: Color32::from_rgb(0xE0, 0x6C, 0x75),
    },
    primary_action: PrimaryAction {
        fill: Color32::from_rgb(0x13, 0x4E, 0x4A),
        text: Color32::from_rgb(0x5E, 0xEA, 0xD4),
        // #2DD4BF40
        stroke: Color32::from_rgba_unmultiplied_const(0x2D, 0xD4, 0xBF, 0x40),
    },
    categories: [
        Color32::from_rgb(0x7D, 0xD3, 0xFC),
        Color32::from_rgb(0x5E, 0xEA, 0xD4),
        Color32::from_rgb(0xA5, 0xB4, 0xFC),
        Color32::from_rgb(0xD4, 0xA3, 0x73),
        Color32::from_rgb(0x94, 0xA3, 0xB8),
    ],
};

const LIGHT: ThemeTokens = ThemeTokens {
    surfaces: Surfaces {
        base: Color32::from_rgb(0xF4, 0xF6, 0xF9),
        pane: Color32::from_rgb(0xFF, 0xFF, 0xFF),
        chrome: Color32::from_rgb(0xEE, 0xF2, 0xF6),
        elevated: Color32::from_rgb(0xFF, 0xFF, 0xFF),
        input: Color32::from_rgb(0xFF, 0xFF, 0xFF),
        // rgba(15,23,42,0.04), rgba(13,148,136,0.08), rgba(2,132,199,0.14)
        hover: Color32::from_rgba_unmultiplied_const(15, 23, 42, 10),
        selected: Color32::from_rgba_unmultiplied_const(13, 148, 136, 20),
        cross_highlight: Color32::from_rgba_unmultiplied_const(2, 132, 199, 36),
    },
    borders: Borders {
        structural: Color32::from_rgb(0xD5, 0xDD, 0xE7),
        subtle: Color32::from_rgb(0xE6, 0xEC, 0xF2),
        control: Color32::from_rgb(0xC4, 0xCF, 0xDC),
    },
    text: TextColors {
        primary: Color32::from_rgb(0x0F, 0x17, 0x2A),
        secondary: Color32::from_rgb(0x47, 0x55, 0x69),
        muted: Color32::from_rgb(0x84, 0x94, 0xA7),
        disabled: Color32::from_rgb(0xB0, 0xBC, 0xCB),
    },
    accent: Accents {
        primary: Color32::from_rgb(0x0D, 0x94, 0x88),
        secondary: Color32::from_rgb(0x02, 0x84, 0xC7),
    },
    status: StatusColors {
        ok: Color32::from_rgb(0x05, 0x96, 0x69),
        warn: Color32::from_rgb(0xB4, 0x53, 0x09),
        error: Color32::from_rgb(0xBE, 0x12, 0x3C),
    },
    primary_action: PrimaryAction {
        fill: Color32::from_rgb(0x0F, 0x76, 0x6E),
        text: Color32::from_rgb(0xFF, 0xFF, 0xFF),
        stroke: Color32::TRANSPARENT,
    },
    categories: [
        Color32::from_rgb(0x03, 0x69, 0xA1),
        Color32::from_rgb(0x0F, 0x76, 0x6E),
        Color32::from_rgb(0x43, 0x38, 0xCA),
        Color32::from_rgb(0x9A, 0x63, 0x24),
        Color32::from_rgb(0x64, 0x74, 0x8B),
    ],
};

impl ThemeTokens {
    pub(crate) const fn for_theme(theme: Theme) -> Self {
        match theme {
            Theme::Light => LIGHT,
            Theme::Dark => DARK,
        }
    }

    /// Color of `category`, for text or a 6px dot only.
    pub(crate) const fn category(&self, category: Category) -> Color32 {
        let [blue_slate, teal, indigo, ochre, gray] = self.categories;
        match category {
            Category::BlueSlate => blue_slate,
            Category::Teal => teal,
            Category::Indigo => indigo,
            Category::Ochre => ochre,
            Category::Gray => gray,
        }
    }
}

/// A data category without a good or bad meaning, such as an edge kind of
/// the relationship graph. `Gray` is for dots only.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Category {
    BlueSlate,
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "Syntax colors use Cat-1, Cat-3, and Cat-4; Cat-2 stays a specified category"
        )
    )]
    Teal,
    Indigo,
    Ochre,
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "Cool gray is reserved for dots, which arrive with the shell step"
        )
    )]
    Gray,
}

/// Meaning of an exception or state change. Normal states have no tone and
/// use the default text color. Text always states the same meaning, so the
/// tone only reinforces it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Tone {
    /// Connected or running: dots only.
    Success,
    /// Needs attention: 4xx, cancelled, incomplete.
    Warning,
    /// Failure: 5xx, failed connections and tunnels, a stopped proxy.
    Danger,
}

impl Tone {
    pub(crate) const fn color(self, theme: Theme) -> Color32 {
        let status = ThemeTokens::for_theme(theme).status;
        match self {
            Self::Success => status.ok,
            Self::Warning => status.warn,
            Self::Danger => status.error,
        }
    }
}

/// WCAG 2 contrast ratio between two opaque colors.
#[cfg(test)]
pub(crate) fn contrast_ratio(foreground: Color32, background: Color32) -> f64 {
    fn luminance(color: Color32) -> f64 {
        let linear = |channel: u8| {
            let value = f64::from(channel) / 255.0;
            if value <= 0.04045 {
                value / 12.92
            } else {
                ((value + 0.055) / 1.055).powf(2.4)
            }
        };
        0.0722_f64.mul_add(
            linear(color.b()),
            0.7152_f64.mul_add(linear(color.g()), 0.2126 * linear(color.r())),
        )
    }
    let a = luminance(foreground);
    let b = luminance(background);
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn surfaces_step_up_from_base_to_elevated_in_the_dark_theme() {
        // Dark surfaces get lighter as they rise, so each tier is visibly
        // distinct from the one below.
        let dark = ThemeTokens::for_theme(Theme::Dark).surfaces;
        let tiers = [dark.base, dark.pane, dark.chrome, dark.elevated];
        assert!(tiers.windows(2).all(|pair| match pair {
            [lower, upper] => lower.g() < upper.g(),
            _ => false,
        }));
    }

    #[test]
    fn translucent_surfaces_keep_the_specified_opacity() {
        // round(opacity × 255), from `docs/ui-design-system.md`.
        for (theme, expected) in [(Theme::Dark, [20, 26, 46]), (Theme::Light, [10, 20, 36])] {
            let surfaces = ThemeTokens::for_theme(theme).surfaces;
            let alphas = [
                surfaces.hover.a(),
                surfaces.selected.a(),
                surfaces.cross_highlight.a(),
            ];
            assert_eq!(alphas, expected, "{theme:?}");
        }
    }

    #[test]
    fn primary_action_text_meets_aa_on_its_fill() {
        for theme in [Theme::Light, Theme::Dark] {
            let action = ThemeTokens::for_theme(theme).primary_action;
            let contrast = contrast_ratio(action.text, action.fill);
            assert!(contrast >= 4.5, "{theme:?}: {contrast}");
        }
        // The light button has no outline; the dark one has a faint teal one.
        let dark = ThemeTokens::for_theme(Theme::Dark).primary_action.stroke;
        let light = ThemeTokens::for_theme(Theme::Light).primary_action.stroke;
        assert_eq!((dark.a(), light.a()), (0x40, 0));
    }
}
