//! Modal confirmation for selectively deleting completed session requests by
//! exact graph host.

use eframe::egui::{self, Key, RichText};
use http_inspector_app::session::{DomainDeletePreview, GraphHost};

use crate::i18n::{self, Language};
use crate::style::fonts;
use crate::style::theme::Palette;
use crate::style::tokens::{Layout, Space};

/// Frozen domain deletion preview waiting for user confirmation.
#[derive(Default)]
pub(crate) struct DeleteDomainsDialog {
    pending: Option<DomainDeletePreview>,
}

impl DeleteDomainsDialog {
    pub(crate) const fn is_open(&self) -> bool {
        self.pending.is_some()
    }

    pub(crate) fn open(&mut self, preview: DomainDeletePreview) {
        if !preview.domains.is_empty() {
            self.pending = Some(preview);
        }
    }

    pub(crate) const fn take(&mut self) -> Option<DomainDeletePreview> {
        self.pending.take()
    }

    pub(crate) fn close(&mut self) {
        self.pending = None;
    }

    #[cfg(test)]
    pub(crate) const fn preview(&self) -> Option<&DomainDeletePreview> {
        self.pending.as_ref()
    }

    /// Shows the confirmation modal when open and returns `Some(true)` on
    /// Delete or `Some(false)` on Cancel, Escape, or backdrop click.
    pub(crate) fn show(
        &self,
        context: &egui::Context,
        escape_enabled: bool,
        lang: Language,
    ) -> Option<bool> {
        let preview = self.pending.as_ref()?;
        let map = lang.map();
        let shared = lang.shared();
        let hosts: Vec<&str> = preview.domains.iter().map(GraphHost::as_str).collect();
        let scope = i18n::map::delete_domains_list(lang, &hosts);
        let prompt = i18n::map::delete_domains_prompt(
            lang,
            preview.domains.len(),
            preview.record_ids.len(),
            preview.skipped_live,
        );
        let can_delete = !preview.record_ids.is_empty();
        let max_width = Layout::BODY_CONFIRM_WIDTH.fit(context.content_rect().width());
        let mut choice = None;
        let modal =
            egui::Modal::new(egui::Id::unique("confirm-delete-domains")).show(context, |ui| {
                ui.set_max_width(max_width);
                ui.spacing_mut().item_spacing.y = Space::SM;
                ui.heading(map.delete_from_session_heading);
                let palette = Palette::of(ui);
                ui.add(
                    egui::Label::new(
                        RichText::new(scope)
                            .font(fonts::data())
                            .color(palette.secondary),
                    )
                    .wrap(),
                );
                ui.add(egui::Label::new(prompt).wrap());
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add_enabled(
                            can_delete,
                            egui::Button::new(map.delete_from_session_confirm),
                        )
                        .clicked()
                    {
                        choice = Some(true);
                    }
                    if ui.button(shared.cancel).clicked() {
                        choice = Some(false);
                    }
                });
            });
        let escaped = escape_enabled
            && (modal.should_close() || context.input(|input| input.key_pressed(Key::Escape)));
        if escaped { Some(false) } else { choice }
    }
}
