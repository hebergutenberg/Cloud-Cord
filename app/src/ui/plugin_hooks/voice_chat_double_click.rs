//! VoiceChatDoubleClick (Vencord `src/plugins/vcDoubleClick`, GPL-3.0-or-later): a voice or stage channel's row joins
//! on a double click, so a stray click does not put you in a call. Not part of the pinned client.
//!
//! `schedule`: a click on the channel you are already connected to acts at once; otherwise each channel counts its
//! clicks, the second within 500 ms of the one before acts, and the count is forgotten 500 ms after a click.
//!
//! A mention of a voice or stage channel in a message acts on a double click too (`shouldRunOnClick`: `e.detail >= 2`,
//! read here as a second click within 500 ms), and the Active Now section's channel name opens the channel instead of
//! joining it (`goToChannel`).

use dc_state::Id;
use std::cell::RefCell;
use std::collections::HashMap;
use std::time::{Duration, Instant};

const WINDOW: Duration = Duration::from_millis(500);

thread_local! {
    /// `timers`: each channel's last click.
    static TIMERS: RefCell<HashMap<Id, Instant>> = RefCell::new(HashMap::new());
}

/// `schedule` for a click at `now`: true when the join goes ahead.
pub(super) fn due(
    timers: &mut HashMap<Id, Instant>,
    channel: Id,
    connected: bool,
    now: Instant,
) -> bool {
    if connected {
        return true;
    }
    match timers.remove(&channel) {
        Some(last) if now.duration_since(last) < WINDOW => true,
        _ => {
            timers.insert(channel, now);
            false
        }
    }
}

/// Whether a click on a voice channel's row joins it: always while the plugin is off.
pub(in crate::ui) fn voice_chat_double_click(channel: Id, connected: bool) -> bool {
    if crate::plugins::bypassed() || !crate::plugin_on!("VoiceChatDoubleClick") {
        return true;
    }
    TIMERS.with(|timers| due(&mut timers.borrow_mut(), channel, connected, Instant::now()))
}

/// `shouldRunOnClick` for a channel mention: true when the mention's click goes ahead.
pub(in crate::ui) fn voice_chat_double_click_mention(channel: Id, voice: bool) -> bool {
    if !voice || crate::plugins::bypassed() || !crate::plugin_on!("VoiceChatDoubleClick") {
        return true;
    }
    TIMERS.with(|timers| due(&mut timers.borrow_mut(), channel, false, Instant::now()))
}

/// `goToChannel`: the Active Now section's channel name opens the channel without joining it.
pub(in crate::ui) fn voice_chat_double_click_active_now() -> bool {
    !crate::plugins::bypassed() && crate::plugin_on!("VoiceChatDoubleClick")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_second_click_within_half_a_second_joins() {
        let mut timers = HashMap::new();
        let start = Instant::now();
        assert!(!due(&mut timers, 1, false, start));
        assert!(due(
            &mut timers,
            1,
            false,
            start + Duration::from_millis(300)
        ));
        // The count started over.
        assert!(!due(
            &mut timers,
            1,
            false,
            start + Duration::from_millis(400)
        ));
        assert!(!due(
            &mut timers,
            1,
            false,
            start + Duration::from_millis(1000)
        ));
        assert!(due(&mut timers, 2, true, start));
        assert!(voice_chat_double_click(1, false), "off, every click joins");
        assert!(voice_chat_double_click_mention(1, true));
        assert!(!voice_chat_double_click_active_now());
    }
}
