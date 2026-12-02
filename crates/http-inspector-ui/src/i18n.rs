//! UI language settings adapter and re-exports of the pure translation catalogs.

use eframe::egui;
use http_inspector_app::settings::Settings;

pub(crate) use http_inspector_ui_model::i18n::{
    Language, LanguagePreference, SettingsSaveError, detail, detect_system_language, dialogs,
    domain, fmt, map, process, requests, toolbar,
};

use crate::style::indicator;
use crate::style::tokens::Tone;

/// Saved UI language preference and its resolved active language.
pub(crate) struct LanguageSettings {
    preference: LanguagePreference,
    system: Language,
    settings: Settings,
    error: Option<SettingsSaveError>,
}

impl LanguageSettings {
    /// Loads the saved language preference and resolves the system locale once.
    pub(crate) fn new() -> Self {
        let env = |name: &str| std::env::var_os(name);
        let settings = Settings::from_environment();
        let system = detect_system_language(env);
        let preference = settings.language().into();
        Self {
            preference,
            system,
            settings,
            error: None,
        }
    }

    #[cfg(test)]
    pub(crate) const fn fixed(language: Language) -> Self {
        let preference = match language {
            Language::English => LanguagePreference::English,
            Language::Korean => LanguagePreference::Korean,
        };
        Self {
            preference,
            system: language,
            settings: Settings::unavailable(),
            error: None,
        }
    }

    /// Returns the currently active UI language.
    #[must_use]
    pub(crate) const fn language(&self) -> Language {
        self.preference.resolve(self.system)
    }

    /// Shows the language radio options inside the Settings menu.
    pub(crate) fn menu(&self, ui: &mut egui::Ui) -> Option<LanguagePreference> {
        let active = self.language();
        ui.label(active.shared().language);
        let mut chosen = None;
        for option in LanguagePreference::ALL {
            if ui
                .radio(self.preference == option, option.menu_label(active))
                .clicked()
                && option != self.preference
            {
                chosen = Some(option);
            }
        }
        chosen
    }

    /// Updates the language preference, persists it, and repaints immediately.
    pub(crate) fn set_preference(
        &mut self,
        context: &egui::Context,
        preference: LanguagePreference,
    ) {
        self.preference = preference;
        context.request_repaint();
        self.error = self.settings.save_language(preference.into()).err();
    }

    pub(crate) const fn has_error(&self) -> bool {
        self.error.is_some()
    }

    /// Shows a persistence failure in the status bar, matching [`crate::style::theme::ThemeSettings`].
    pub(crate) fn status(&self, ui: &mut egui::Ui) {
        if let Some(error) = &self.error {
            indicator::dot_label(
                ui,
                Tone::Danger,
                fmt::language_save_error(self.language(), error),
            );
        }
    }
}
