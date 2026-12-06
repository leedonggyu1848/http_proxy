//! Categorical text color of an HTTP method in the request list.

use eframe::egui::{Color32, Theme};
use http::Method;

use crate::style::tokens::{Category, ThemeTokens};

/// How a request method is colored in the request table.
///
/// The five common methods use categorical tokens (D1, D9) so status colors
/// stay reserved for errors and exceptions (D2). Other methods keep the
/// default primary text color.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum MethodTone {
    Get,
    Post,
    Put,
    Patch,
    Delete,
    Other,
}

impl MethodTone {
    #[cfg(test)]
    pub(super) const ALL: [Self; 6] = [
        Self::Get,
        Self::Post,
        Self::Put,
        Self::Patch,
        Self::Delete,
        Self::Other,
    ];

    pub(crate) const fn of(method: &Method) -> Self {
        match *method {
            Method::GET => Self::Get,
            Method::POST => Self::Post,
            Method::PUT => Self::Put,
            Method::PATCH => Self::Patch,
            Method::DELETE => Self::Delete,
            _ => Self::Other,
        }
    }

    pub(crate) fn of_str(method: &str) -> Self {
        match method {
            "GET" => Self::Get,
            "POST" => Self::Post,
            "PUT" => Self::Put,
            "PATCH" => Self::Patch,
            "DELETE" => Self::Delete,
            _ => Self::Other,
        }
    }

    pub(crate) const fn color(self, theme: Theme) -> Color32 {
        let tokens = ThemeTokens::for_theme(theme);
        match self {
            Self::Get => tokens.category(Category::BlueSlate),
            Self::Post => tokens.category(Category::Teal),
            Self::Put => tokens.category(Category::Indigo),
            Self::Patch => tokens.category(Category::Ochre),
            Self::Delete => tokens.category(Category::Plum),
            Self::Other => tokens.text.primary,
        }
    }
}
