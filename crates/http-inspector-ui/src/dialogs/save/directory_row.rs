//! Shared save-directory controls reused across menus and confirmation modals.

use eframe::egui;
use http_inspector_ui_model::target_view::middle_ellipsis_path;

use super::{SaveControls, SaveMenuAction};
use crate::i18n::Language;
use crate::style::fonts;
use crate::style::theme::Palette;
use crate::style::tokens::{Layout, ThemeTokens};
use crate::workbench::controls;
use crate::workbench::field::{self, Field};

impl SaveControls {
    /// Editable directory input paired with a `Browse…` button, suitable for
    /// both popups and modals.
    ///
    /// Live edits emit [`SaveMenuAction::EditDirectory`]; Enter or focus loss
    /// commits via [`SaveMenuAction::Directory`]. When no native folder picker
    /// is available, `Browse…` is disabled with an explanatory tooltip while
    /// direct path entry stays enabled.
    pub(crate) fn directory_field(
        &self,
        ui: &mut egui::Ui,
        lang: Language,
        id_salt: &str,
    ) -> Vec<SaveMenuAction> {
        let mut actions = Vec::new();
        ui.horizontal(|ui| {
            let browse_reserve =
                controls::button_width(ui, lang.save().browse) + ui.spacing().item_spacing.x;
            let input_width =
                Layout::SAVE_DIRECTORY_WIDTH.fit(ui.ctx().content_rect().width() - browse_reserve);
            let mut directory = self.directory.clone();
            let field = Field::new(input_width)
                .hint(lang.save().existing_directory_hint)
                .error(self.directory_error(lang));
            let response = field::single_line_with(
                ui,
                &mut directory,
                field,
                |_| {},
                None,
                |ui, edit| ui.add(edit.id_salt(id_salt)),
            );
            let enter = ui.input(|input| input.key_pressed(egui::Key::Enter));
            let escape = ui.input(|input| input.key_pressed(egui::Key::Escape));
            let committed = (response.lost_focus() && !escape) || (response.has_focus() && enter);
            if committed {
                actions.push(SaveMenuAction::Directory(directory));
            } else if response.changed() {
                actions.push(SaveMenuAction::EditDirectory(directory));
            }
            if self.browse_button(ui, lang).clicked() {
                actions.push(SaveMenuAction::Browse);
            }
        });
        actions
    }

    /// Shows the current save location label and a middle-elided monospace path
    /// with a full-path tooltip, marking an invalid folder inline.
    pub(crate) fn directory_summary(&self, ui: &mut egui::Ui, lang: Language) {
        let max_width = Layout::SAVE_DIRECTORY_WIDTH.fit(ui.ctx().content_rect().width());
        let error = self.directory_error(lang);
        let full_path = self.directory_text();
        ui.scope(|ui| {
            ui.set_max_width(max_width);
            ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                ui.label(
                    egui::RichText::new(lang.save().current_directory)
                        .color(Palette::of(ui).secondary),
                );
                elided_directory_row(ui, full_path, error, max_width);
            });
        });
    }

    /// Ghost menu item that opens the folder picker, disabled with a reason
    /// tooltip while a picker is active or unavailable.
    pub(crate) fn change_folder_item(&self, ui: &mut egui::Ui, lang: Language) -> egui::Response {
        let text = lang.save();
        ui.add_enabled(self.can_browse(), controls::menu_item(text.change_folder))
            .on_hover_text(text.tooltips.browse)
            .on_disabled_hover_text(self.browse_disabled_tooltip(lang))
    }

    pub(super) fn browse_button(&self, ui: &mut egui::Ui, lang: Language) -> egui::Response {
        let tooltips = &lang.save().tooltips;
        controls::ghost_scope(ui, |ui| {
            ui.add_enabled(
                self.can_browse(),
                controls::ghost(lang.save().browse, Layout::INPUT_HEIGHT),
            )
            .on_hover_text(tooltips.browse)
            .on_disabled_hover_text(self.browse_disabled_tooltip(lang))
        })
    }

    const fn can_browse(&self) -> bool {
        self.picker_available && self.picker.is_none()
    }

    const fn browse_disabled_tooltip(&self, lang: Language) -> &'static str {
        let tooltips = &lang.save().tooltips;
        if self.picker_available {
            tooltips.browse
        } else {
            tooltips.browse_unavailable
        }
    }
}

fn elided_directory_row(
    ui: &mut egui::Ui,
    full_path: &str,
    error: Option<&'static str>,
    max_width: f32,
) {
    if let Some(reason) = error {
        let error_color = ThemeTokens::for_theme(ui.ctx().theme()).status.error;
        if full_path.is_empty() {
            ui.label(
                egui::RichText::new(reason)
                    .font(fonts::input_error())
                    .color(error_color),
            );
            return;
        }
        let reason_width = ui
            .painter()
            .layout_no_wrap(reason.to_owned(), fonts::input_error(), error_color)
            .size()
            .x;
        let path_width = (max_width - reason_width - ui.spacing().item_spacing.x).max(0.0);
        ui.horizontal(|ui| {
            paint_elided_path(ui, full_path, path_width, Some(error_color));
            ui.label(
                egui::RichText::new(reason)
                    .font(fonts::input_error())
                    .color(error_color),
            );
        });
    } else {
        paint_elided_path(ui, full_path, max_width, None);
    }
}

fn paint_elided_path(
    ui: &mut egui::Ui,
    full_path: &str,
    max_width: f32,
    color: Option<egui::Color32>,
) {
    let display = fit_elided_path(ui, full_path, max_width);
    let mut text = egui::RichText::new(display).font(fonts::data());
    if let Some(color) = color {
        text = text.color(color);
    }
    ui.add(egui::Label::new(text).extend())
        .on_hover_text(full_path);
}

fn fit_elided_path(ui: &egui::Ui, full_path: &str, max_width: f32) -> String {
    let font = fonts::data();
    let measure = |text: &str| {
        ui.painter()
            .layout_no_wrap(text.to_owned(), font.clone(), egui::Color32::PLACEHOLDER)
            .size()
            .x
    };
    if measure(full_path) <= max_width {
        return full_path.to_owned();
    }
    let char_width = ui.fonts_mut(|fonts| fonts.glyph_width(&font, 'M')).max(1.0);
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "Available width and glyph width are nonnegative and UI-sized"
    )]
    let mut max_chars = ((max_width.max(0.0) / char_width) as usize).min(full_path.chars().count());
    let mut candidate = middle_ellipsis_path(full_path, max_chars).into_owned();
    while max_chars > 1 && measure(&candidate) > max_width {
        max_chars -= 1;
        candidate = middle_ellipsis_path(full_path, max_chars).into_owned();
    }
    candidate
}
