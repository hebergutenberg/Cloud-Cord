//! ContentWarning (Equicord `src/equicordplugins/contentWarning`, GPL-3.0-or-later):
//! blurs message content containing trigger words until hovered or clicked.

use super::super::Root;
use crate::plugins::State;
use crate::plugins::content_warning::{matches_any, words_from_value};
use dc_state::{Id, Message};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, px, rgba,
};
use serde_json::Value;
use std::cell::RefCell;
use std::collections::HashSet;

const ID: &str = "ContentWarning";

thread_local! {
    static REVEALED: RefCell<HashSet<Id>> = RefCell::new(HashSet::new());
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Settings {
    pub words: Vec<String>,
    pub on_click: bool,
}

pub(super) fn read_in(state: &State) -> Option<Settings> {
    if !state.is_on(ID) {
        return None;
    }
    Some(Settings {
        words: words_from_value(&state.value(ID, "flagged")),
        on_click: state.value(ID, "onClick") == Value::Bool(true),
    })
}

fn reveal(id: Id) {
    REVEALED.with(|set| {
        set.borrow_mut().insert(id);
    });
}

fn is_revealed(id: Id) -> bool {
    REVEALED.with(|set| set.borrow().contains(&id))
}

impl Root {
    /// Blurs a message's rendered content block when its text matches a configured trigger word.
    pub(in crate::ui) fn wrap_content_warning(
        &self,
        message: &Message,
        inner: AnyElement,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if crate::plugins::bypassed() {
            return inner;
        }
        let Some(settings) = crate::plugins::with(read_in) else {
            return inner;
        };
        if !matches_any(&message.content, &settings.words) {
            return inner;
        }
        crate::plugins::note(ID);
        let msg_id = message.id;
        if settings.on_click && is_revealed(msg_id) {
            return inner;
        }
        let group: SharedString = format!("content-warning-{msg_id}").into();
        let cover = div()
            .id(SharedString::from(format!("cw-cover-{msg_id}")))
            .absolute()
            .inset_0()
            .rounded(px(4.))
            .backdrop_blur(px(5.))
            .bg(rgba(0x00000080))
            .when(!settings.on_click, |this| {
                this.group_hover(group.clone(), |style| {
                    style.backdrop_blur(px(0.)).bg(rgba(0))
                })
            })
            .when(settings.on_click, |this| {
                this.cursor_pointer()
                    .on_click(cx.listener(move |_, _, _, cx| {
                        reveal(msg_id);
                        cx.notify();
                    }))
            });
        div()
            .relative()
            .group(group)
            .child(inner)
            .child(cover)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn off_state_and_words_follow_settings() {
        assert!(read_in(&State::default()).is_none());
        let mut state = State::default();
        state.set_enabled(ID, true);
        state.set_value(ID, "flagged", &json!([{"word": "secret"}]));
        state.set_value(ID, "onClick", &Value::Bool(true));
        let s = read_in(&state).unwrap();
        assert_eq!(s.words, ["secret"]);
        assert!(s.on_click);
    }
}
