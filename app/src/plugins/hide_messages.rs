//! HideMessages (Equicord `src/equicordplugins/hideMessages`, GPL-3.0-or-later):
//! keeps session-only lists of temporarily hidden message IDs and DM/channel IDs.

use dc_state::Id;
use std::collections::HashSet;
use std::sync::Mutex;

#[derive(Default)]
struct HiddenSet {
    messages: HashSet<Id>,
    channels: HashSet<Id>,
}

static HIDDEN: Mutex<Option<HiddenSet>> = Mutex::new(None);

fn with_set<R>(f: impl FnOnce(&mut HiddenSet) -> R) -> R {
    let mut guard = HIDDEN.lock().unwrap_or_else(|e| e.into_inner());
    let set = guard.get_or_insert_with(HiddenSet::default);
    f(set)
}

/// Temporarily hides `message_id` until client restart.
pub(crate) fn hide_message(message_id: Id) {
    with_set(|set| {
        set.messages.insert(message_id);
    });
}

/// Temporarily hides a DM or channel `channel_id` until client restart.
pub(crate) fn hide_channel(channel_id: Id) {
    with_set(|set| {
        set.channels.insert(channel_id);
    });
}

/// Whether `message_id` is temporarily hidden in this session.
pub(crate) fn message_is_hidden(message_id: Id) -> bool {
    with_set(|set| set.messages.contains(&message_id))
}

/// Whether `channel_id` is temporarily hidden in this session.
pub(crate) fn channel_is_hidden(channel_id: Id) -> bool {
    with_set(|set| set.channels.contains(&channel_id))
}

#[cfg(test)]
pub(crate) fn clear_for_tests() {
    with_set(|set| {
        set.messages.clear();
        set.channels.clear();
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hides_messages_and_channels_in_memory() {
        clear_for_tests();
        assert!(!message_is_hidden(101));
        assert!(!channel_is_hidden(202));
        hide_message(101);
        hide_channel(202);
        assert!(message_is_hidden(101));
        assert!(channel_is_hidden(202));
        clear_for_tests();
    }
}
