use eframe::egui::{Pos2, Rect};
use std::collections::BTreeSet;

/// Graph selection is keyed by host because one host can have several tree origins.
#[derive(Default)]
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
        self.hosts = hosts.into_iter().collect();
    }

    pub(super) fn toggle(&mut self, host: String) {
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

    pub(super) fn clear(&mut self) {
        self.hosts.clear();
        self.hidden_hosts.clear();
    }
}

fn circle_intersects_rect(center: Pos2, radius: f32, rect: Rect) -> bool {
    let nearest = center.clamp(rect.min, rect.max);
    center.distance_sq(nearest) <= radius * radius
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
