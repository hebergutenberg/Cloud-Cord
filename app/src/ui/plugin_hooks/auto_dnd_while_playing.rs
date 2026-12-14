//! AutoDNDWhilePlaying (Vencord `src/plugins/autoDndWhilePlaying.discordDesktop`, GPL-3.0-or-later): your status turns
//! to `statusToSet` (Do Not Disturb by default) while a game runs, and back when none does. Not part of the pinned
//! client.
//!
//! `RUNNING_GAMES_CHANGE`: with games running and a status that is neither the chosen one nor Invisible, the status is
//! kept (`savedStatus`) and the chosen one set; with none running, a kept status comes back. Changing the status
//! yourself meanwhile forgets the kept one (`handleUserSettingsChange`).

use super::super::Root;
use crate::plugins::State;
use gpui::Context;
use std::cell::RefCell;

const ID: &str = "AutoDNDWhilePlaying";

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

/// One `RUNNING_GAMES_CHANGE` with `current` the status now: the status to write, if any.
pub(super) fn on_change(
    memory: &mut Memory,
    target: &str,
    current: &str,
    playing: bool,
) -> Option<String> {
    // `handleUserSettingsChange`: a status set by someone else than the plugin forgets the kept one.
    if memory.last.as_deref() != Some(current) {
        memory.last = Some(current.to_owned());
        memory.saved = None;
    }
    let write = if playing {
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
    /// The running games changed: `playing` is whether any runs now.
    pub(in crate::ui) fn auto_dnd_games_changed(&mut self, playing: bool, cx: &mut Context<Self>) {
        if crate::plugins::bypassed() {
            return;
        }
        let Some(target) = crate::plugins::with(status_to_set) else {
            return;
        };
        let current = self.stores.status.clone();
        let write =
            MEMORY.with(|memory| on_change(&mut memory.borrow_mut(), &target, &current, playing));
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
    fn the_status_follows_the_games_and_comes_back() {
        let mut memory = Memory::default();
        assert_eq!(
            on_change(&mut memory, "dnd", "online", true).as_deref(),
            Some("dnd")
        );
        // Still playing and already DND: nothing.
        assert_eq!(on_change(&mut memory, "dnd", "dnd", true), None);
        assert_eq!(
            on_change(&mut memory, "dnd", "dnd", false).as_deref(),
            Some("online")
        );
        // Invisible is left alone.
        assert_eq!(on_change(&mut memory, "dnd", "invisible", true), None);
        assert_eq!(on_change(&mut memory, "dnd", "invisible", false), None);
        // Set by hand while playing: nothing comes back.
        let mut memory = Memory::default();
        on_change(&mut memory, "dnd", "idle", true);
        assert_eq!(on_change(&mut memory, "dnd", "online", false), None);
        let mut state = State::default();
        assert_eq!(status_to_set(&state), None);
        state.set_enabled(ID, true);
        assert_eq!(status_to_set(&state).as_deref(), Some("dnd"));
        state.set_value(ID, "statusToSet", &json!("idle"));
        assert_eq!(status_to_set(&state).as_deref(), Some("idle"));
    }
}
