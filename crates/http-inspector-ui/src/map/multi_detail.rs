//! Aggregate detail for hosts selected in the relationship graph.

use std::collections::BTreeSet;

use eframe::egui::{self, RichText};
use http_inspector_app::analysis::endpoint_schema::EndpointSchemas;
use http_inspector_app::analysis::url_map::{
    DomainEdgeKey, DomainEdgeStats, EdgeKind, NodeStats, RelationshipGraph, ViewNode,
};

use super::endpoint_cache::{EndpointCache, ProjectionStamp};
use super::endpoint_table::{self, EndpointTableState, TableContext, TableScope};
use super::header_controls::GraphCommand;
use super::{MapAction, endpoint_view, node_summary};
use crate::i18n::{self, Language};
use crate::style::fonts;
use crate::style::theme::Palette;
use crate::style::tokens::{Layout, Space};
use crate::workbench::{chrome, controls};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum EdgeGroup {
    Internal,
    Incoming,
    Outgoing,
}

struct Aggregate<'a> {
    totals: node_summary::MultiMetrics,
    edges: Vec<(EdgeGroup, &'a DomainEdgeKey, &'a DomainEdgeStats)>,
}

fn aggregate<'a>(graph: &'a RelationshipGraph, hosts: &BTreeSet<String>) -> Aggregate<'a> {
    let mut totals = node_summary::MultiMetrics::default();
    for host in hosts {
        if let Some(domain) = graph.domains().get(host) {
            totals.requests = totals.requests.saturating_add(domain.request_count);
            totals.errors = totals.errors.saturating_add(domain.error_count);
            totals.bytes = totals.bytes.saturating_add(domain.total_bytes);
            totals.first_party = totals.first_party.saturating_add(domain.first_party_hits);
            totals.third_party = totals.third_party.saturating_add(domain.third_party_hits);
        }
    }
    let edges = graph
        .domain_edges()
        .iter()
        .filter_map(|(key, stats)| {
            match (hosts.contains(&key.from_host), hosts.contains(&key.to_host)) {
                (true, true) => Some((EdgeGroup::Internal, key, stats)),
                (false, true) => Some((EdgeGroup::Incoming, key, stats)),
                (true, false) => Some((EdgeGroup::Outgoing, key, stats)),
                (false, false) => None,
            }
        })
        .collect();
    Aggregate { totals, edges }
}

pub(super) fn header(
    ui: &mut egui::Ui,
    hosts: &BTreeSet<String>,
    lang: Language,
) -> Option<GraphCommand> {
    chrome::pane_header(ui, "map-detail-header", |ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            controls::ghost_style(ui);
            let command = super::MapPanel::graph_selection_actions(ui, lang);
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.add(
                    egui::Label::new(
                        RichText::new(i18n::map::selected_domains(lang, hosts.len()))
                            .font(fonts::panel_title())
                            .color(Palette::of(ui).text),
                    )
                    .truncate(),
                );
            });
            command
        })
        .inner
    })
}

pub(super) struct MultiInput<'a> {
    pub(super) graph: &'a RelationshipGraph,
    pub(super) hosts: &'a BTreeSet<String>,
    pub(super) roots: &'a [ViewNode],
    pub(super) schemas: &'a EndpointSchemas,
    pub(super) stamp: ProjectionStamp,
    pub(super) shortcuts_allowed: bool,
    pub(super) lang: Language,
}

pub(super) fn show(
    ui: &mut egui::Ui,
    input: &MultiInput<'_>,
    cache: &mut EndpointCache,
    table: &mut EndpointTableState,
) -> (Option<MapAction>, Option<String>) {
    let aggregate = aggregate(input.graph, input.hosts);
    let mut status = NodeStats::default();
    for root in input
        .roots
        .iter()
        .filter(|root| input.hosts.contains(root.key.origin.host()))
    {
        status.merge(&root.subtree);
    }
    let (changed, mut selected) =
        cache.sync_multi(input.roots, input.hosts, input.schemas, input.stamp);
    if changed {
        table.clear_focus(ui.ctx());
    }
    let mut action = None;
    let mut clicked_host = None;
    egui::ScrollArea::vertical()
        .id_salt("url-map-detail-scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            node_summary::show_multi(
                ui,
                &aggregate.totals,
                (status.request_count > 0).then_some(&status),
                input.lang,
            );
            for host in input.hosts {
                let response = ui.add(controls::ghost(host, Layout::PANE_BUTTON_HEIGHT));
                if response.clicked() {
                    clicked_host = Some(host.clone());
                }
            }
            edge_section(ui, &aggregate, EdgeGroup::Internal, input.lang);
            edge_section(ui, &aggregate, EdgeGroup::Incoming, input.lang);
            edge_section(ui, &aggregate, EdgeGroup::Outgoing, input.lang);
            if let Some(next) = endpoint_table::show(
                ui,
                &TableContext {
                    scope: TableScope::Hosts(input.hosts),
                    rows: cache.rows(),
                    selected,
                    shortcuts_allowed: input.shortcuts_allowed,
                    lang: input.lang,
                },
                table,
            ) {
                selected = Some(next);
            }
            let doc = cache.sync_selected_multi(input.roots, selected, input.schemas, input.stamp);
            action = endpoint_view::show(ui, doc, input.schemas.skipped_requests(), input.lang);
        });
    (action, clicked_host)
}

fn edge_section(ui: &mut egui::Ui, aggregate: &Aggregate<'_>, group: EdgeGroup, lang: Language) {
    let label = match group {
        EdgeGroup::Internal => lang.map().internal_edges,
        EdgeGroup::Incoming => lang.map().incoming_edges,
        EdgeGroup::Outgoing => lang.map().outgoing_edges,
    };
    let matching: Vec<_> = aggregate
        .edges
        .iter()
        .filter(|(kind, _, _)| *kind == group)
        .collect();
    if matching.is_empty() {
        return;
    }
    ui.add_space(Space::SM);
    ui.label(
        RichText::new(label)
            .font(fonts::column_header())
            .color(Palette::of(ui).secondary),
    );
    for (_, edge, stats) in matching {
        ui.allocate_ui_with_layout(
            egui::vec2(ui.available_width(), Layout::TREE_ROW_HEIGHT),
            egui::Layout::right_to_left(egui::Align::Center),
            |ui| {
                ui.label(RichText::new(stats.count.to_string()).font(fonts::data()));
                ui.label(match edge.kind {
                    EdgeKind::Referer => lang.map().referer,
                    EdgeKind::Origin => lang.map().origin_cors,
                    EdgeKind::Redirect => lang.map().redirect,
                });
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.add(
                        egui::Label::new(format!("{} → {}", edge.from_host, edge.to_host))
                            .truncate(),
                    );
                });
            },
        );
        ui.separator();
    }
}

#[cfg(test)]
mod tests;
