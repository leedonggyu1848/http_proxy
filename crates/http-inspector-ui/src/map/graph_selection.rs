use super::EdgeVisibility;
use eframe::egui::{Pos2, Rect};
use http_inspector_app::analysis::url_map::RelationshipGraph;
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum NeighborDirection {
    All,
    Callers,
    Targets,
}

/// Graph selection is keyed by host because one host can have several tree origins.
#[derive(Clone, Default)]
pub(super) struct GraphSelection {
    pub(super) hosts: BTreeSet<String>,
    pub(super) hidden_hosts: BTreeSet<String>,
}

impl GraphSelection {
    pub(super) fn retain_visible<'a>(&mut self, hosts: impl IntoIterator<Item = &'a str>) {
        let visible: BTreeSet<&str> = hosts.into_iter().collect();
        self.hosts.retain(|host| visible.contains(host.as_str()));
        self.hidden_hosts
            .retain(|host| visible.contains(host.as_str()));
    }

    pub(super) fn replace(&mut self, hosts: impl IntoIterator<Item = String>) {
        self.hosts = hosts
            .into_iter()
            .filter(|host| !self.hidden_hosts.contains(host))
            .collect();
    }

    pub(super) fn toggle(&mut self, host: String) {
        if self.hidden_hosts.contains(&host) {
            return;
        }
        if !self.hosts.remove(&host) {
            self.hosts.insert(host);
        }
    }

    pub(super) fn marquee(
        &mut self,
        nodes: impl IntoIterator<Item = (String, Pos2, f32)>,
        rect: Rect,
        additive: bool,
        initial: &BTreeSet<String>,
    ) {
        let mut next = if additive {
            initial.clone()
        } else {
            BTreeSet::new()
        };
        for (host, center, radius) in nodes {
            if circle_intersects_rect(center, radius, rect) {
                next.insert(host);
            }
        }
        self.hosts = next;
    }

    /// Fixes the hosts a context menu acts on. A selected host keeps the
    /// whole selection, another host replaces it, and blank canvas (`None`)
    /// targets nothing and leaves the selection alone.
    pub(super) fn context_target(&mut self, host: Option<String>) -> BTreeSet<String> {
        match host {
            Some(host) if self.hosts.contains(&host) => self.hosts.clone(),
            Some(host) => {
                self.replace([host]);
                self.hosts.clone()
            }
            None => BTreeSet::new(),
        }
    }

    pub(super) fn clear(&mut self) {
        self.hosts.clear();
        self.hidden_hosts.clear();
    }

    pub(super) fn hide_selected(&mut self) {
        self.hidden_hosts.append(&mut self.hosts);
    }

    pub(super) fn isolate(&mut self, displayed: impl IntoIterator<Item = String>) {
        self.hidden_hosts = displayed
            .into_iter()
            .filter(|host| !self.hosts.contains(host))
            .collect();
    }

    pub(super) fn show_all(&mut self) {
        self.hidden_hosts.clear();
    }

    pub(super) fn expand_neighbors(
        &mut self,
        graph: &RelationshipGraph,
        displayed: impl IntoIterator<Item = String>,
        visibility: EdgeVisibility,
        direction: NeighborDirection,
    ) {
        let available: BTreeSet<String> = displayed
            .into_iter()
            .filter(|host| !self.hidden_hosts.contains(host))
            .collect();
        let initial = self.hosts.clone();
        for edge in graph
            .domain_edges()
            .keys()
            .filter(|edge| visibility.allows(edge.kind))
        {
            if matches!(
                direction,
                NeighborDirection::All | NeighborDirection::Targets
            ) && initial.contains(&edge.from_host)
                && available.contains(&edge.to_host)
            {
                self.hosts.insert(edge.to_host.clone());
            }
            if matches!(
                direction,
                NeighborDirection::All | NeighborDirection::Callers
            ) && initial.contains(&edge.to_host)
                && available.contains(&edge.from_host)
            {
                self.hosts.insert(edge.from_host.clone());
            }
        }
    }
}

fn circle_intersects_rect(center: Pos2, radius: f32, rect: Rect) -> bool {
    let nearest = center.clamp(rect.min, rect.max);
    center.distance_sq(nearest) <= radius * radius
}

#[cfg(test)]
mod tests {
    use super::*;
    use http_inspector_app::analysis::url::OriginKey;
    use http_inspector_app::analysis::url_map::EdgeKind;

    #[test]
    fn marquee_includes_circle_crossing_boundary_and_shift_adds_snapshot() {
        let mut selection = GraphSelection::default();
        selection.replace(["old.test".to_owned()]);
        let rect = Rect::from_min_max(Pos2::new(0.0, 0.0), Pos2::new(20.0, 20.0));
        let nodes = || {
            [
                ("edge.test".to_owned(), Pos2::new(24.0, 10.0), 5.0),
                ("far.test".to_owned(), Pos2::new(26.0, 10.0), 5.0),
            ]
        };
        selection.marquee(nodes(), rect, true, &selection.hosts.clone());
        assert_eq!(selection.hosts.len(), 2);
        assert!(selection.hosts.contains("old.test"));
        assert!(selection.hosts.contains("edge.test"));
        selection.marquee(nodes(), rect, false, &selection.hosts.clone());
        assert_eq!(selection.hosts, BTreeSet::from(["edge.test".to_owned()]));
    }

    #[test]
    fn toggle_clear_and_top_n_retain_use_hosts() {
        let mut selection = GraphSelection::default();
        selection.toggle("a.test".to_owned());
        selection.toggle("b.test".to_owned());
        selection.toggle("a.test".to_owned());
        assert_eq!(selection.hosts, BTreeSet::from(["b.test".to_owned()]));
        selection.hidden_hosts.insert("b.test".to_owned());
        selection.retain_visible(["a.test"]);
        assert!(selection.hosts.is_empty());
        assert!(selection.hidden_hosts.is_empty());
        selection.toggle("a.test".to_owned());
        selection.clear();
        assert!(selection.hosts.is_empty());
    }

    #[test]
    fn neighbors_use_visible_kinds_and_only_one_hop() {
        let mut graph = RelationshipGraph::default();
        for host in ["a.test", "b.test", "c.test", "d.test"] {
            graph.record_request(&OriginKey::new("https", host, None), false);
        }
        for (from, to, kind) in [
            ("a.test", "b.test", EdgeKind::Referer),
            ("c.test", "a.test", EdgeKind::Origin),
            ("b.test", "d.test", EdgeKind::Referer),
        ] {
            graph.record_edge(
                from,
                to,
                format!("https://{from}/"),
                format!("https://{to}/"),
                kind,
            );
        }
        let displayed = || ["a.test", "b.test", "c.test"].map(str::to_owned);
        let mut selection = GraphSelection::default();
        selection.replace(["a.test".to_owned()]);
        selection.expand_neighbors(
            &graph,
            displayed(),
            EdgeVisibility::default(),
            NeighborDirection::Targets,
        );
        assert_eq!(
            selection.hosts,
            BTreeSet::from(["a.test".to_owned(), "b.test".to_owned()])
        );
        selection.replace(["a.test".to_owned()]);
        selection.expand_neighbors(
            &graph,
            displayed(),
            EdgeVisibility::default(),
            NeighborDirection::Callers,
        );
        assert_eq!(
            selection.hosts,
            BTreeSet::from(["a.test".to_owned(), "c.test".to_owned()])
        );
        selection.replace(["a.test".to_owned()]);
        selection.expand_neighbors(
            &graph,
            displayed(),
            EdgeVisibility {
                referer: true,
                origin: false,
                redirect: false,
            },
            NeighborDirection::All,
        );
        assert_eq!(
            selection.hosts,
            BTreeSet::from(["a.test".to_owned(), "b.test".to_owned()])
        );
    }

    #[test]
    fn hide_isolate_show_all_and_clear_keep_selection_consistent() {
        let mut selection = GraphSelection::default();
        selection.replace(["a.test".to_owned()]);
        selection.isolate(["a.test", "b.test", "c.test"].map(str::to_owned));
        assert_eq!(selection.hidden_hosts.len(), 2);
        selection.show_all();
        assert!(selection.hidden_hosts.is_empty());
        assert_eq!(selection.hosts.len(), 1);
        selection.hide_selected();
        assert!(selection.hosts.is_empty());
        assert!(selection.hidden_hosts.contains("a.test"));
        selection.replace(["a.test".to_owned()]);
        assert!(selection.hosts.is_empty());
        selection.clear();
        assert!(selection.hidden_hosts.is_empty());
    }

    #[test]
    fn context_target_keeps_selected_group_replaces_others_and_ignores_blank() {
        let mut selection = GraphSelection::default();
        selection.replace(["a.test", "b.test"].map(str::to_owned));
        let both: BTreeSet<String> = ["a.test", "b.test"].map(str::to_owned).into();

        assert_eq!(selection.context_target(Some("b.test".to_owned())), both);
        assert_eq!(selection.hosts, both);

        assert!(selection.context_target(None).is_empty());
        assert_eq!(selection.hosts, both);

        let only_c: BTreeSet<String> = ["c.test".to_owned()].into();
        assert_eq!(selection.context_target(Some("c.test".to_owned())), only_c);
        assert_eq!(selection.hosts, only_c);

        selection.hide_selected();
        assert!(
            selection
                .context_target(Some("c.test".to_owned()))
                .is_empty()
        );
        assert!(selection.hosts.is_empty());
    }
}
