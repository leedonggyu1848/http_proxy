//! The Headers tab: query parameters, request and response headers, and
//! tunnel details as one key-value tree (D24).

use eframe::egui;
use http_inspector_app::analysis::filter::FilterKey;
use http_inspector_app::content::format::form;
use http_inspector_app::exchange::http_semantics::{REDACTED_VALUE, urlencoded};
use http_inspector_app::exchange::{Exchange, HeaderPreview, Outcome, TunnelPreview};

use crate::AppAction;
use crate::detail::search::{Query, highlight};
use crate::i18n::{Language, domain};
use crate::requests::filter_menu;
use crate::requests::outcome_view;
use crate::style::fonts;
use crate::style::theme::{MatchColors, Palette};
use crate::workbench::{text, tree};

/// Shows the groups of `record`. `search` marks matches in header names and
/// values when the active search covers headers. Each header row offers
/// filter terms in its context menu; returns the one the user picked.
pub(super) fn show(
    ui: &mut egui::Ui,
    record: &Exchange,
    search: Option<&Query>,
    field_menu_enabled: bool,
    lang: Language,
) -> Option<AppAction> {
    let rows = Rows {
        key_width: tree::key_width(ui.available_width()),
        search,
        field_menu_enabled,
        lang,
        filter: std::cell::Cell::new(None),
    };
    let request = record.request();
    if let Some(query) = urlencoded::split_target(request.target()).query {
        let pairs = form::pairs(query);
        if !pairs.is_empty() {
            tree::group(
                ui,
                "inspector-query",
                lang.detail().query,
                Some(pairs.len()),
                |ui| {
                    for (key, value) in &pairs {
                        let _ = rows.pair(ui, &form::visible(key), &form::visible(value), false);
                    }
                },
            );
        }
    }
    rows.headers(
        ui,
        ("inspector-request", FilterKey::RequestHeader),
        lang.shared().request,
        request.headers(),
    );
    match record.outcome() {
        Outcome::Response(response) => {
            rows.headers(
                ui,
                ("inspector-response", FilterKey::ResponseHeader),
                lang.shared().response,
                response.headers(),
            );
            if let Some(upgrade) = response.upgrade() {
                tunnel_group(ui, &rows, upgrade, false);
            }
        }
        Outcome::Tunnel(tunnel) => tunnel_group(ui, &rows, tunnel, true),
        _ => {}
    }
    rows.filter.take()
}

pub(super) fn show_response(ui: &mut egui::Ui, headers: &HeaderPreview, lang: Language) {
    let rows = Rows {
        key_width: tree::key_width(ui.available_width()),
        search: None,
        field_menu_enabled: false,
        lang,
        filter: std::cell::Cell::new(None),
    };
    rows.headers(
        ui,
        ("replay-response", FilterKey::ResponseHeader),
        lang.shared().response,
        headers,
    );
}

/// How the key-value rows of one record are drawn.
struct Rows<'a> {
    key_width: f32,
    search: Option<&'a Query>,
    field_menu_enabled: bool,
    lang: Language,
    /// The filter term picked from a header row's context menu.
    filter: std::cell::Cell<Option<AppAction>>,
}

impl Rows<'_> {
    fn headers(
        &self,
        ui: &mut egui::Ui,
        (id, key): (&str, FilterKey),
        title: &str,
        headers: &HeaderPreview,
    ) {
        let entries = headers.entries();
        let lang = self.lang;
        tree::group(ui, id, title, Some(entries.len()), |ui| {
            for header in entries {
                let masked = header.value() == REDACTED_VALUE;
                let row = self.pair(ui, header.name(), header.value(), masked);
                row.context_menu(|ui| {
                    let term = format!("{}={}", header.name(), header.value());
                    if let Some(action) =
                        filter_menu::items(ui, key, &term, self.field_menu_enabled, lang)
                    {
                        self.filter.set(Some(action));
                    }
                });
            }
            if headers.omitted() {
                tree::row(ui, tree::TreeRow::new(1, ""), |ui| {
                    ui.label(
                        egui::RichText::new(lang.detail().headers_omitted)
                            .color(Palette::of(ui).warning),
                    );
                });
            }
        });
    }

    /// One key-value row at depth 1. A masked value is `text.secondary`, so
    /// it reads as a placeholder rather than data.
    fn pair(&self, ui: &mut egui::Ui, key: &str, value: &str, masked: bool) -> egui::Response {
        let palette = Palette::of(ui);
        let value_color = if masked {
            palette.secondary
        } else {
            palette.text
        };
        // Assistive technology reads the row as one item, so its name
        // carries the value too, as the row shows it.
        let name = format!("{key}: {value}");
        // The row takes clicks so that its context menu offers filter terms;
        // drags still select the text inside.
        tree::row(
            ui,
            tree::TreeRow::new(1, &name).clickable(),
            |ui| match self.search {
                Some(query) => {
                    let colors = MatchColors::for_theme(ui.ctx().theme());
                    let key_job = highlight::plain(
                        key,
                        &query.terms,
                        fonts::control(),
                        palette.secondary,
                        colors,
                    );
                    let value_job =
                        highlight::plain(value, &query.terms, fonts::data(), value_color, colors);
                    tree::key_value(ui, self.key_width, key_job, value_job);
                }
                None => tree::key_value(
                    ui,
                    self.key_width,
                    tree::key_text(ui, key),
                    tree::value_text(ui, value).color(value_color),
                ),
            },
        )
        .response
    }
}

/// What a CONNECT tunnel or upgraded connection recorded: its state, bytes
/// each way, and duration.
fn tunnel_group(ui: &mut egui::Ui, rows: &Rows<'_>, tunnel: &TunnelPreview, connect_hint: bool) {
    let lang = rows.lang;
    let detail = lang.detail();
    let snapshot = tunnel.snapshot();
    let duration = text::milliseconds(outcome_view::elapsed_millis(snapshot.duration()));
    let pairs = [
        (
            detail.tunnel_state,
            domain::tunnel_state(lang, snapshot.state()),
        ),
        (
            detail.tunnel_sent,
            text::byte_count(snapshot.client_to_upstream()),
        ),
        (
            detail.tunnel_received,
            text::byte_count(snapshot.upstream_to_client()),
        ),
        (detail.duration, duration),
    ];
    let header = tree::group(ui, "inspector-tunnel", lang.shared().tunnel, None, |ui| {
        for (key, value) in &pairs {
            let _ = rows.pair(ui, key, value, false);
        }
    });
    if connect_hint {
        header.on_hover_text(lang.shared().tooltips.tunnel_hint);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use http::{HeaderName, HeaderValue, Method, StatusCode};
    use http_inspector_app::exchange::{ExchangeBuilder, ResponseFixture};

    #[test]
    fn header_rows_announce_name_and_value() -> Result<(), Box<dyn std::error::Error>> {
        let record = ExchangeBuilder::http(Method::GET, "http://example.test/a")?
            .header(
                HeaderName::from_static("accept"),
                HeaderValue::from_static("application/json"),
            )
            .respond(ResponseFixture::new(StatusCode::OK).header(
                HeaderName::from_static("content-type"),
                HeaderValue::from_static("text/plain"),
            ))?;
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let _ = show(ui, &record, None, true, Language::English);
        });
        output.textures_delta.clear();
        let tree = output
            .platform_output
            .accesskit_update
            .ok_or("missing accessibility tree")?;
        for name in ["accept: application/json", "content-type: text/plain"] {
            assert!(
                tree.nodes.iter().any(|(_, node)| {
                    node.role() == egui::Role::TreeItem && node.label() == Some(name)
                }),
                "missing tree item {name}"
            );
        }
        Ok(())
    }

    #[test]
    fn upgraded_response_shows_tunnel_summary_group() -> Result<(), Box<dyn std::error::Error>> {
        use http_inspector_app::exchange::websocket_exchange_fixture;

        let record = websocket_exchange_fixture("http://example.test/ws", [], None, true);
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let _ = show(ui, &record, None, true, Language::English);
        });
        output.textures_delta.clear();
        let tree = output
            .platform_output
            .accesskit_update
            .ok_or("missing accessibility tree")?;
        for prefix in ["State: Closed", "Sent: ", "Received: ", "Duration: "] {
            assert!(
                tree.nodes.iter().any(|(_, node)| {
                    node.role() == egui::Role::TreeItem
                        && node.label().is_some_and(|label| label.starts_with(prefix))
                }),
                "missing tunnel item starting with {prefix}"
            );
        }
        Ok(())
    }
}
