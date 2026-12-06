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

#[derive(Default)]
pub(super) struct StackedState {
    pane: Pane,
    restore_offset: Option<f32>,
}

impl StackedState {
    pub(super) const fn pane(&self) -> Pane {
        self.pane
    }

    pub(super) const fn open(&mut self, selected: Option<RecordId>, offset: f32) {
        if selected.is_some() {
            self.pane = Pane::Detail;
            self.restore_offset = Some(offset);
        }
    }

    pub(super) const fn back(&mut self) -> Option<f32> {
        self.pane = Pane::List;
        self.restore_offset.take()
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
        let threshold = Layout::STACKED_LAYOUT_MAX_WIDTH;
        assert_eq!(layout_for(threshold - 1.0), MainLayout::Stacked);
        assert_eq!(layout_for(threshold), MainLayout::Split);
        assert_eq!(layout_for(threshold + 1.0), MainLayout::Split);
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
