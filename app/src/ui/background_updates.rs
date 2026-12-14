//! While no window of the client is focused, the gateway events that only change what the window shows (presences,
//! typing, reactions, member list updates) are held and applied together once a second, so a busy account
//! redraws the window once a second in the background instead of once per event. Any other update first applies what
//! is held, so updates are always applied in the order they came; focusing a window applies them at once.

use super::Root;
use crate::net::Update;
use gpui::Context;
use std::time::Duration;

/// How long a held event waits at most.
const HOLD: Duration = Duration::from_secs(1);

/// Events that neither sound, notify nor answer anything: what they change shows the next time the window is drawn.
fn quiet(update: &Update) -> bool {
    matches!(
        update,
        Update::Dispatch { name, .. } if matches!(
            name.as_str(),
            "PRESENCE_UPDATE"
                | "TYPING_START"
                | "MESSAGE_REACTION_ADD"
                | "MESSAGE_REACTION_REMOVE"
                | "MESSAGE_REACTION_REMOVE_ALL"
                | "MESSAGE_REACTION_REMOVE_EMOJI"
                | "GUILD_MEMBER_LIST_UPDATE"
                | "GUILD_MEMBER_UPDATE"
        )
    )
}

impl Root {
    /// Holds `update` when the client is in the background and the update is quiet; otherwise applies what is held
    /// and gives `update` back to be applied.
    pub(super) fn hold_in_background(
        &mut self,
        update: Update,
        cx: &mut Context<Self>,
    ) -> Option<Update> {
        if quiet(&update) && super::voice_video::client_unfocused(cx) {
            self.held_updates.push(update);
            if !self.held_flush_armed {
                self.held_flush_armed = true;
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(HOLD).await;
                    let _ = this.update(cx, |this, cx| {
                        this.held_flush_armed = false;
                        this.flush_held_updates(cx);
                    });
                })
                .detach();
            }
            return None;
        }
        self.flush_held_updates(cx);
        Some(update)
    }

    /// Applies the held updates, oldest first.
    pub(super) fn flush_held_updates(&mut self, cx: &mut Context<Self>) {
        for update in std::mem::take(&mut self.held_updates) {
            self.update_now(update, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dispatch(name: &str) -> Update {
        Update::Dispatch {
            name: name.to_owned(),
            data: serde_json::Value::Null,
        }
    }

    #[test]
    fn only_events_that_change_the_view_alone_are_held() {
        assert!(quiet(&dispatch("PRESENCE_UPDATE")));
        assert!(quiet(&dispatch("TYPING_START")));
        assert!(quiet(&dispatch("GUILD_MEMBER_LIST_UPDATE")));
        // A new message can sound and notify; a call rings.
        assert!(!quiet(&dispatch("MESSAGE_CREATE")));
        // An edit can match a keyword that notifies.
        assert!(!quiet(&dispatch("MESSAGE_UPDATE")));
        assert!(!quiet(&dispatch("CALL_CREATE")));
        assert!(!quiet(&dispatch("VOICE_STATE_UPDATE")));
        assert!(!quiet(&dispatch("READY")));
    }
}
