//! Asking for a channel's newest page before it opens (`net::warm_pages`): when a channel, a DM, a server or a quick
//! switcher result is pressed (the official client's `CHANNEL_PRELOAD` on mouse down, module 616740 `sC`), and when the
//! pointer rests on one for [`REST`]. Only what an open of it would ask for is asked, and nothing in the view changes
//! until the channel opens: the page waits in the network task for the open's `LoadMessages`.

use super::Root;
use crate::net::Request;
use dc_state::{ChannelKind, Id};
use gpui::Context;
use std::time::Duration;

/// How long the pointer rests on a row before its page is asked for.
pub(super) const REST: Duration = Duration::from_millis(100);

/// The row the pointer rests on: `epoch` changes with every enter and leave, so a rest timer of a row the pointer
/// has left does nothing.
#[derive(Debug, Default)]
pub(super) struct OpenIntent {
    epoch: u64,
    resting: Option<Id>,
}

/// Whether this run asks ahead: on unless `CLOUDCORD_PREFETCH=0`; off in tests, capture and inert runs unless
/// `CLOUDCORD_PREFETCH=1`, so captures and other scenarios send nothing new.
fn enabled() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| match std::env::var("CLOUDCORD_PREFETCH").as_deref() {
        Ok("1") => true,
        Ok("0") => false,
        _ => !(cfg!(test) || crate::storage::is_capture_run() || crate::inert::on()),
    })
}

/// The channel types whose open loads their newest page: a server's text and announcement channels (0, 5), a DM and
/// a group DM (1, 3). Forums, voice and stage channels, and categories open otherwise.
pub(super) fn opens_newest_page(private: Option<u64>, guild: Option<ChannelKind>) -> bool {
    match (private, guild) {
        (Some(kind), _) => matches!(kind, 1 | 3),
        (None, Some(kind)) => matches!(kind, ChannelKind::Text | ChannelKind::Other(5)),
        (None, None) => false,
    }
}

impl OpenIntent {
    /// The pointer entered (`Some`) or left a row of `channel`: the epoch of the rest that may ask for it.
    fn hovered(&mut self, channel: Id, inside: bool) -> Option<u64> {
        if inside {
            self.epoch += 1;
            self.resting = Some(channel);
            Some(self.epoch)
        } else {
            if self.resting == Some(channel) {
                self.epoch += 1;
                self.resting = None;
            }
            None
        }
    }

    /// Whether the rest of `epoch` on `channel` is still going on.
    fn still_resting(&self, channel: Id, epoch: u64) -> bool {
        self.epoch == epoch && self.resting == Some(channel)
    }
}

impl Root {
    /// Whether opening `channel` now would ask for its newest page (`open_channel_messages`): not open, of a type whose
    /// open loads it, nothing of it loading or loaded, and no plugin taking the open over.
    fn would_load_on_open(&self, channel: Id) -> bool {
        if self.channel == Some(channel) || self.stores.current_user.is_none() {
            return false;
        }
        let private = self
            .stores
            .private_channels
            .iter()
            .find(|dm| dm.id == channel)
            .map(|dm| dm.kind);
        let guild = private.is_none().then(|| {
            self.stores
                .guilds
                .iter()
                .flat_map(|guild| guild.channels.iter())
                .find(|known| known.id == channel)
                .map(|known| known.kind)
        });
        if !opens_newest_page(private, guild.flatten()) {
            return false;
        }
        if super::plugin_hooks::better_backreading::on() {
            return false;
        }
        !self
            .stores
            .windows
            .get(&channel)
            .is_some_and(|window| window.loading_more || window.ready)
    }

    /// Asks for `channel`'s newest page ahead of its open, when its open would.
    pub(super) fn warm_channel(&mut self, channel: Id) {
        if enabled() && self.would_load_on_open(channel) {
            let _ = self.requests.send(Request::WarmMessages { channel });
        }
    }

    /// A row of `channel` was pressed: its page is asked for now, before the click lands.
    pub(super) fn press_channel(&mut self, channel: Option<Id>) {
        if let Some(channel) = channel {
            self.warm_channel(channel);
        }
    }

    /// The pointer entered or left a row of `channel`; resting on it for [`REST`] asks for its page. No redraw.
    pub(super) fn hover_channel(
        &mut self,
        channel: Option<Id>,
        inside: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(channel) = channel else {
            return;
        };
        if !enabled() {
            return;
        }
        if inside && !self.would_load_on_open(channel) {
            return;
        }
        let Some(epoch) = self.open_intent.hovered(channel, inside) else {
            return;
        };
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(REST).await;
            let _ = this.update(cx, |this, _| {
                if this.open_intent.still_resting(channel, epoch) {
                    this.warm_channel(channel);
                }
            });
        })
        .detach();
    }

    /// The channel a server's icon opens: the one last open there (`go_guild`).
    pub(super) fn guild_open_target(&self, guild: Id) -> Option<Id> {
        (self.guild != Some(guild))
            .then(|| self.last_channel_of(guild))
            .flatten()
    }

    /// The direct message `open_dm_with` opens for `user`, when there is one (a quick switcher result of a person). A
    /// DM is never created ahead.
    pub(super) fn dm_channel_of(&self, user: Id) -> Option<Id> {
        self.stores
            .private_channels
            .iter()
            .find(|dm| dm.recipients == [user])
            .map(|dm| dm.id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_channels_whose_open_loads_the_newest_page_are_asked_for() {
        assert!(opens_newest_page(Some(1), None));
        assert!(opens_newest_page(Some(3), None));
        assert!(opens_newest_page(None, Some(ChannelKind::Text)));
        assert!(opens_newest_page(None, Some(ChannelKind::Other(5))));
        assert!(!opens_newest_page(None, Some(ChannelKind::Voice)));
        assert!(!opens_newest_page(None, Some(ChannelKind::Category)));
        assert!(!opens_newest_page(None, Some(ChannelKind::Other(15))));
        assert!(!opens_newest_page(None, Some(ChannelKind::Other(13))));
        assert!(!opens_newest_page(None, None));
    }

    #[test]
    fn leaving_a_row_cancels_its_rest() {
        let mut intent = OpenIntent::default();
        let first = intent.hovered(7, true).unwrap();
        assert!(intent.still_resting(7, first));
        assert_eq!(intent.hovered(7, false), None);
        assert!(!intent.still_resting(7, first));
        // Moving on to another row: the first row's rest is over even before its leave arrives.
        let again = intent.hovered(7, true).unwrap();
        let other = intent.hovered(8, true).unwrap();
        assert!(!intent.still_resting(7, again));
        assert!(intent.still_resting(8, other));
        // A late leave of the first row does not end the second's rest.
        assert_eq!(intent.hovered(7, false), None);
        assert!(intent.still_resting(8, other));
    }
}
