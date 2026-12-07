use eframe::egui;
use http_inspector_app::analysis::url_map::NodeStats;

use super::{MultiMetrics, show_multi};
use crate::i18n::Language;
use crate::style::tokens::{Tone, tone_color};

struct Rendered {
    text: Vec<String>,
    fills: Vec<egui::Color32>,
}

fn rendered(metrics: &MultiMetrics, stats: &NodeStats) -> Rendered {
    let context = egui::Context::default();
    context.set_theme(egui::Theme::Dark);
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
    let mut result = Rendered {
        text: Vec::new(),
        fills: Vec::new(),
    };
    for clipped in &output.shapes {
        collect_shape(&clipped.shape, &mut result);
    }
    output.textures_delta.clear();
    result
}

fn collect_shape(shape: &egui::Shape, result: &mut Rendered) {
    match shape {
        egui::Shape::Text(item) => result.text.push(item.galley.text().to_owned()),
        egui::Shape::Rect(item) => result.fills.push(item.fill),
        egui::Shape::Vec(items) => {
            for item in items {
                collect_shape(item, result);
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
    let result = rendered(&metrics, &stats);
    assert!(result.text.iter().any(|item| item == "Errors"));
    assert!(result.text.iter().any(|item| item == "6"));
    assert!(result.text.iter().any(|item| item == "Status"));
    assert!(result.text.iter().any(|item| item == "2xx 3"));
    assert!(result.text.iter().all(|item| item != "4xx 6"));
    assert!(
        result
            .fills
            .contains(&tone_color(Tone::Warning, egui::Theme::Dark))
    );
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
    let text = rendered(&metrics, &stats).text;
    assert!(text.iter().any(|item| item == "Errors"));
    assert!(text.iter().any(|item| item == "Status"));
    assert!(text.iter().any(|item| item == "4xx 3"));
    assert!(text.iter().any(|item| item == "5xx 3"));
}

#[test]
fn normal_bucket_equal_to_error_total_remains_visible() {
    let metrics = MultiMetrics {
        requests: 12,
        errors: 6,
        ..MultiMetrics::default()
    };
    let mut stats = NodeStats::default();
    stats.status.s2xx = 6;
    stats.status.s4xx = 3;
    stats.status.s5xx = 3;
    let text = rendered(&metrics, &stats).text;
    assert!(text.iter().any(|item| item == "2xx 6"));
    assert!(text.iter().any(|item| item == "4xx 3"));
    assert!(text.iter().any(|item| item == "5xx 3"));
}

#[test]
fn sole_server_and_failed_errors_keep_their_danger_tick() {
    for bucket in [1_u8, 2] {
        let metrics = MultiMetrics {
            requests: 2,
            errors: 2,
            ..MultiMetrics::default()
        };
        let mut stats = NodeStats::default();
        if bucket == 1 {
            stats.status.s5xx = 2;
        } else {
            stats.status.failed = 2;
        }
        let result = rendered(&metrics, &stats);
        assert!(result.text.iter().any(|item| item == "Errors"));
        assert!(
            result
                .text
                .iter()
                .all(|item| item != "5xx 2" && item != "Failed 2")
        );
        assert!(
            result
                .fills
                .contains(&tone_color(Tone::Danger, egui::Theme::Dark))
        );
    }
}
