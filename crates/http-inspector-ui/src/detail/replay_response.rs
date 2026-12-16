//! Response side of the replay editor, with its own inspector selection and caches.
use eframe::egui;
use http_inspector_app::content::format::ViewMode;
use http_inspector_app::exchange::{Exchange, Outcome};

use super::detail_view::BodyControls;
use super::{body_tab, detail_view::DetailWidgets, headers_tab, timing_tab};
use crate::AppAction;
use crate::i18n::Language;
use crate::requests::outcome_view;
use crate::style::{fonts, theme::Palette, tokens::Layout};
use crate::workbench::{chrome, controls};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
enum Tab {
    #[default]
    Body,
    Headers,
    Timing,
}

#[derive(Default)]
pub(crate) struct ResponseInspector {
    tab: Tab,
    mode: ViewMode,
    widgets: DetailWidgets,
}

impl ResponseInspector {
    pub(crate) fn finish_frame(&mut self) {
        self.widgets.finish_frame();
    }

    pub(crate) fn show(
        &mut self,
        ui: &mut egui::Ui,
        record: &Exchange,
        body_controls: BodyControls<'_>,
        lang: Language,
        actions: &mut Vec<AppAction>,
    ) {
        let palette = Palette::of(ui);
        let (status, tone) = outcome_view::detail_status(record, lang);
        egui::Frame::new()
            .inner_margin(Layout::PANE_ROW_MARGIN)
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.set_min_height(Layout::INPUT_HEIGHT);
                    ui.label(
                        egui::RichText::new(status)
                            .font(fonts::data())
                            .color(palette.status(tone)),
                    );
                    if self.tab != Tab::Timing && !record.outcome().is_in_flight() {
                        let elapsed = outcome_view::elapsed_millis(record.elapsed());
                        ui.label(
                            egui::RichText::new(format!("{elapsed:.1} ms"))
                                .font(fonts::data())
                                .color(palette.secondary),
                        );
                    }
                });
            });
        let Outcome::Response(response) = record.outcome() else {
            return;
        };
        let text = lang.detail();
        chrome::pane_header(ui, "replay-response-tabs", |ui| {
            controls::tab_list(ui, lang.shared().response, |ui| {
                for (tab, label) in [
                    (Tab::Body, text.body),
                    (Tab::Headers, text.headers),
                    (Tab::Timing, text.timing),
                ] {
                    if controls::text_tab(ui, self.tab == tab, label).clicked() {
                        self.tab = tab;
                    }
                }
            });
        });
        egui::ScrollArea::vertical()
            .id_salt(("replay-response-scroll", record.id(), self.tab))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                match self.tab {
                    Tab::Headers => headers_tab::show_response(ui, response.headers(), lang),
                    Tab::Timing => timing_tab::show(ui, record, lang),
                    Tab::Body => {
                        let mut panel = self.widgets.body_panel(
                            record.id(),
                            body_controls,
                            self.mode,
                            None,
                            lang,
                        );
                        body_tab::show(ui, record, body_tab::Scope::Response, &mut panel, actions);
                        self.mode = panel.mode;
                        actions.extend(panel.copied.map(AppAction::CopyText));
                    }
                }
            });
    }
}
