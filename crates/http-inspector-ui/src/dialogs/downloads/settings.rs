//! Draft values stay local until validation and persistence both succeed.

use eframe::egui;
use http_inspector_app::settings::{
    DownloadMode, MediaQuality, MediaSettings, MediaSettingsError, Settings,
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
    directory: String,
    allow: String,
    exclude: String,
    failed: bool,
    picking: bool,
}

impl Draft {
    pub(super) fn new(settings: &MediaSettings) -> Self {
        Self {
            values: settings.clone(),
            directory: settings.directory.to_string_lossy().into_owned(),
            allow: settings.allow_domains.join(", "),
            exclude: settings.exclude_domains.join(", "),
            failed: false,
            picking: false,
        }
    }

    pub(super) const fn set_mode(&mut self, mode: DownloadMode) {
        self.values.mode = mode;
    }

    fn read(&mut self) -> Result<(), MediaSettingsError> {
        self.values.directory = self.directory.trim().into();
        self.values.allow_domains = domains(&self.allow);
        self.values.exclude_domains = domains(&self.exclude);
        self.values.validate()
    }

    pub(super) fn save(&mut self, settings: &Settings) -> Option<MediaSettings> {
        self.read().ok()?;
        self.failed = settings.save_media_downloads(&self.values).is_err();
        (!self.failed).then(|| self.values.clone())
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
                        ui.spacing_mut().item_spacing.y = Space::SM;
                        if error == Some(MediaSettingsError::Limits) {
                            ui.colored_label(Palette::of(ui).error, text.bad_limits);
                        } else if self.failed && error.is_none() {
                            ui.colored_label(Palette::of(ui).error, text.save_failed);
                        }
                        if self.fields(ui, lang, save, error) {
                            action = Some(Action::Browse);
                        }
                    });
            });
        action
    }

    fn fields(
        &mut self,
        ui: &mut egui::Ui,
        lang: Language,
        save: &SaveControls,
        error: Option<MediaSettingsError>,
    ) -> bool {
        let text = lang.downloads();
        let values = &mut self.values;
        row(ui, text.automatic, |ui| {
            for (mode, label) in modes(lang) {
                ui.radio_value(&mut values.mode, mode, label);
            }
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
            ui.add(egui::DragValue::new(&mut values.min_duration_secs).range(0..=86_400));
            ui.label(text.segments);
            ui.add(egui::DragValue::new(&mut values.min_segments).range(1..=20));
        });
        row(ui, text.concurrent, |ui| {
            ui.add(egui::DragValue::new(&mut values.concurrency).range(1..=8));
            ui.checkbox(&mut values.record_live, text.record_live);
            ui.checkbox(&mut values.notify, text.notify);
        });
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
        let invalid_domains = error == Some(MediaSettingsError::Domains);
        let invalid_allow = invalid_domains && {
            let mut policy = values.clone();
            policy.exclude_domains.clear();
            policy.validate().is_err()
        };
        for (label, value, hint, invalid) in [
            (
                text.allow,
                &mut self.allow,
                "example.org, example.net",
                invalid_allow,
            ),
            (
                text.exclude,
                &mut self.exclude,
                "ads.example.org",
                invalid_domains && !invalid_allow,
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
        browse
    }
}

fn domains(raw: &str) -> Vec<String> {
    if raw.trim().is_empty() {
        Vec::new()
    } else {
        // Keep empty entries so a malformed allowlist never becomes "all".
        raw.split(',')
            .map(|value| value.trim().to_owned())
            .collect()
    }
}

pub(super) const fn modes(lang: Language) -> [(DownloadMode, &'static str); 3] {
    let text = lang.downloads();
    [
        (DownloadMode::Off, text.off),
        (DownloadMode::Full, text.full),
        (DownloadMode::Playback, text.playback),
    ]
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
        assert_eq!(settings.media_downloads(), saved);
        assert_eq!(settings.save_directory().as_deref(), Some(home.path()));
        Ok(())
    }
}
