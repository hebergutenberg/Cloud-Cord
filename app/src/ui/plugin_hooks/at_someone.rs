//! AtSomeone (Equicord `src/equicordplugins/atSomeone`, GPL-3.0-or-later):
//! offers `@someone` in autocomplete and resolves it to a random member mention on send.

use super::super::Root;
use crate::plugins::State;
use crate::plugins::at_someone::replace_at_someone_with;
use dc_state::Id;
use dc_state::autocomplete::member_can_view;
use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};

const ID: &str = "AtSomeone";

fn on_in(state: &State) -> bool {
    state.is_on(ID)
}

/// Whether `AtSomeone` is enabled cleanly.
pub(in crate::ui) fn at_someone_on() -> bool {
    if crate::plugins::bypassed() {
        return false;
    }
    let on = crate::plugins::with(on_in);
    if on {
        crate::plugins::note(ID);
    }
    on
}

impl Root {
    /// Expands `@someone` mentions in `content` using viewable members of `self.channel`.
    pub(in crate::ui) fn at_someone_rewrite(&self, content: &str) -> String {
        if !content.contains("@someone") || !at_someone_on() {
            return content.to_owned();
        }
        let candidates = self.at_someone_candidates();
        replace_at_someone_with(content, &candidates, |len| {
            let mut hasher = RandomState::new().build_hasher();
            hasher.write_usize(len);
            (hasher.finish() as usize) % len.max(1)
        })
    }

    fn at_someone_candidates(&self) -> Vec<Id> {
        let Some(channel_id) = self.channel else {
            return Vec::new();
        };
        if let Some(guild) = self.stores.guild_of_channel(channel_id) {
            let channel = guild.channels.iter().find(|ch| ch.id == channel_id);
            let mut ids: Vec<Id> = self
                .stores
                .members
                .of(guild.id)
                .iter()
                .filter(|member| channel.is_none_or(|ch| member_can_view(guild, ch, member)))
                .map(|member| member.user.id)
                .collect();
            if ids.is_empty()
                && let Some(me) = self.stores.current_user.as_ref().map(|u| u.id)
            {
                ids.push(me);
            }
            return ids;
        }
        if let Some(dm) = self
            .stores
            .private_channels
            .iter()
            .find(|dm| dm.id == channel_id)
        {
            let mut ids = dm.recipients.clone();
            if let Some(me) = self.stores.current_user.as_ref().map(|u| u.id)
                && !ids.contains(&me)
            {
                ids.push(me);
            }
            return ids;
        }
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_state_disables_at_someone() {
        assert!(!on_in(&State::default()));
        let mut state = State::default();
        state.set_enabled(ID, true);
        assert!(on_in(&state));
    }
}
