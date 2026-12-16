//! Layout selection and list/detail navigation without egui state.

use crate::style::tokens::Layout;
use http_inspector_app::exchange::RecordId;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum MainLayout {
    Split,
    Stacked,
}

pub(super) const fn layout_for(width: f32) -> MainLayout {
    if width < Layout::STACKED_LAYOUT_MAX_WIDTH {
        MainLayout::Stacked
    } else {
        MainLayout::Split
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) enum Pane {
    #[default]
    List,
    Detail,
}

#[derive(Clone, Copy, Default)]
pub(super) enum StackedState {
    #[default]
    List,
    FromList {
        offset: f32,
    },
    FromLink,
}

impl StackedState {
    pub(super) const fn pane(self) -> Pane {
        match self {
            Self::List => Pane::List,
            Self::FromList { .. } | Self::FromLink => Pane::Detail,
        }
    }

    pub(super) const fn open(&mut self, selected: Option<RecordId>, offset: f32) {
        if selected.is_some() {
            *self = Self::FromList { offset };
        }
    }

    pub(super) const fn back(&mut self) -> Option<f32> {
        match std::mem::replace(self, Self::List) {
            Self::FromList { offset } => Some(offset),
            Self::List | Self::FromLink => None,
        }
    }

    pub(super) const fn on_evicted(&mut self, selected_gone: bool) -> Option<f32> {
        if selected_gone { self.back() } else { None }
    }
}

#[cfg(test)]
mod tests {
    use super::{MainLayout, Pane, StackedState, layout_for};
    use crate::style::tokens::Layout;
    use http_inspector_app::exchange::RecordId;

    #[test]
    fn layout_switches_at_the_threshold() {
        assert_eq!(layout_for(959.0), MainLayout::Stacked);
        assert_eq!(layout_for(960.0), MainLayout::Split);
        assert_eq!(layout_for(961.0), MainLayout::Split);
    }

    #[test]
    fn navigation_starts_on_the_list_without_a_saved_offset() {
        let mut state = StackedState::default();
        assert_eq!(state.pane(), Pane::List);
        assert_eq!(state.back(), None);
    }

    #[test]
    fn opening_requires_a_selected_record() {
        let mut state = StackedState::default();
        state.open(None, 120.0);
        assert_eq!(state.pane(), Pane::List);
        assert_eq!(state.back(), None);
    }

    #[test]
    fn back_returns_the_opening_offset_once() {
        let mut state = StackedState::default();
        state.open(Some(RecordId::new(7)), 125.5);
        assert_eq!(state.pane(), Pane::Detail);
        assert_eq!(state.back(), Some(125.5));
        assert_eq!(state.pane(), Pane::List);
        assert_eq!(state.back(), None);
        state.open(Some(RecordId::new(8)), 0.0);
        assert_eq!(state.back(), Some(0.0));
    }

    #[test]
    fn evicting_the_selection_returns_to_the_list() {
        let mut state = StackedState::default();
        state.open(Some(RecordId::new(7)), 120.0);
        assert_eq!(state.on_evicted(true), Some(120.0));
        assert_eq!(state.pane(), Pane::List);
        assert_eq!(state.back(), None);
    }

    #[test]
    fn evicting_other_records_keeps_the_detail_and_offset() {
        let mut state = StackedState::default();
        state.open(Some(RecordId::new(7)), 120.0);
        assert_eq!(state.on_evicted(false), None);
        assert_eq!(state.pane(), Pane::Detail);
        assert_eq!(state.back(), Some(120.0));
    }

    #[test]
    fn widening_restores_split_without_discarding_navigation() {
        let mut state = StackedState::default();
        state.open(Some(RecordId::new(7)), 120.0);
        assert_eq!(layout_for(Layout::MIN_WINDOW[0]), MainLayout::Stacked);
        assert_eq!(layout_for(Layout::WINDOW[0]), MainLayout::Split);
        assert_eq!(state.pane(), Pane::Detail);
        assert_eq!(state.back(), Some(120.0));
    }
}
