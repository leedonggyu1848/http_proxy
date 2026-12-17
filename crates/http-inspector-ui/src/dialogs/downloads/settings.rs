//! Draft values stay local until validation and persistence both succeed.

use eframe::egui;
use http_inspector_app::settings::{
    DownloadMode, MediaQuality, MediaSettings, MediaSettingsError, Settings,
};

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
}

impl Draft {
    pub(super) fn new(settings: &MediaSettings) -> Self {
        Self {
            values: settings.clone(),
            directory: settings.directory.to_string_lossy().into_owned(),
            allow: settings.allow_domains.join(", "),
            exclude: settings.exclude_domains.join(", "),
            failed: false,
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

    pub(super) fn show(&mut self, ui: &mut egui::Ui, lang: Language) -> Option<Action> {
        let text = lang.downloads();
        let error = match self.read() {
            Err(MediaSettingsError::Directory) => Some(text.bad_directory),
            Err(MediaSettingsError::Domains) => Some(text.bad_domains),
            Err(MediaSettingsError::Limits) => Some(text.bad_limits),
            Ok(()) => None,
        };
        let action = chrome::pane_header(ui, "download-settings", |ui| {
            ui.strong(text.preferences);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add(controls::menu_item(lang.shared().cancel)).clicked() {
                    return Some(Action::DiscardSettings);
                }
                if ui
                    .add_enabled(error.is_none(), controls::menu_item(lang.shared().save))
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
                        if let Some(message) =
                            error.or_else(|| self.failed.then_some(text.save_failed))
                        {
                            ui.colored_label(Palette::of(ui).error, message);
                        }
                        self.fields(ui, lang);
                    });
            });
        action
    }

    fn fields(&mut self, ui: &mut egui::Ui, lang: Language) {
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
        for (label, value, hint) in [
            (text.folder, &mut self.directory, ""),
            (text.allow, &mut self.allow, "example.org, example.net"),
            (text.exclude, &mut self.exclude, "ads.example.org"),
        ] {
            row(ui, label, |ui| {
                let field = Field::new(ui.available_width()).monospace().hint(hint);
                let _ = field::single_line(ui, value, field, |_| {}).accessible_name(label);
            });
        }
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
