//! Right-click menu of a request row: resend, copy, save body, and filter
//! by the clicked field.

use std::borrow::Cow;

use eframe::egui::{self};
use http_inspector_app::analysis::filter::{FilterKey, TargetParts};
use http_inspector_app::exchange::{Exchange, Outcome};

use super::TableMenus;
use super::columns::Field;
use crate::AppAction;
use crate::dialogs::copy_curl;
use crate::i18n::{self, Language};
use crate::requests::filter_menu;
use crate::workbench::controls;
use http_inspector_app::storage::SaveFormat;

/// Offers resending, copying, or saving a body of the row's request on right click.
pub(super) fn row_menu(
    response: &egui::Response,
    record: &Exchange,
    menus: TableMenus<'_>,
    field: Field,
) -> Option<AppAction> {
    let lang = menus.lang;
    let mut action = None;
    response.context_menu(|ui| {
        controls::ghost_style(ui);
        if let Some((key, value)) = field_filter(field, record) {
            action = filter_menu::items(ui, key, &value, menus.filter_enabled, lang);
            ui.separator();
        }
        if ui
            .add_enabled(
                record.source() != http_inspector_app::exchange::CaptureSource::Connect,
                controls::menu_item(lang.shared().edit_and_resend),
            )
            .clicked()
        {
            action = Some(AppAction::OpenReplay(record.id()));
            ui.close();
        }
        if copy_curl::copy_button(ui, record, lang).clicked() {
            action = Some(AppAction::CopyCurl(record.id()));
            ui.close();
        }
        ui.separator();
        if let Some(side) =
            save_body_items(ui, record, !menus.saving_body, menus.save_directory, lang)
        {
            action = Some(AppAction::SaveBody(
                record.clone(),
                side,
                SaveFormat::Decoded,
            ));
            ui.close();
        }
    });
    action
}

fn save_body_items(
    ui: &mut egui::Ui,
    record: &Exchange,
    idle: bool,
    save_directory: &str,
    lang: Language,
) -> Option<http_inspector_app::exchange::BodySide> {
    let text = lang.requests();
    let tooltip = i18n::requests::save_body_tooltip(lang, save_directory);
    let has_response = matches!(
        record.outcome(),
        http_inspector_app::exchange::Outcome::Response(_)
    );
    let mut chosen = None;
    for (side, label, enabled) in [
        (
            http_inspector_app::exchange::BodySide::Response,
            text.save_response_body,
            has_response,
        ),
        (
            http_inspector_app::exchange::BodySide::Request,
            text.save_request_body,
            record.request().body().is_some(),
        ),
    ] {
        if ui
            .add_enabled(enabled && idle, controls::menu_item(label))
            .on_hover_text(&tooltip)
            .on_disabled_hover_text(text.tooltips.save_body_disabled)
            .clicked()
        {
            chosen = Some(side);
        }
    }
    chosen
}

pub(super) fn field_filter(field: Field, record: &Exchange) -> Option<(FilterKey, Cow<'_, str>)> {
    match field {
        Field::Method => Some((
            FilterKey::Method,
            Cow::Borrowed(record.request().method().as_str()),
        )),
        Field::Target => {
            let host = TargetParts::of(record.request().target()).host;
            (!host.is_empty()).then_some((FilterKey::Host, Cow::Borrowed(host)))
        }
        Field::Status => match record.outcome() {
            Outcome::Response(response) => Some((
                FilterKey::Status,
                Cow::Owned(response.status().as_u16().to_string()),
            )),
            _ => None,
        },
        _ => None,
    }
}
