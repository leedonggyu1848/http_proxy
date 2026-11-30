//! Design tokens of the docked workbench design system (Slate Navy & Muted
//! Teal): the spacing, corner, type, layout, and color scales every screen
//! draws from. Values follow `docs/ui-design-system.md`.
//!
//! Colors are raw values per theme. [`super::theme`] turns them into egui
//! visuals and the text [`super::theme::Palette`]; widgets pick a [`Tone`]
//! or a [`Category`] instead of a color so that meaning, not a hue, is
//! chosen at the call site.

mod colors;
mod layout;
mod scale;

pub(crate) use colors::*;
pub(crate) use layout::*;
pub(crate) use scale::*;
