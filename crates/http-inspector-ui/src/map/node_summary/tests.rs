use eframe::egui;
use http_inspector_app::analysis::url_map::NodeStats;

use super::{MultiMetrics, show_multi};
use crate::i18n::Language;

fn drawn_text(metrics: &MultiMetrics, stats: &NodeStats) -> Vec<String> {
    let context = egui::Context::default();
    let mut output = context.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(600.0, 300.0),
            )),
            ..Default::default()
        },
        |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                show_multi(ui, metrics, Some(stats), Language::English);
            });
        },
    );
    let mut text = Vec::new();
    for clipped in &output.shapes {
        collect_text(&clipped.shape, &mut text);
    }
    output.textures_delta.clear();
    text
}

fn collect_text(shape: &egui::Shape, text: &mut Vec<String>) {
    match shape {
        egui::Shape::Text(item) => text.push(item.galley.text().to_owned()),
        egui::Shape::Vec(items) => {
            for item in items {
                collect_text(item, text);
            }
        }
        _ => {}
    }
}

#[test]
fn multi_summary_does_not_repeat_an_error_total_as_its_only_error_bucket() {
    let metrics = MultiMetrics {
        requests: 9,
        errors: 6,
        ..MultiMetrics::default()
    };
    let mut stats = NodeStats::default();
    stats.status.s2xx = 3;
    stats.status.s4xx = 6;
    let text = drawn_text(&metrics, &stats);
    assert!(text.iter().any(|item| item == "Errors"));
    assert!(text.iter().any(|item| item == "6"));
    assert!(text.iter().all(|item| item != "4xx 6" && item != "Status"));
}

#[test]
fn multi_summary_retains_distinct_status_buckets() {
    let metrics = MultiMetrics {
        requests: 9,
        errors: 6,
        ..MultiMetrics::default()
    };
    let mut stats = NodeStats::default();
    stats.status.s2xx = 3;
    stats.status.s4xx = 3;
    stats.status.s5xx = 3;
    let text = drawn_text(&metrics, &stats);
    assert!(text.iter().any(|item| item == "Errors"));
    assert!(text.iter().any(|item| item == "Status"));
    assert!(text.iter().any(|item| item == "4xx 3"));
    assert!(text.iter().any(|item| item == "5xx 3"));
}
