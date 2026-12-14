//! FollowVoiceUser UI hook (`src/equicordplugins/followVoiceUser/index.tsx`).

use super::super::Root;
use super::super::context_menu::{Act, Entry, Row, Target};
use crate::plugins::follow_voice_user::{Config, Decision, FollowedTarget, decide};
use crate::plugins::{self, State};
use dc_state::Id;
use gpui::Context;
use serde_json::Value;

const ID: &str = "FollowVoiceUser";
const RELATIONSHIP_FRIEND: u64 = 1;

pub(in crate::ui) fn config_in(state: &State) -> Option<Config> {
    if plugins::bypassed() || !state.is_on(ID) {
        return None;
    }
    Some(Config {
        only_when_in_voice: state.value(ID, "onlyWhenInVoice") != Value::Bool(false),
        leave_when_user_leaves: state.value(ID, "leaveWhenUserLeaves") == Value::Bool(true),
    })
}

pub(in crate::ui) fn active() -> bool {
    plugins::with(config_in).is_some()
}

impl Root {
    fn follow_voice_target_user(&self, target: Target) -> Option<Id> {
        let user = match target {
            Target::User { user, .. } | Target::OverlayUser { user, .. } => user,
            Target::Dm(channel) => self.dm_user(channel)?,
            _ => return None,
        };
        let me = self.stores.current_user.as_ref().map(|u| u.id);
        if Some(user) == me {
            return None;
        }
        let is_friend = self.stores.relationships.get(&user).copied() == Some(RELATIONSHIP_FRIEND);
        is_friend.then_some(user)
    }

    pub(in crate::ui) fn with_follow_voice_user_row(
        &self,
        mut items: Vec<Entry>,
        target: Target,
    ) -> Vec<Entry> {
        if !active() {
            return items;
        }
        let Some(user) = self.follow_voice_target_user(target) else {
            return items;
        };
        let checked = self
            .followed_voice_user
            .is_some_and(|followed| followed.user_id == user);
        items.push(Entry::Separator);
        items.push(Entry::Row(
            Row::new(Act::PluginFollowVoiceUser, "Follow User").check(checked),
        ));
        items
    }

    pub(in crate::ui) fn follow_voice_user_toggle(
        &mut self,
        target: Target,
        cx: &mut Context<Self>,
    ) {
        let Some(user) = self.follow_voice_target_user(target) else {
            return;
        };
        if self
            .followed_voice_user
            .is_some_and(|followed| followed.user_id == user)
        {
            self.followed_voice_user = None;
        } else {
            let current = self.followed_channel_for(user);
            self.followed_voice_user = Some(FollowedTarget {
                user_id: user,
                last_channel_id: current,
            });
        }
        cx.notify();
    }

    fn followed_channel_for(&self, user: Id) -> Option<Id> {
        for guild in &self.stores.guilds {
            if let Some(ch) = self.voice_channel_of(guild.id, user) {
                return Some(ch);
            }
        }
        self.voice_channel_of(0, user)
    }

    pub(in crate::ui) fn follow_voice_user_observe(
        &mut self,
        data: &Value,
        cx: &mut Context<Self>,
    ) {
        let Some(cfg) = plugins::with(config_in) else {
            return;
        };
        let Some(user) = data["user_id"].as_str().and_then(|s| s.parse::<Id>().ok()) else {
            return;
        };
        let guild = data["guild_id"]
            .as_str()
            .and_then(|s| s.parse::<Id>().ok())
            .unwrap_or(0);
        let new_channel = self.voice_channel_of(guild, user);
        let my_channel = self.call.as_ref().map(|c| c.channel);
        let is_friend = self.stores.relationships.get(&user).copied() == Some(RELATIONSHIP_FRIEND);
        let decision = decide(
            &mut self.followed_voice_user,
            cfg,
            user,
            guild,
            new_channel,
            my_channel,
            is_friend,
        );
        match decision {
            Decision::None => {}
            Decision::Join { guild, channel } => {
                if guild == 0 {
                    self.join_dm_call(channel, false, cx);
                } else {
                    self.join_voice(guild, channel, cx);
                }
            }
            Decision::Leave => {
                self.leave_voice(cx);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::plugin_hooks::tests::with_on;
    use serde_json::json;

    #[test]
    fn off_state_and_settings_follow_follow_voice_user() {
        assert!(config_in(&State::default()).is_none());
        let mut state = with_on(ID);
        assert_eq!(
            config_in(&state),
            Some(Config {
                only_when_in_voice: true,
                leave_when_user_leaves: false,
            })
        );
        state.set_value(ID, "onlyWhenInVoice", &json!(false));
        state.set_value(ID, "leaveWhenUserLeaves", &json!(true));
        assert_eq!(
            config_in(&state),
            Some(Config {
                only_when_in_voice: false,
                leave_when_user_leaves: true,
            })
        );
    }
}
