//! Draft values stay local until validation and persistence both succeed.

use eframe::egui;
use http_inspector_app::settings::{
    DownloadFormat, DownloadMode, MediaQuality, MediaSettings, MediaSettingsError, SaveError,
    Settings,
};

use crate::dialogs::save::{BrowseSource, SaveControls};
use crate::i18n::Language;
use crate::style::theme::Palette;
use crate::style::tokens::{Layout, Space};
use crate::workbench::{
    chrome, controls,
    field::{self, Field},
};

use super::Action;

pub(super) struct Draft {
    values: MediaSettings,
    enabled: bool,
    extensions: String,
    directory: String,
    allow: String,
    exclude: String,
    save_error: Option<SaveError>,
    picking: bool,
    expanded: bool,
}

impl Draft {
    pub(super) fn new(settings: &MediaSettings) -> Self {
        let mut values = settings.clone();
        if settings.mode == DownloadMode::Off {
            // The legacy quick menu defaults to both streams. An untouched
            // draft must let users opt in to individual formats instead.
            if settings.paused_mode.is_none()
                && !settings.has_files()
                && settings.formats.len() == DownloadFormat::STREAMS.len()
            {
                values.formats.clear();
            }
            values.mode = if settings.paused_mode == Some(DownloadMode::Playback) {
                DownloadMode::Playback
            } else {
                DownloadMode::Full
            };
        }
        Self {
            values,
            enabled: settings.enabled(),
            extensions: settings.extra_extensions.join(", "),
            directory: settings.directory.to_string_lossy().into_owned(),
            allow: settings.allow_domains.join(", "),
            exclude: settings.exclude_domains.join(", "),
            save_error: None,
            picking: false,
            expanded: false,
        }
    }

    pub(super) fn set_mode(&mut self, mode: DownloadMode) {
        self.enabled = mode != DownloadMode::Off;
        if self.enabled {
            if !self.has_selection() {
                self.values.formats.extend(DownloadFormat::STREAMS);
            }
            // The files-only shortcut enables saving without choosing a stream mode.
            if self.values.has_streams() {
                self.values.mode = mode;
            }
        }
    }

    fn has_selection(&self) -> bool {
        !self.values.formats.is_empty() || !self.extensions.trim().is_empty()
    }

    fn read(&mut self) -> Result<(), MediaSettingsError> {
        self.enabled &= self.has_selection();
        self.values.extra_extensions = comma_list(&self.extensions);
        self.values.directory = self.directory.trim().into();
        self.values.allow_domains = comma_list(&self.allow);
        self.values.exclude_domains = comma_list(&self.exclude);
        self.values.validate()
    }

    pub(super) fn save(&mut self, settings: &Settings) -> Option<MediaSettings> {
        self.read().ok()?;
        let mut policy = self.values.clone();
        policy.paused_mode = (!self.enabled && self.has_selection()).then_some(policy.mode);
        if !self.enabled {
            policy.mode = DownloadMode::Off;
        }
        self.save_error = settings.save_media_downloads(&policy).err();
        self.save_error.is_none().then_some(policy)
    }

    pub(super) fn browse(
        &mut self,
        save: &mut SaveControls,
        ctx: &egui::Context,
        frame: &eframe::Frame,
    ) {
        let initial = std::path::Path::new(&self.directory)
            .ancestors()
            .filter(|dir| dir.is_absolute())
            .find_map(|dir| http_inspector_app::storage::existing_directory(dir).ok());
        self.picking = save.start_browse_at(ctx, frame, BrowseSource::MediaDirectory, initial);
    }

    pub(super) fn picked(&mut self, path: Option<&std::path::Path>) {
        if std::mem::take(&mut self.picking)
            && let Some(path) = path
        {
            self.directory = path.display().to_string();
        }
    }

    pub(super) fn show(
        &mut self,
        ui: &mut egui::Ui,
        lang: Language,
        save: &SaveControls,
    ) -> Option<Action> {
        let text = lang.downloads();
        let error = self.read().err();
        let mut action = chrome::pane_header(ui, "download-settings", |ui| {
            ui.strong(text.preferences);
            ui.add_enabled(
                self.has_selection(),
                egui::Checkbox::new(&mut self.enabled, text.automatic),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add(controls::menu_item(lang.shared().cancel)).clicked() {
                    return Some(Action::DiscardSettings);
                }
                if ui
                    .add_enabled(
                        error.is_none() && !self.picking,
                        controls::menu_item(lang.shared().save),
                    )
                    .clicked()
                {
                    return Some(Action::SaveSettings);
                }
                None
            })
            .inner
        });
        egui::ScrollArea::vertical()
            .id_salt("media-settings")
            .show(ui, |ui| {
                egui::Frame::new()
                    .inner_margin(Layout::PANE_ROW_MARGIN)
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = Space::XS;
                        if error == Some(MediaSettingsError::Limits) {
                            ui.colored_label(Palette::of(ui).error, text.bad_limits);
                        } else if self.save_error.is_some() && error.is_none() {
                            ui.colored_label(Palette::of(ui).error, text.save_failed);
                        }
                        if self.fields(ui, lang, save, error) {
                            action = Some(Action::Browse);
                        }
                    });
            });
        action
    }

    fn streaming(&mut self, ui: &mut egui::Ui, lang: Language) {
        let text = lang.downloads();
        let values = &mut self.values;
        ui.add_enabled_ui(values.has_streams(), |ui| {
            row(ui, text.stream_mode, |ui| {
                ui.radio_value(&mut values.mode, DownloadMode::Full, text.full);
                ui.radio_value(&mut values.mode, DownloadMode::Playback, text.playback);
                ui.checkbox(&mut values.record_live, text.record_live);
            });
            row(ui, lang.hls().col_quality, |ui| {
                ui.add_enabled_ui(values.mode == DownloadMode::Full, |ui| {
                    for (quality, label) in [
                        (MediaQuality::Current, text.current),
                        (MediaQuality::Highest, text.highest),
                        (MediaQuality::UpTo1080, text.up_to_1080),
                        (MediaQuality::UpTo720, text.up_to_720),
                    ] {
                        ui.radio_value(&mut values.quality, quality, label);
                    }
                });
            });
            row(ui, text.minimum, |ui| {
                number(
                    ui,
                    text.minimum,
                    egui::DragValue::new(&mut values.min_duration_secs).range(0..=86_400),
                );
                ui.label(text.segments);
                number(
                    ui,
                    text.segments,
                    egui::DragValue::new(&mut values.min_segments).range(1..=20),
                );
            });
        });
    }

    fn formats(&mut self, ui: &mut egui::Ui, lang: Language) {
        let text = lang.downloads();
        for (label, formats) in [
            (text.streams, DownloadFormat::STREAMS.as_slice()),
            (text.images, DownloadFormat::IMAGES.as_slice()),
            (text.documents, DownloadFormat::DOCUMENTS.as_slice()),
            (text.media_files, DownloadFormat::MEDIA.as_slice()),
            (text.other_files, DownloadFormat::FILES.as_slice()),
        ] {
            row(ui, label, |ui| {
                ui.horizontal_wrapped(|ui| {
                    for &format in formats {
                        let mut checked = self.values.formats.contains(&format);
                        if ui.checkbox(&mut checked, format.label()).changed() {
                            if checked {
                                self.values.formats.insert(format);
                                self.enabled = true;
                            } else {
                                self.values.formats.remove(&format);
                            }
                        }
                    }
                    if formats == DownloadFormat::STREAMS {
                        let caption = if self.expanded { text.less } else { text.more };
                        if ui.add(controls::menu_item(caption)).clicked() {
                            self.expanded = !self.expanded;
                        }
                    }
                });
            });
            if formats == DownloadFormat::STREAMS && self.expanded {
                self.streaming(ui, lang);
            }
        }
        row(ui, text.extensions, |ui| {
            let invalid = !MediaSettings::valid_extensions(&self.values.extra_extensions);
            let field = Field::new(ui.available_width())
                .monospace()
                .hint("epub, log")
                .error(invalid.then_some(text.bad_extensions));
            let response = field::single_line(ui, &mut self.extensions, field, |_| {})
                .accessible_name(text.extensions);
            if response.changed() && !self.extensions.trim().is_empty() {
                self.enabled = true;
            }
        });
    }

    fn fields(
        &mut self,
        ui: &mut egui::Ui,
        lang: Language,
        save: &SaveControls,
        error: Option<MediaSettingsError>,
    ) -> bool {
        let text = lang.downloads();
        self.formats(ui, lang);
        let values = &mut self.values;
        let mut browse = false;
        row(ui, text.folder, |ui| {
            let reserved =
                controls::button_width(ui, lang.save().browse) + ui.spacing().item_spacing.x;
            let field = Field::new(ui.available_width() - reserved)
                .monospace()
                .error(
                    (error == Some(MediaSettingsError::Directory)).then_some(text.bad_directory),
                );
            let _ = field::single_line(ui, &mut self.directory, field, |_| {})
                .accessible_name(text.folder);
            browse = save.browse_button(ui, lang).clicked();
        });
        for (label, value, hint, invalid) in [
            (
                text.allow,
                &mut self.allow,
                "example.org, example.net",
                error.is_some() && !MediaSettings::valid_domains(&values.allow_domains),
            ),
            (
                text.exclude,
                &mut self.exclude,
                "ads.example.org",
                error.is_some() && !MediaSettings::valid_domains(&values.exclude_domains),
            ),
        ] {
            row(ui, label, |ui| {
                let field = Field::new(ui.available_width())
                    .monospace()
                    .hint(hint)
                    .error(invalid.then_some(text.bad_domains));
                let _ = field::single_line(ui, value, field, |_| {}).accessible_name(label);
            });
        }
        row(ui, text.concurrent, |ui| {
            number(
                ui,
                text.concurrent,
                egui::DragValue::new(&mut values.concurrency).range(1..=8),
            );
            ui.checkbox(&mut values.notify, text.notify);
        });
        browse
    }
}

fn comma_list(raw: &str) -> Vec<String> {
    if raw.trim().is_empty() {
        Vec::new()
    } else {
        // Keep empty entries so a malformed allowlist never becomes "all".
        raw.split(',')
            .map(|value| value.trim().to_owned())
            .collect()
    }
}

fn number(ui: &mut egui::Ui, label: &str, value: egui::DragValue<'_>) {
    let size = egui::vec2(ui.spacing().interact_size.x, Layout::INPUT_HEIGHT);
    let _ = ui.add(value.min_size(size)).accessible_name(label);
}

fn row(ui: &mut egui::Ui, label: &str, add: impl FnOnce(&mut egui::Ui)) {
    ui.horizontal(|ui| {
        ui.set_min_height(Layout::PANE_BUTTON_HEIGHT);
        let width = Layout::DETAIL_KEY_WIDTH.fit(ui.available_width());
        ui.add_sized(
            [width, Layout::PANE_BUTTON_HEIGHT],
            egui::Label::new(label).halign(egui::Align::Min),
        );
        add(ui);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picked_folder_is_draft_only_and_ignores_a_late_result()
    -> Result<(), Box<dyn std::error::Error>> {
        let home = tempfile::tempdir()?;
        let output = tempfile::tempdir()?;
        let settings = Settings::at(home.path());
        settings.save_save_directory(home.path())?;
        let mut draft = Draft::new(&settings.media_downloads());
        draft.picking = true;
        draft.picked(Some(output.path()));
        draft.picked(Some(home.path()));
        assert_ne!(settings.media_downloads().directory, output.path());
        draft.allow = "allowed.example, ".to_owned();
        assert!(draft.save(&settings).is_none());
        assert_eq!(draft.read(), Err(MediaSettingsError::Domains));
        draft.allow = "allowed.example, example.net".to_owned();
        let saved = draft.save(&settings).ok_or("missing settings")?;
        assert_eq!(saved.directory, output.path());
        assert_eq!(settings.media_downloads().directory, saved.directory);
        assert_eq!(
            settings.media_downloads().allow_domains,
            Vec::<String>::new()
        );
        assert_eq!(settings.save_directory().as_deref(), Some(home.path()));
        Ok(())
    }

    #[test]
    fn controls_keep_input_height_and_show_all_invalid_fields() -> Result<(), &'static str> {
        let context = egui::Context::default();
        context.enable_accesskit();
        let lang = Language::English;
        let mut draft = Draft::new(&MediaSettings::default());
        draft.expanded = true;
        draft.directory = "relative".into();
        draft.extensions = "epub,,log".into();
        draft.allow = "bad domain".into();
        draft.exclude = "https://bad".into();
        let save = SaveControls::new();
        let mut output = context.run_ui(egui::RawInput::default(), |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                let _ = draft.show(ui, lang, &save);
            });
        });
        output.textures_delta.clear();
        let tree = output
            .platform_output
            .accesskit_update
            .ok_or("missing widget tree")?;
        let text = lang.downloads();
        for label in [text.concurrent, text.minimum, text.segments] {
            assert!(
                tree.nodes.iter().any(|(_, node)| {
                    node.role() == egui::Role::SpinButton && node.label() == Some(label)
                }),
                "missing numeric input {label}"
            );
        }
        let mut controls = 0;
        for (_, node) in tree.nodes {
            if matches!(node.role(), egui::Role::SpinButton | egui::Role::TextInput) {
                let rect = node.bounds().ok_or("missing field bounds")?;
                assert!(
                    (rect.height() - f64::from(Layout::INPUT_HEIGHT)).abs() < f64::EPSILON,
                    "{rect:?}"
                );
                controls += 1;
            }
        }
        assert_eq!(controls, 7);
        let occurrences = |label: &str| {
            output
                .shapes
                .iter()
                .filter(|shape| {
                    matches!(&shape.shape, egui::Shape::Text(text) if text.galley.text() == label)
                })
                .count()
        };
        assert_eq!(occurrences(lang.downloads().bad_directory), 1);
        assert_eq!(occurrences(lang.downloads().bad_domains), 2);
        assert_eq!(occurrences(lang.downloads().bad_extensions), 1);
        Ok(())
    }
}
