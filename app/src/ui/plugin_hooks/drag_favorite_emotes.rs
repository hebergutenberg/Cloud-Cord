//! DragFavoriteEmotes UI hook (`Equicord/src/equicordplugins/dragFavoriteEmotes/index.tsx`).

use crate::plugins::drag_favorite_emotes::reorder_by_keys;
use gpui::{Context, IntoElement, ParentElement, Styled, div, px};

pub(crate) const ID: &str = "DragFavoriteEmotes";

pub(in crate::ui) fn on() -> bool {
    !crate::plugins::bypassed() && crate::plugins::with(|s| s.is_on(ID))
}

#[derive(Clone, Debug)]
pub(in crate::ui) struct DraggedFavoriteEmote {
    pub key: String,
    pub label: String,
}

pub(in crate::ui) struct FavoriteEmoteDragGhost {
    pub label: String,
}

impl gpui::Render for FavoriteEmoteDragGhost {
    fn render(&mut self, _: &mut gpui::Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px(px(8.))
            .py(px(4.))
            .rounded(px(6.))
            .bg(super::super::color("--background-surface-high"))
            .border_1()
            .border_color(super::super::color("--brand-500"))
            .text_size(px(12.))
            .text_color(super::super::color("--text-strong"))
            .child(self.label.clone())
    }
}

pub(in crate::ui) fn apply_reorder(
    current: Vec<String>,
    from_key: &str,
    to_key: &str,
) -> Option<Vec<String>> {
    if !on() {
        return None;
    }
    reorder_by_keys(&current, from_key, to_key)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_state_refuses_reorder() {
        let state = crate::plugins::State::default();
        assert!(!state.is_on(ID));
        assert_eq!(apply_reorder(vec!["a".into(), "b".into()], "a", "b"), None);
    }
}
