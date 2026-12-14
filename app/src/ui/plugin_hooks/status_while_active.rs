//! StatusWhileActive (`src/equicordplugins/statusWhileActive.desktop`, GPL-3.0-or-later):
//! switches your online status while connected to voice and restores the previous status on leaving.

use super::super::Root;
use crate::plugins::State;
use gpui::Context;
use std::cell::RefCell;

const ID: &str = "StatusWhileActive";

#[derive(Default)]
pub(super) struct Memory {
    saved: Option<String>,
    last: Option<String>,
}

thread_local! {
    static MEMORY: RefCell<Memory> = RefCell::new(Memory::default());
}

pub(super) fn status_to_set(state: &State) -> Option<String> {
    state.is_on(ID).then(|| {
        state
            .value(ID, "statusToSet")
            .as_str()
            .unwrap_or("dnd")
            .to_owned()
    })
}

pub(super) fn on_change(
    memory: &mut Memory,
    target: &str,
    current: &str,
    in_voice: bool,
) -> Option<String> {
    if memory.last.as_deref() != Some(current) {
        memory.last = Some(current.to_owned());
        memory.saved = None;
    }
    let write = if in_voice {
        (current != target && current != "invisible").then(|| {
            memory.saved = Some(current.to_owned());
            target.to_owned()
        })
    } else {
        memory.saved.take().filter(|saved| saved != current)
    };
    if let Some(status) = &write {
        memory.last = Some(status.clone());
    }
    write
}

impl Root {
    pub(in crate::ui) fn status_while_active_sync(&mut self, cx: &mut Context<Self>) {
        if crate::plugins::bypassed() {
            return;
        }
        let Some(target) = crate::plugins::with(status_to_set) else {
            return;
        };
        let in_voice = self.call.is_some();
        let current = self.stores.status.clone();
        let write =
            MEMORY.with(|memory| on_change(&mut memory.borrow_mut(), &target, &current, in_voice));
        if let Some(status) = write {
            self.set_status_quietly(&status, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn saves_and_restores_status_around_voice_calls() {
        let mut memory = Memory::default();
        assert_eq!(
            on_change(&mut memory, "dnd", "online", true).as_deref(),
            Some("dnd")
        );
        assert_eq!(
            on_change(&mut memory, "dnd", "dnd", false).as_deref(),
            Some("online")
        );
        assert_eq!(on_change(&mut memory, "dnd", "invisible", true), None);

        assert_eq!(status_to_set(&State::default()), None);
        let mut state = State::default();
        state.set_enabled(ID, true);
        assert_eq!(status_to_set(&state).as_deref(), Some("dnd"));
        state.set_value(ID, "statusToSet", &json!("idle"));
        assert_eq!(status_to_set(&state).as_deref(), Some("idle"));
    }
}
