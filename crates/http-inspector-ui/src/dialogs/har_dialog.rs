//! The `Export HAR` window: which records, what to include, and where to save.

use crate::dialogs::save::SaveControls;
use crate::i18n::{self, Language};
use crate::style::tokens::Layout;
use crate::workbench::controls;
use crate::workbench::field::{self, Field};
use std::path::PathBuf;

use eframe::egui;
use http_inspector_app::interop::har::HarOptions;

/// Which records an export contains.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum HarScope {
    /// Every record kept in the request list.
    #[default]
    All,
    /// Only the records that match the current filter and search.
    Filtered,
}

/// An export the user confirmed.
#[derive(Debug, Eq, PartialEq)]
pub(crate) struct HarExport {
    pub(crate) scope: HarScope,
    pub(crate) options: HarOptions,
    pub(crate) path: PathBuf,
}

pub(crate) enum HarAction {
    Close,
    Browse,
    Export(HarExport),
}

/// Numbers of records each scope would export.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ScopeCounts {
    pub(crate) all: usize,
    pub(crate) filtered: usize,
}

impl ScopeCounts {
    const fn of(self, scope: HarScope) -> usize {
        match scope {
            HarScope::All => self.all,
            HarScope::Filtered => self.filtered,
        }
    }
}

/// Scope and include options reset on open; query keys stay in memory for the app session.
#[derive(Default)]
pub(crate) struct HarDialog {
    open: bool,
    path: String,
    default_file_name: String,
    scope: HarScope,
    options: HarOptions,
    query_keys: String,
    browse_pending: bool,
}

impl HarDialog {
    /// Opens with a new path and safe defaults while retaining the query keys.
    pub(crate) fn open(&mut self, path: String) {
        let default_file_name = std::path::Path::new(&path)
            .file_name()
            .and_then(std::ffi::OsStr::to_str)
            .unwrap_or("http-inspector.har")
            .to_owned();
        *self = Self {
            open: true,
            path,
            default_file_name,
            query_keys: std::mem::take(&mut self.query_keys),
            ..Self::default()
        };
    }

    pub(crate) const fn is_open(&self) -> bool {
        self.open
    }

    pub(crate) const fn close(&mut self) {
        self.open = false;
        self.browse_pending = false;
    }

    pub(crate) const fn browse_started(&mut self) {
        self.browse_pending = true;
    }

    pub(crate) fn browse_finished(&mut self, directory: Option<&std::path::Path>) {
        if !self.open || !self.browse_pending {
            return;
        }
        self.browse_pending = false;
        if let Some(directory) = directory {
            self.path = path_in_directory(directory, &self.path, &self.default_file_name)
                .display()
                .to_string();
        }
    }

    /// Shows the form and reports what the user chose.
    pub(crate) fn show(
        &mut self,
        context: &egui::Context,
        counts: ScopeCounts,
        save: &SaveControls,
        escape_enabled: bool,
        lang: Language,
    ) -> Option<HarAction> {
        if !self.open {
            return None;
        }
        let mut open = true;
        let mut action = None;
        let viewport = context.content_rect();
        let center = viewport.center();
        let max_width = Layout::HAR_WIDTH.fit(viewport.width());
        let max_height = Layout::HAR_HEIGHT.fit(viewport.height());
        egui::Window::new(lang.har().window_title)
            .id(egui::Id::unique("export-har"))
            .open(&mut open)
            .pivot(egui::Align2::CENTER_CENTER)
            .default_pos(center)
            .max_width(max_width)
            .max_height(max_height)
            .vscroll(true)
            .collapsible(false)
            .resizable(false)
            .show(context, |ui| {
                action = self.contents(ui, counts, save, lang);
            });
        let escaped = escape_enabled && context.input(|input| input.key_pressed(egui::Key::Escape));
        action.or_else(|| (!open || escaped).then_some(HarAction::Close))
    }

    fn contents(
        &mut self,
        ui: &mut egui::Ui,
        counts: ScopeCounts,
        save: &SaveControls,
        lang: Language,
    ) -> Option<HarAction> {
        let text = lang.har();
        ui.label(text.records);
        let all_label = i18n::dialogs::har::scope_all(lang, counts.all);
        let filtered_label = i18n::dialogs::har::scope_filtered(lang, counts.filtered);
        ui.radio_value(&mut self.scope, HarScope::All, all_label);
        ui.radio_value(&mut self.scope, HarScope::Filtered, filtered_label);
        ui.weak(text.scope_note);
        ui.separator();
        ui.label(text.include_heading);
        ui.checkbox(&mut self.options.include_bodies, text.include_bodies)
            .on_hover_text(text.tooltips.include_bodies);
        ui.checkbox(
            &mut self.options.include_sensitive_headers,
            text.include_sensitive_headers,
        )
        .on_hover_text(text.tooltips.include_sensitive_headers);
        ui.label(text.query_keys_label);
        let query_width = Layout::HAR_PATH_WIDTH.fit(ui.available_width());
        let _ = field::single_line(
            ui,
            &mut self.query_keys,
            Field::new(query_width).hint(text.query_keys_hint),
            |_| {},
        )
        .on_hover_text(text.tooltips.query_keys);
        ui.separator();
        ui.label(text.file_label);
        let mut browse = false;
        ui.horizontal(|ui| {
            let browse_reserve = if save.picker_available() {
                controls::button_width(ui, lang.save().browse) + ui.spacing().item_spacing.x
            } else {
                0.0
            };
            let path_width = Layout::HAR_PATH_WIDTH.fit(ui.available_width() - browse_reserve);
            let _ = field::single_line(
                ui,
                &mut self.path,
                Field::new(path_width).hint(text.path_hint).monospace(),
                |_| {},
            )
            .on_hover_text(text.tooltips.path_no_overwrite);
            if save.picker_available() && save.browse_button(ui, lang).clicked() {
                browse = true;
            }
        });
        let count = counts.of(self.scope);
        let ready = count > 0 && !self.path.trim().is_empty() && !save.is_busy();
        let export_label = i18n::dialogs::har::export_button(lang, count);
        let action = ui
            .horizontal_wrapped(|ui| {
                let export = ui
                    .add_enabled(ready, egui::Button::new(export_label))
                    .clicked();
                let cancel = ui.button(lang.shared().cancel).clicked();
                if export {
                    Some(HarAction::Export(HarExport {
                        scope: self.scope,
                        options: HarOptions {
                            redacted_query_keys: parse_query_keys(&self.query_keys),
                            ..self.options.clone()
                        },
                        path: PathBuf::from(self.path.trim()),
                    }))
                } else {
                    cancel.then_some(HarAction::Close)
                }
            })
            .inner;
        action.or_else(|| browse.then_some(HarAction::Browse))
    }
}

fn path_in_directory(directory: &std::path::Path, current: &str, default_name: &str) -> PathBuf {
    let current = current.trim();
    let name = if current.ends_with(std::path::MAIN_SEPARATOR) {
        None
    } else {
        std::path::Path::new(current).file_name()
    }
    .filter(|name| !name.is_empty())
    .unwrap_or_else(|| std::ffi::OsStr::new(default_name));
    directory.join(name)
}

fn parse_query_keys(input: &str) -> Vec<String> {
    input
        .split(',')
        .map(str::trim)
        .filter(|key| !key.is_empty())
        .map(str::to_owned)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escape_reports_close_without_changing_the_window_state() {
        let mut dialog = HarDialog::default();
        let save = SaveControls::new();
        dialog.open("fixture.har".to_owned());
        let context = egui::Context::default();
        let input = egui::RawInput {
            events: vec![egui::Event::Key {
                key: egui::Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::default(),
            }],
            ..egui::RawInput::default()
        };
        let mut output = context.run_ui(input, |ui| {
            let action = dialog.show(
                ui.ctx(),
                ScopeCounts {
                    all: 1,
                    filtered: 1,
                },
                &save,
                true,
                Language::English,
            );
            assert!(matches!(action, Some(HarAction::Close)));
            assert!(dialog.is_open());
        });
        output.textures_delta.clear();
        dialog.close();
        assert!(!dialog.is_open());
    }

    #[test]
    fn query_keys_trim_and_skip_empty_items() {
        assert_eq!(parse_query_keys(" , , "), Vec::<String>::new());
        assert_eq!(
            parse_query_keys(" access_token, , sig, Token,Token, "),
            ["access_token", "sig", "Token", "Token"]
        );
    }

    #[test]
    fn reopening_restores_the_safe_defaults() {
        let mut dialog = HarDialog::default();
        dialog.open("/tmp/first.har".into());
        dialog.options.include_bodies = true;
        dialog.options.include_sensitive_headers = true;
        dialog.scope = HarScope::Filtered;
        dialog.query_keys = "access_token, sig".into();
        dialog.close();
        dialog.open("/tmp/second.har".into());
        assert!(dialog.open);
        assert_eq!(dialog.path, "/tmp/second.har");
        assert_eq!(dialog.scope, HarScope::All);
        assert_eq!(dialog.options, HarOptions::default());
        assert_eq!(dialog.query_keys, "access_token, sig");
    }

    #[test]
    fn selected_folder_keeps_filename_and_supplies_default_when_empty() {
        let mut dialog = HarDialog::default();
        dialog.open("/old/record.har".into());
        dialog.browse_pending = true;
        dialog.browse_finished(Some(std::path::Path::new("/new")));
        assert_eq!(dialog.path, "/new/record.har");
        dialog.path.clear();
        dialog.browse_pending = true;
        dialog.browse_finished(Some(std::path::Path::new("/new")));
        assert_eq!(dialog.path, "/new/record.har");
    }

    #[test]
    fn cancelling_folder_selection_keeps_the_path() {
        let mut dialog = HarDialog::default();
        dialog.open("/old/record.har".into());
        dialog.browse_started();
        dialog.browse_finished(None);
        assert_eq!(dialog.path, "/old/record.har");
        assert!(!dialog.browse_pending);
    }

    #[test]
    fn folder_result_without_a_pending_har_browse_is_ignored() {
        let mut dialog = HarDialog::default();
        dialog.open("/old/record.har".into());
        dialog.browse_finished(Some(std::path::Path::new("/new")));
        assert_eq!(dialog.path, "/old/record.har");
    }
}
