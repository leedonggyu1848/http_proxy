use super::{menu_layout, toggle_action, toggle_label};
use crate::AppAction;
use crate::i18n::Language;
use eframe::egui;

#[test]
fn toggle_label_follows_the_proxy_state_in_both_languages() {
    assert_eq!(toggle_label(false, Language::English), "Start");
    assert_eq!(toggle_label(true, Language::English), "Stop");
    assert_eq!(toggle_label(false, Language::Korean), "시작");
    assert_eq!(toggle_label(true, Language::Korean), "중지");
}

#[test]
fn toggle_action_starts_a_stopped_proxy_and_stops_a_running_one() {
    assert!(matches!(toggle_action(false), AppAction::StartProxy));
    assert!(matches!(toggle_action(true), AppAction::StopProxy));
}

#[test]
fn menu_rows_fill_the_menu_width() -> Result<(), &'static str> {
    let ctx = egui::Context::default();
    let mut widths = Vec::new();
    let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
        ui.set_width(240.0);
        ui.with_layout(menu_layout(), |ui| {
            widths.push((
                ui.available_width(),
                ui.button("Copy proxy URL").rect.width(),
            ));
        });
    });
    output.textures_delta.clear();
    let &(available, row) = widths.first().ok_or("row not measured")?;
    assert!((available - row).abs() < 0.5, "row {row} of {available}");
    Ok(())
}
