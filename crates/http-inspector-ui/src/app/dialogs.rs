//! Assembles the app-owned dialogs and collects their actions.

use eframe::egui;

use super::{AppAction, InspectorApp};
use crate::dialogs::har_dialog;

impl InspectorApp {
    pub(super) fn dialog_actions(
        &mut self,
        context: &egui::Context,
        body_dialog_open: bool,
        actions: &mut Vec<AppAction>,
    ) {
        let lang = self.language();
        actions.extend(self.session.body_saving.show_confirmation(
            context,
            &self.dialogs.save,
            lang,
        ));
        actions.extend(
            self.detail
                .show_replay(context, &self.session, &self.dialogs.save, lang),
        );
        let delete_dialog_open = self.dialogs.delete_domains.is_open();
        let lower_escape = !body_dialog_open && !delete_dialog_open;
        if self.dialogs.har.is_open() {
            let counts = har_dialog::ScopeCounts {
                all: self.session.records().len(),
                filtered: self.filtered_records().len(),
            };
            actions.extend(
                self.dialogs
                    .har
                    .show(context, counts, &self.dialogs.save, lower_escape, lang)
                    .map(AppAction::Har),
            );
        }
        actions.extend(self.show_bulk_save(context));
        actions.extend(self.show_range_merge(context));
        if self.dialogs.hls.is_open() {
            actions.extend(
                self.dialogs
                    .hls
                    .show(
                        context,
                        lower_escape,
                        &self.dialogs.save,
                        lang,
                        &self.dialogs.downloads.manager,
                    )
                    .into_iter()
                    .map(AppAction::Hls),
            );
        }
        if self.dialogs.dash.is_open() {
            actions.extend(
                self.dialogs
                    .dash
                    .show(
                        context,
                        lower_escape,
                        &self.dialogs.save,
                        lang,
                        &self.dialogs.downloads.manager,
                    )
                    .into_iter()
                    .map(AppAction::Dash),
            );
        }
        if delete_dialog_open {
            actions.extend(
                self.dialogs
                    .delete_domains
                    .show(context, !body_dialog_open, lang)
                    .map(AppAction::ConfirmDeleteDomains),
            );
        }
    }
}
