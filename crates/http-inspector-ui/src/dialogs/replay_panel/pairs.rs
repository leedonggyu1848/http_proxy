//! Name/value pair tables for editing the query string, cookies, and
//! URL-encoded form bodies.

use super::pair_input_widths;
use crate::i18n::Language;
use crate::i18n::dialogs::replay::PairKind;
use crate::workbench::field::{self as input, Field};
use eframe::egui;
use http_inspector_app::exchange::http_semantics::urlencoded::{self, RawPair};

/// Preserves the complete target until a row changes and keeps the fragment for replay validation.
pub(super) fn edit_query(url: &mut String, edit: impl FnOnce(&mut String) -> bool) {
    let parts = urlencoded::split_target(url);
    let mut query = parts.query.unwrap_or_default().to_owned();
    if edit(&mut query) {
        let delimiter = if query.is_empty() { "" } else { "?" };
        *url = format!("{}{delimiter}{query}{}", parts.base, parts.fragment);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum PairSyntax {
    Cookie,
    UrlEncoded,
}

impl PairSyntax {
    pub(super) const fn joiner(self) -> &'static str {
        match self {
            Self::Cookie => "; ",
            Self::UrlEncoded => "&",
        }
    }

    pub(super) fn rows(self, text: &str) -> Vec<PairRow> {
        match self {
            Self::Cookie => text
                .split(';')
                .map(str::trim)
                .filter(|part| !part.is_empty())
                .map(RawPair::parse)
                .map(PairRow::from)
                .collect(),
            Self::UrlEncoded => urlencoded::raw_pairs(text).map(PairRow::from).collect(),
        }
    }
}

/// One row of a pair table. `raw` keeps the original text until the row is edited.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct PairRow {
    pub(super) enabled: bool,
    pub(super) name: String,
    pub(super) value: String,
    pub(super) raw: Option<String>,
}

/// Rows cached across frames so disabled rows and untouched text survive.
#[derive(Default)]
pub(super) struct PairTable {
    pub(super) source: Option<String>,
    pub(super) rows: Vec<PairRow>,
}

impl PairTable {
    /// Re-parses only when `text` changed outside the table.
    pub(super) fn sync(&mut self, text: &str, syntax: PairSyntax) {
        if self.source.as_deref() != Some(text) {
            self.rows = syntax.rows(text);
            self.source = Some(text.to_owned());
        }
    }

    /// Writes the rows back to `text`; call only after an edit.
    pub(super) fn apply(&mut self, text: &mut String, syntax: PairSyntax) {
        *text = join_pairs(&self.rows, syntax.joiner());
        self.source = Some(text.clone());
    }

    /// Shows the table and returns whether `text` was rewritten.
    pub(super) fn show(
        &mut self,
        ui: &mut egui::Ui,
        text: &mut String,
        syntax: PairSyntax,
        kind: PairKind,
        lang: Language,
    ) -> bool {
        self.sync(text, syntax);
        let text_labels = lang.replay();
        let add = match kind {
            PairKind::Header => text_labels.add_header,
            PairKind::Query => text_labels.add_parameter,
            PairKind::Cookie => text_labels.add_cookie,
            PairKind::Form => text_labels.add_field,
        };
        let changed = pair_rows(ui, &mut self.rows, kind, add, lang);
        if changed {
            self.apply(text, syntax);
        }
        changed
    }
}

fn pair_rows(
    ui: &mut egui::Ui,
    rows: &mut Vec<PairRow>,
    kind: PairKind,
    add: &str,
    lang: Language,
) -> bool {
    let text = lang.replay();
    let mask = kind == PairKind::Cookie;
    let (name_width, value_width) = pair_input_widths(ui);
    let mut changed = false;
    let mut remove = None;
    for (index, row) in rows.iter_mut().enumerate() {
        ui.push_id(index, |ui| {
            ui.horizontal(|ui| {
                changed |= super::row_toggle(ui, &mut row.enabled, kind, &row.name, index, lang);
                let mut edited = input::single_line(
                    ui,
                    &mut row.name,
                    Field::new(name_width).hint(text.name_hint).monospace(),
                    |_| {},
                )
                .changed();
                edited |= input::single_line(
                    ui,
                    &mut row.value,
                    Field::new(value_width)
                        .hint(text.value_hint)
                        .monospace()
                        .password(mask),
                    |_| {},
                )
                .changed();
                if edited {
                    row.raw = None;
                    changed = true;
                }
                if super::row_remove(ui, kind, &row.name, index, lang) {
                    remove = Some(index);
                }
            });
        });
    }
    if let Some(index) = remove {
        rows.remove(index);
        changed = true;
    }
    if ui.button(add).clicked() {
        rows.push(PairRow {
            enabled: true,
            name: String::new(),
            value: String::new(),
            raw: None,
        });
    }
    changed
}

impl From<RawPair<'_>> for PairRow {
    fn from(pair: RawPair<'_>) -> Self {
        Self {
            enabled: true,
            name: pair.name.to_owned(),
            value: pair.value.unwrap_or_default().to_owned(),
            raw: Some(pair.raw.to_owned()),
        }
    }
}

pub(super) fn join_pairs(rows: &[PairRow], joiner: &str) -> String {
    rows.iter()
        .filter(|row| row.enabled)
        .filter_map(|row| match &row.raw {
            Some(raw) => Some(raw.clone()),
            None if row.name.is_empty() && row.value.is_empty() => None,
            None => Some(format!("{}={}", row.name, row.value)),
        })
        .collect::<Vec<_>>()
        .join(joiner)
}
