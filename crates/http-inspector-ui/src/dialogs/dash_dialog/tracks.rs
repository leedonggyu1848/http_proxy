//! Video and audio representation selection tables for the DASH dialog.

use eframe::egui::{self, RichText};
use egui_extras::{Column, TableBuilder};
use http_inspector_app::dash::{
    DashContainer, DashExcluded, DashManifest, DashRepresentation, DashTrackKind,
};

use crate::dialogs::media::widgets::header_col;
use crate::i18n::{Language, domain};
use crate::style::theme::Palette;
use crate::style::tokens::{Layout, Space, TypeScale};
use crate::workbench::table_rows::paint_row_cell;

const ROW_LEAD: f32 = Layout::SELECTION_BAR_WIDTH + Space::S;

/// Audio row chosen by the user: either a representation index or video-only.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum AudioPick {
    Track(usize),
    None,
}

impl AudioPick {
    pub(super) const fn as_option(self) -> Option<usize> {
        match self {
            Self::Track(index) => Some(index),
            Self::None => None,
        }
    }
}

enum VideoRow<'a> {
    Supported(usize, &'a DashRepresentation),
    Excluded(&'a DashExcluded),
}

enum AudioRow<'a> {
    Supported(usize, &'a DashRepresentation),
    None,
    Excluded(&'a DashExcluded),
}

struct TrackCells<'a> {
    lead: &'a str,
    bitrate: &'a str,
    codec: &'a str,
    id: &'a str,
}

/// Formats bits per second like HLS (`2.50 Mbps` / `800 kbps`).
pub(super) fn format_bitrate(bps: u64) -> String {
    if bps == 0 {
        return "—".to_owned();
    }
    if bps >= 1_000_000 {
        #[expect(
            clippy::cast_precision_loss,
            reason = "bitrate display only needs two decimal digits in Mbps"
        )]
        let mbps = bps as f64 / 1_000_000.0;
        format!("{mbps:.2} Mbps")
    } else {
        format!("{} kbps", bps / 1_000)
    }
}

fn resolution_label(rep: &DashRepresentation) -> String {
    match (rep.width, rep.height) {
        (Some(width), Some(height)) => format!("{width}x{height}"),
        (None, Some(height)) => format!("{height}p"),
        _ => rep
            .label
            .as_deref()
            .filter(|label| !label.is_empty())
            .unwrap_or("—")
            .to_owned(),
    }
}

fn audio_lead_label(rep: &DashRepresentation) -> String {
    let lang = rep.language.as_deref().filter(|s| !s.is_empty());
    let label = rep.label.as_deref().filter(|s| !s.is_empty());
    match (lang, label) {
        (Some(lang), Some(label)) if !label.eq_ignore_ascii_case(lang) => {
            format!("{lang} · {label}")
        }
        (Some(lang), _) => lang.to_owned(),
        (None, Some(label)) => label.to_owned(),
        (None, None) => "—".to_owned(),
    }
}

fn codec_label(rep: &DashRepresentation) -> &str {
    rep.codecs
        .as_deref()
        .filter(|codecs| !codecs.is_empty())
        .unwrap_or(match rep.container {
            DashContainer::Fmp4 => "fMP4",
            DashContainer::MpegTs => "MPEG-TS",
        })
}

fn render_track_table(
    ui: &mut egui::Ui,
    id: &str,
    lead_header: &str,
    row_count: usize,
    lang: Language,
    mut render_row: impl FnMut(&mut egui_extras::TableRow<'_, '_>, usize),
) {
    let dash = lang.dash();
    let cols = Layout::DASH_TRACK_COLUMNS;
    let visible_rows = u8::try_from(row_count.clamp(1, 4)).unwrap_or(4);
    let needs_scroll = row_count > 4;
    let body_height =
        (f32::from(visible_rows) * Layout::TABLE_ROW_HEIGHT).min(Layout::DASH_TRACKS_HEIGHT);

    ui.push_id(id, |ui| {
        ui.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);
        TableBuilder::new(ui)
            .striped(false)
            .vscroll(needs_scroll)
            .sense(egui::Sense::click())
            .auto_shrink([false, false])
            .min_scrolled_height(body_height)
            .max_scroll_height(body_height)
            .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
            .column(Column::exact(cols.lead))
            .column(Column::exact(cols.bitrate))
            .column(Column::remainder().at_least(cols.codec_min))
            .column(Column::exact(cols.id))
            .header(Layout::TABLE_HEADER_HEIGHT, |mut header| {
                header_col(&mut header, lead_header, false, ROW_LEAD, false);
                header_col(&mut header, dash.col_bitrate, true, Space::MD, false);
                header_col(&mut header, dash.col_codec, false, Space::S, false);
                header_col(&mut header, dash.col_id, false, Space::S, true);
            })
            .body(|mut body| {
                body.ui_mut().style_mut().interaction.selectable_labels = false;
                body.rows(Layout::TABLE_ROW_HEIGHT, row_count, |mut row| {
                    let index = row.index();
                    render_row(&mut row, index);
                });
            });
    });
}

pub(super) fn render_video_table(
    ui: &mut egui::Ui,
    manifest: &DashManifest,
    selected_primary: usize,
    locked: bool,
    lang: Language,
) -> Option<usize> {
    let palette = Palette::of(ui);
    let dash = lang.dash();
    ui.label(
        RichText::new(dash.video)
            .size(TypeScale::PANEL_TITLE)
            .color(palette.secondary),
    );

    let mut rows: Vec<VideoRow<'_>> = manifest
        .primary_candidates()
        .map(|(index, rep)| VideoRow::Supported(index, rep))
        .collect();
    rows.extend(
        manifest
            .excluded
            .iter()
            .filter(|excluded| excluded.kind != Some(DashTrackKind::Audio))
            .map(VideoRow::Excluded),
    );

    let mut clicked_row = None;
    render_track_table(
        ui,
        "dash-video-table",
        dash.col_resolution,
        rows.len(),
        lang,
        |row, idx| {
            let Some(item) = rows.get(idx) else {
                return;
            };
            match *item {
                VideoRow::Supported(index, rep) => {
                    let is_selected = index == selected_primary;
                    row.set_selected(is_selected);
                    let lead = resolution_label(rep);
                    let bitrate = format_bitrate(rep.bandwidth);
                    let cells = TrackCells {
                        lead: &lead,
                        bitrate: &bitrate,
                        codec: codec_label(rep),
                        id: &rep.id,
                    };
                    let cell_clicked = render_track_row(row, &cells, is_selected, &palette);
                    if !locked && (row.response().clicked() || cell_clicked) {
                        clicked_row = Some(index);
                    }
                }
                VideoRow::Excluded(excluded) => {
                    render_excluded_row(row, excluded, &palette, lang);
                }
            }
        },
    );
    clicked_row
}

pub(super) fn render_audio_table(
    ui: &mut egui::Ui,
    manifest: &DashManifest,
    selected_audio: Option<usize>,
    locked: bool,
    lang: Language,
) -> Option<AudioPick> {
    let mut rows: Vec<AudioRow<'_>> = manifest
        .audio_candidates()
        .map(|(index, rep)| AudioRow::Supported(index, rep))
        .collect();
    let has_supported = !rows.is_empty();
    let excluded_audio: Vec<&DashExcluded> = manifest
        .excluded
        .iter()
        .filter(|excluded| excluded.kind == Some(DashTrackKind::Audio))
        .collect();
    if !has_supported && excluded_audio.is_empty() {
        return None;
    }
    if has_supported {
        rows.push(AudioRow::None);
    }
    rows.extend(excluded_audio.into_iter().map(AudioRow::Excluded));

    let palette = Palette::of(ui);
    let dash = lang.dash();
    ui.label(
        RichText::new(dash.audio)
            .size(TypeScale::PANEL_TITLE)
            .color(palette.secondary),
    );

    let mut clicked_row = None;
    render_track_table(
        ui,
        "dash-audio-table",
        dash.col_language,
        rows.len(),
        lang,
        |row, idx| {
            let Some(item) = rows.get(idx) else {
                return;
            };
            match *item {
                AudioRow::Supported(index, rep) => {
                    let is_selected = selected_audio == Some(index);
                    row.set_selected(is_selected);
                    let lead = audio_lead_label(rep);
                    let bitrate = format_bitrate(rep.bandwidth);
                    let cells = TrackCells {
                        lead: &lead,
                        bitrate: &bitrate,
                        codec: codec_label(rep),
                        id: &rep.id,
                    };
                    let cell_clicked = render_track_row(row, &cells, is_selected, &palette);
                    if !locked && (row.response().clicked() || cell_clicked) {
                        clicked_row = Some(AudioPick::Track(index));
                    }
                }
                AudioRow::None => {
                    let is_selected = selected_audio.is_none();
                    row.set_selected(is_selected);
                    let cells = TrackCells {
                        lead: dash.no_audio,
                        bitrate: "—",
                        codec: "—",
                        id: "—",
                    };
                    let cell_clicked = render_track_row(row, &cells, is_selected, &palette);
                    if !locked && (row.response().clicked() || cell_clicked) {
                        clicked_row = Some(AudioPick::None);
                    }
                }
                AudioRow::Excluded(excluded) => {
                    render_excluded_row(row, excluded, &palette, lang);
                }
            }
        },
    );
    clicked_row
}

fn render_track_row(
    row: &mut egui_extras::TableRow<'_, '_>,
    cells: &TrackCells<'_>,
    is_selected: bool,
    palette: &Palette,
) -> bool {
    let mut cell_clicked = false;
    row.col(|ui| {
        paint_row_cell(ui, is_selected, false);
        ui.add_space(ROW_LEAD);
        let resp = ui.add(
            egui::Label::new(RichText::new(cells.lead).monospace().size(TypeScale::DATA))
                .truncate()
                .sense(egui::Sense::click()),
        );
        cell_clicked |= resp.clicked();
    });
    row.col(|ui| {
        paint_row_cell(ui, false, false);
        cell_clicked |= ui
            .with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(Space::MD);
                ui.add(
                    egui::Label::new(
                        RichText::new(cells.bitrate)
                            .monospace()
                            .size(TypeScale::DATA)
                            .color(palette.secondary),
                    )
                    .truncate()
                    .sense(egui::Sense::click()),
                )
                .clicked()
            })
            .inner;
    });
    row.col(|ui| {
        paint_row_cell(ui, false, false);
        ui.add_space(Space::S);
        let resp = ui.add(
            egui::Label::new(
                RichText::new(cells.codec)
                    .monospace()
                    .size(TypeScale::DATA)
                    .color(palette.secondary),
            )
            .truncate()
            .sense(egui::Sense::click()),
        );
        cell_clicked |= resp.clicked();
    });
    row.col(|ui| {
        paint_row_cell(ui, false, true);
        ui.add_space(Space::S);
        let resp = ui.add(
            egui::Label::new(
                RichText::new(cells.id)
                    .monospace()
                    .size(TypeScale::DATA)
                    .color(palette.secondary),
            )
            .truncate()
            .sense(egui::Sense::click()),
        );
        cell_clicked |= resp.clicked();
    });
    cell_clicked
}

fn render_excluded_row(
    row: &mut egui_extras::TableRow<'_, '_>,
    excluded: &DashExcluded,
    palette: &Palette,
    lang: Language,
) {
    let dash = lang.dash();
    let reason = domain::dash_unsupported(lang, &excluded.reason);
    let id = excluded.id.as_deref().unwrap_or("—");
    row.col(|ui| {
        paint_row_cell(ui, false, false);
        ui.add_space(ROW_LEAD);
        ui.add(
            egui::Label::new(
                RichText::new(dash.unsupported)
                    .monospace()
                    .size(TypeScale::DATA)
                    .color(palette.secondary),
            )
            .truncate(),
        )
        .on_hover_text(reason);
    });
    row.col(|ui| {
        paint_row_cell(ui, false, false);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.add_space(Space::MD);
            ui.label(
                RichText::new("—")
                    .monospace()
                    .size(TypeScale::DATA)
                    .color(palette.secondary),
            );
        });
    });
    row.col(|ui| {
        paint_row_cell(ui, false, false);
        ui.add_space(Space::S);
        ui.add(
            egui::Label::new(
                RichText::new(reason)
                    .size(TypeScale::DATA)
                    .color(palette.secondary),
            )
            .truncate(),
        )
        .on_hover_text(reason);
    });
    row.col(|ui| {
        paint_row_cell(ui, false, true);
        ui.add_space(Space::S);
        ui.add(
            egui::Label::new(
                RichText::new(id)
                    .monospace()
                    .size(TypeScale::DATA)
                    .color(palette.secondary),
            )
            .truncate(),
        );
    });
}
