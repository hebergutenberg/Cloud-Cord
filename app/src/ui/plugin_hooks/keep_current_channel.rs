//! KeepCurrentChannel (Vencord `src/plugins/keepCurrentChannel`, GPL-3.0-or-later):
//! persists active channel/DM/favorites across app restarts and account switches.

use super::super::Root;
use crate::plugins::State;
use crate::plugins::keep_current_channel::{
    FAVORITES_GUILD, RestoreAction, SavedPlace, load_saved, resolve_restore, save_place,
};
use dc_state::Id;

const ID: &str = "KeepCurrentChannel";

pub(super) fn on_in(state: &State) -> bool {
    state.is_on(ID)
}

fn on() -> bool {
    !crate::plugins::bypassed() && crate::plugins::with(on_in)
}

impl Root {
    pub(in crate::ui) fn keep_current_channel_record_guild(&self, guild: Id, channel: Option<Id>) {
        if !on() {
            return;
        }
        crate::plugins::note(ID);
        save_place(&SavedPlace {
            guild_id: Some(guild.to_string()),
            channel_id: channel,
        });
    }

    pub(in crate::ui) fn keep_current_channel_record_home(&self, channel: Option<Id>) {
        if !on() {
            return;
        }
        crate::plugins::note(ID);
        save_place(&SavedPlace {
            guild_id: None,
            channel_id: channel,
        });
    }

    pub(in crate::ui) fn keep_current_channel_record_favorites(&self, channel: Option<Id>) {
        if !on() {
            return;
        }
        crate::plugins::note(ID);
        save_place(&SavedPlace {
            guild_id: Some(FAVORITES_GUILD.to_owned()),
            channel_id: channel,
        });
    }

    /// Attempts post-READY channel restoration when KeepCurrentChannel is enabled.
    pub(in crate::ui) fn keep_current_channel_restore_on_ready(&mut self) -> bool {
        if !on() {
            return false;
        }
        crate::plugins::note(ID);
        let Some(saved) = load_saved() else {
            // No stored location yet: record whatever initial route we end up selecting.
            return false;
        };
        let favorites_enabled = self.favorites_guild_enabled();
        let action = resolve_restore(
            &saved,
            |guild| self.stores.guild(guild).is_some(),
            |cid| self.stores.private_channels.iter().any(|dm| dm.id == cid),
            |cid| {
                self.stores
                    .favorites()
                    .channels
                    .iter()
                    .any(|(id, _)| *id == cid)
            },
            favorites_enabled,
        );
        let Some(action) = action else {
            return false;
        };
        match action {
            RestoreAction::Guild { guild, channel } => {
                let valid = channel.filter(|cid| {
                    self.stores
                        .guild(guild)
                        .is_some_and(|g| self.can_select_guild_channel(g, *cid))
                });
                let picked = valid.or_else(|| self.last_channel_of(guild));
                self.select(guild, picked);
                true
            }
            RestoreAction::HomeDm { channel } => {
                self.select_home(Some(channel));
                true
            }
            RestoreAction::Favorites { channel } => {
                if let Some(cid) = channel {
                    match self.favorite_channel(cid).map(|(guild, _)| guild) {
                        Some(guild) => self.select(guild, Some(cid)),
                        None => self.select_home(Some(cid)),
                    }
                    self.favorites_view = true;
                    return true;
                }
                self.select_home(None);
                self.favorites_view = true;
                true
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_state_disables_keep_current_channel_hooks() {
        assert!(!on_in(&State::default()));
        let mut state = State::default();
        state.set_enabled(ID, true);
        assert!(on_in(&state));
    }
}
