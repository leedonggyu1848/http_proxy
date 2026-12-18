//! Selection follows job IDs as new downloads arrive above the visible rows.
use eframe::egui;
use http_inspector_app::media::{Job, JobId};
use std::collections::HashSet;

use super::Action;
use crate::i18n::Language;
use crate::workbench::controls;

#[derive(Default)]
pub(super) struct Selection {
    pub(super) ids: HashSet<JobId>,
    pub(super) anchor: Option<JobId>,
}

impl Selection {
    pub(super) fn single(&self) -> Option<JobId> {
        self.ids
            .iter()
            .copied()
            .next()
            .filter(|_| self.ids.len() == 1)
    }

    pub(super) fn set(&mut self, id: Option<JobId>) {
        self.anchor = id;
        self.ids.clear();
        self.ids.extend(id);
    }

    pub(super) fn retain_visible(&mut self, jobs: &[&Job]) {
        if self.ids.is_empty() {
            return;
        }
        let visible: HashSet<_> = jobs.iter().map(|j| j.id).collect();
        self.ids.retain(|id| visible.contains(id));
        self.anchor = self
            .anchor
            .filter(|id| self.ids.contains(id))
            .or_else(|| self.ids.iter().next().copied());
    }

    pub(super) fn range(&mut self, jobs: &[&Job], to: JobId) {
        let index = |id| jobs.iter().position(|j| j.id == id);
        if let (Some(start), Some(end)) = (self.anchor.and_then(index), index(to)) {
            self.ids = jobs
                .iter()
                .take(start.max(end) + 1)
                .skip(start.min(end))
                .map(|job| job.id)
                .collect();
        } else {
            self.set(Some(to));
        }
    }

    pub(super) fn interact(&mut self, response: &egui::Response, jobs: &[&Job], id: JobId) {
        if response.clicked() {
            response.request_focus();
            let modifiers = response.ctx.input(|i| i.modifiers);
            if modifiers.shift {
                self.range(jobs, id);
            } else if modifiers.command {
                if self.ids.insert(id) {
                    self.anchor = Some(id);
                } else {
                    self.ids.remove(&id);
                    self.anchor = self.ids.iter().next().copied();
                }
            } else {
                self.set(Some(id));
            }
        } else if response.drag_started_by(egui::PointerButton::Primary)
            || (response.secondary_clicked() && !self.ids.contains(&id))
        {
            self.set(Some(id));
        }
    }

    pub(super) fn menu(
        &self,
        response: &egui::Response,
        jobs: &[&Job],
        lang: Language,
        busy: bool,
    ) -> Option<Action> {
        let mut action = None;
        response.context_menu(|ui| {
            controls::ghost_style(ui);
            let text = lang.downloads();
            let selected = jobs
                .iter()
                .copied()
                .filter(|job| self.ids.contains(&job.id));
            let paths: Vec<_> = selected.clone().filter_map(|j| j.path.as_deref()).collect();
            let all_files = !paths.is_empty() && paths.len() == self.ids.len();
            if ui
                .add_enabled(all_files, controls::menu_item(text.copy_paths))
                .clicked()
            {
                ui.ctx().copy_text(
                    paths
                        .iter()
                        .map(|p| p.to_string_lossy())
                        .collect::<Vec<_>>()
                        .join("\n"),
                );
                ui.close();
            }
            ui.separator();
            let idle =
                !busy && !self.ids.is_empty() && selected.clone().all(|j| !j.status.active());
            if ui
                .add_enabled(idle, controls::menu_item(text.remove_history))
                .clicked()
            {
                action = Some(Action::RemoveHistory);
                ui.close();
            }
            if ui
                .add_enabled(idle && all_files, controls::menu_item(text.delete_files))
                .clicked()
            {
                action = Some(Action::ConfirmDelete);
                ui.close();
            }
        });
        action
    }
}
