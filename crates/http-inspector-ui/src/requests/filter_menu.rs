use eframe::egui;
use http_inspector_app::analysis::filter::FilterKey;

use crate::AppAction;
use crate::i18n::Language;
use crate::workbench::controls;

pub(crate) fn items(
    ui: &mut egui::Ui,
    key: FilterKey,
    value: &str,
    enabled: bool,
    lang: Language,
) -> Option<AppAction> {
    controls::ghost_style(ui);
    let text = lang.requests();
    for (label, excluded) in [(text.filter_by_value, false), (text.exclude_value, true)] {
        let button = ui
            .add_enabled(enabled, controls::menu_item(label))
            .on_disabled_hover_text(text.tooltips.field_filter_needs_text);
        if button.clicked() {
            ui.close();
            return Some(AppAction::AppendFilter(field_term(key, value, excluded)));
        }
    }
    None
}

pub(crate) fn field_term(key: FilterKey, value: &str, excluded: bool) -> String {
    field_term_any(key, [value], excluded)
}

/// One field term whose comma-separated values match as alternatives.
pub(crate) fn field_term_any<'a>(
    key: FilterKey,
    values: impl IntoIterator<Item = &'a str>,
    excluded: bool,
) -> String {
    let prefix = if excluded { "-" } else { "" };
    let values: Vec<String> = values.into_iter().map(quote_value).collect();
    format!("{prefix}{}:{}", key.name(), values.join(","))
}

/// Requests whose Map domain is one of `hosts`, on any scheme or port.
pub(crate) fn exact_hosts_term<'a>(
    hosts: impl IntoIterator<Item = &'a String>,
    excluded: bool,
) -> String {
    let values: Vec<String> = hosts.into_iter().map(|host| format!("={host}")).collect();
    field_term_any(FilterKey::Host, values.iter().map(String::as_str), excluded)
}

fn quote_value(value: &str) -> String {
    if value
        .chars()
        .any(|c| c.is_whitespace() || matches!(c, ',' | '"' | '\\'))
    {
        let escaped = value.replace('\\', "\\\\").replace('"', "\\\"");
        format!("\"{escaped}\"")
    } else {
        value.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_hosts_term_joins_alternatives_and_quotes_only_when_needed() {
        let hosts = ["app.example.test", "[::1]"].map(str::to_owned);
        assert_eq!(
            exact_hosts_term(&hosts, false),
            "host:=app.example.test,=[::1]"
        );
        assert_eq!(
            exact_hosts_term(&hosts[..1], true),
            "-host:=app.example.test"
        );
        assert_eq!(
            field_term_any(FilterKey::Header, ["a b", "c,d", "e"], false),
            r#"header:"a b","c,d",e"#
        );
    }
}
