//! Optional, one-attempt `Cookie` and `Authorization` inputs shared by the media dialogs.
//!
//! The values live only in [`ManualInput`]. It has no `Debug`, no `Clone`, and is
//! never part of an action; the dialog hands the strings to the app layer by
//! value when a download starts. Every state change that makes the shown origin
//! or plan stale drops them, and the widgets never keep egui undo history.

use eframe::egui;
use http_inspector_app::hls::{ManualAuth, ManualCredentialsError};

use crate::style::theme::Palette;
use crate::style::tokens::{Space, TypeScale};
use crate::workbench::field::{self, Field};

const COOKIE: &str = "Cookie";
const AUTHORIZATION: &str = "Authorization";

/// Per-dialog identity and wording: the egui id scope keeps each dialog's inputs
/// exclusive, and the two messages come from that dialog's catalog.
#[derive(Clone, Copy)]
pub(super) struct ManualScope {
    pub(super) id: &'static str,
    pub(super) invalid: &'static str,
    pub(super) unavailable: &'static str,
}

#[derive(Default)]
pub(super) struct ManualInput {
    /// Origin label that was shown next to the inputs when the values were typed.
    origin: Option<String>,
    cookie: String,
    authorization: String,
    cookie_invalid: bool,
    authorization_invalid: bool,
    unavailable: bool,
}

impl ManualInput {
    /// Drops both values and every error.
    pub(super) fn clear(&mut self) {
        *self = Self::default();
    }

    /// Follows the origin of the selected plan; a different origin drops the values.
    pub(super) fn follow(&mut self, origin: Option<String>) {
        if self.origin != origin {
            self.clear();
            self.origin = origin;
        }
    }

    pub(super) const fn is_shown(&self) -> bool {
        self.origin.is_some()
    }

    /// Moves the values out for one download attempt, leaving the inputs empty.
    ///
    /// The origin stays, so a rejection shown afterwards survives the next render
    /// while the same plan is selected. With no origin on screen the label is
    /// empty, which the app layer rejects for any non-blank value.
    pub(super) fn take_auth(&mut self) -> ManualAuth {
        let cookie = std::mem::take(&mut self.cookie);
        let authorization = std::mem::take(&mut self.authorization);
        self.cookie_invalid = false;
        self.authorization_invalid = false;
        self.unavailable = false;
        ManualAuth {
            displayed_origin: self.origin.clone().unwrap_or_default(),
            cookie,
            authorization,
        }
    }

    /// Shows which field was rejected after a failed start. Values are already dropped.
    pub(super) const fn reject(&mut self, error: ManualCredentialsError) {
        match error {
            ManualCredentialsError::InvalidCookie => self.cookie_invalid = true,
            ManualCredentialsError::InvalidAuthorization => self.authorization_invalid = true,
            ManualCredentialsError::NotEligible | ManualCredentialsError::OriginMismatch => {
                self.unavailable = true;
            }
        }
    }

    #[cfg(test)]
    pub(super) fn set_values(&mut self, cookie: &str, authorization: &str) {
        cookie.clone_into(&mut self.cookie);
        authorization.clone_into(&mut self.authorization);
    }

    #[cfg(test)]
    pub(super) fn cookie_value(&self) -> &str {
        &self.cookie
    }

    #[cfg(test)]
    pub(super) const fn values_empty(&self) -> bool {
        self.cookie.is_empty() && self.authorization.is_empty()
    }

    #[cfg(test)]
    pub(super) const fn invalid_flags(&self) -> (bool, bool) {
        (self.cookie_invalid, self.authorization_invalid)
    }

    pub(super) const fn is_unavailable(&self) -> bool {
        self.unavailable
    }

    /// The fixed reason a rejected start leaves behind when no inputs are shown.
    pub(super) fn show_unavailable(ui: &mut egui::Ui, scope: ManualScope) {
        let palette = Palette::of(ui);
        ui.add(egui::Label::new(
            egui::RichText::new(scope.unavailable).color(palette.error),
        ));
    }

    /// Renders the origin and both masked inputs.
    pub(super) fn show(&mut self, ui: &mut egui::Ui, scope: ManualScope) {
        let Some(origin) = self.origin.clone() else {
            return;
        };
        let palette = Palette::of(ui);
        ui.add(
            egui::Label::new(
                egui::RichText::new(&origin)
                    .monospace()
                    .size(TypeScale::STATUS)
                    .color(palette.secondary),
            )
            .wrap(),
        );
        let cookie_error = self.cookie_invalid.then_some(scope.invalid);
        let authorization_error = self.authorization_invalid.then_some(scope.invalid);
        let mut cookie_changed = false;
        let mut authorization_changed = false;
        ui.columns_const(|[left, right]| {
            cookie_changed = secret_field(left, scope.id, &mut self.cookie, COOKIE, cookie_error);
            authorization_changed = secret_field(
                right,
                scope.id,
                &mut self.authorization,
                AUTHORIZATION,
                authorization_error,
            );
        });
        if cookie_changed {
            self.cookie_invalid = false;
            self.unavailable = false;
        }
        if authorization_changed {
            self.authorization_invalid = false;
            self.unavailable = false;
        }
        if self.unavailable {
            ui.add(egui::Label::new(
                egui::RichText::new(scope.unavailable).color(palette.error),
            ));
        }
    }
}

pub(super) fn input_id(scope: &str, label: &str) -> egui::Id {
    egui::Id::unique(("manual-input", scope, label))
}

/// Id of the `Cookie` input in `scope`.
#[cfg(test)]
pub(super) fn cookie_id(scope: &str) -> egui::Id {
    input_id(scope, COOKIE)
}

/// A masked single-line input whose egui undo history is wiped every frame, so
/// Ctrl+Z cannot bring back text that was cleared or dropped.
fn secret_field(
    ui: &mut egui::Ui,
    scope: &str,
    text: &mut String,
    label: &str,
    error: Option<&str>,
) -> bool {
    ui.spacing_mut().item_spacing.y = Space::XS;
    ui.label(label);
    let id = input_id(scope, label);
    let width = ui.available_width();
    let response = field::single_line_with(
        ui,
        text,
        Field::new(width).monospace().password(true).error(error),
        |_| {},
        None,
        |ui, edit| {
            let mut output = edit.id(id).show(ui);
            output.state.clear_undoer();
            output.state.store(ui.ctx(), output.response.id);
            output.response.response
        },
    );
    let changed = response.changed();
    let _ = response.accessible_name(label);
    changed
}
