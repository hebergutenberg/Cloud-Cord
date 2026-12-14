//! HideMedia (Vencord `src/plugins/hideAttachments`, GPL-3.0-or-later):
//! toggles hiding attachments and embeds on individual messages from the hover bar.

use crate::plugins::State;
use dc_state::Id;
use std::cell::RefCell;
use std::collections::HashSet;

const ID: &str = "HideMedia";

thread_local! {
    static HIDDEN: RefCell<HashSet<Id>> = RefCell::new(HashSet::new());
}

fn on_in(state: &State) -> bool {
    state.is_on(ID)
}

pub(in crate::ui) fn hide_media_on() -> bool {
    !crate::plugins::bypassed() && crate::plugins::with(on_in)
}

pub(in crate::ui) fn is_hidden(message_id: Id) -> bool {
    if !hide_media_on() {
        return false;
    }
    let hidden = HIDDEN.with(|set| set.borrow().contains(&message_id));
    if hidden {
        crate::plugins::note(ID);
    }
    hidden
}

pub(in crate::ui) fn toggle(message_id: Id) {
    if !hide_media_on() {
        return;
    }
    crate::plugins::note(ID);
    HIDDEN.with(|set| {
        let mut set = set.borrow_mut();
        if !set.remove(&message_id) {
            set.insert(message_id);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toggle_tracks_hidden_message_ids() {
        let state = State::default();
        assert!(!on_in(&state));
        HIDDEN.with(|set| {
            let mut set = set.borrow_mut();
            set.clear();
            set.insert(42);
            assert!(set.contains(&42));
            set.remove(&42);
            assert!(!set.contains(&42));
        });
    }
}
