//! UserVoiceShow (Vencord `src/plugins/userVoiceShow`, GPL-3.0-or-later): a speaker beside a person who is in a voice
//! channel. Not part of the pinned client.
//!
//! `VoiceChannelIndicator`: the person's voice state (`getVoiceStateForUser`) in a channel you may see (a server
//! channel without View Channel shows nothing); the glyph is the locked speaker where you may not connect, else the
//! deafened, muted or plain speaker by their state (server or own mute and deafen), 16px in
//! `--interactive-icon-default`, `--interactive-icon-hover` under the pointer. Its tooltip says "In Voice Chat" and
//! the channel. A click opens the channel after 250 ms, a double click joins it instead ("You cannot join the user's
//! Voice Channel" where you may not connect). It sits after the name in the member list and the DM list
//! (`showInMemberList`), in message headers (`showInMessages`) and after the name in the DM sidebar's profile
//! (`showInUserProfileModal`).
//!
//! The tooltip also shows the speaker and the avatars of who is in the channel (`UserSummaryItem`, at most 13). The
//! profile popout and the full profile show the indicator after the name too (`showInUserProfileModal`, the original's
//! nickname icon).
//!
//! GAP: the Friends list's action button.

use super::super::tooltip::{Body, Side, Tip};
use super::super::{Root, color};
use crate::plugins::State;
use dc_state::Id;
use dc_state::permissions::{CONNECT, VIEW_CHANNEL};
use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, px, svg,
};
use serde_json::Value;
use std::cell::Cell;
use std::time::Duration;

const ID: &str = "UserVoiceShow";

thread_local! {
    /// The click waiting for its 250 ms (`clickTimers`): a second click within them joins instead.
    static PENDING: Cell<Option<u64>> = const { Cell::new(None) };
}

/// Where the indicator is drawn, by its setting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::ui) enum Place {
    /// `showInMemberList`: the member list and the DM list.
    MemberList,
    /// `showInMessages`.
    Message,
    /// `showInUserProfileModal`.
    Profile,
}

pub(super) fn shown_in(state: &State, place: Place) -> bool {
    if !state.is_on(ID) {
        return false;
    }
    let key = match place {
        Place::MemberList => "showInMemberList",
        Place::Message => "showInMessages",
        Place::Profile => "showInUserProfileModal",
    };
    state.value(ID, key) == Value::Bool(true)
}

/// The glyph: `LockedSpeakerIcon`, `DeafIcon`, `MutedIcon` or `SpeakerIcon`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Glyph {
    Locked,
    Deaf,
    Muted,
    Speaker,
}

impl Glyph {
    pub(super) fn of(locked: bool, deaf: bool, muted: bool) -> Self {
        if locked {
            Glyph::Locked
        } else if deaf {
            Glyph::Deaf
        } else if muted {
            Glyph::Muted
        } else {
            Glyph::Speaker
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Glyph::Locked => "icons/plugin_uvs_locked.svg",
            Glyph::Deaf => "icons/plugin_uvs_deaf.svg",
            Glyph::Muted => "icons/plugin_uvs_muted.svg",
            Glyph::Speaker => "icons/plugin_uvs_speaker.svg",
        }
    }
}

/// What the indicator knows of a person's voice state.
struct Spot {
    guild: Id,
    channel: Id,
    name: String,
    locked: bool,
    glyph: Glyph,
}

impl Root {
    fn user_voice_spot(&self, user: Id) -> Option<Spot> {
        let (guild, state) = self
            .stores
            .voice_states
            .iter()
            .find_map(|(guild, states)| {
                states
                    .iter()
                    .find(|state| state.user_id == user && state.channel_id != 0)
                    .map(|state| (*guild, state))
            })?;
        let muted = state.mute || state.self_mute;
        let deaf = state.deaf || state.self_deaf;
        if guild == 0 {
            let name = self
                .stores
                .private_channels
                .iter()
                .find(|channel| channel.id == state.channel_id)
                .map(|channel| channel.name.clone().unwrap_or_default())
                .unwrap_or_default();
            return Some(Spot {
                guild,
                channel: state.channel_id,
                name,
                locked: false,
                glyph: Glyph::of(false, deaf, muted),
            });
        }
        let channel = self
            .stores
            .guild(guild)?
            .channels
            .iter()
            .find(|channel| channel.id == state.channel_id)?
            .clone();
        if !self.can_in_channel(&channel, VIEW_CHANNEL) {
            return None;
        }
        if super::equi_tweaks::hide_voice_indicator_for_muted_channels()
            && self
                .stores
                .guild_settings
                .channel_muted(guild, channel.id, chrono::Utc::now())
        {
            return None;
        }
        let locked = !self.can_in_channel(&channel, CONNECT);
        Some(Spot {
            guild,
            channel: channel.id,
            name: channel.name.clone(),
            locked,
            glyph: Glyph::of(locked, deaf, muted),
        })
    }

    /// The indicator of `user` at `place`, or nothing (off there, or not in a voice channel you may see).
    pub(in crate::ui) fn user_voice_indicator(
        &self,
        user: Id,
        place: Place,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if crate::plugins::bypassed() || !crate::plugins::with(|state| shown_in(state, place)) {
            return None;
        }
        let spot = self.user_voice_spot(user)?;
        let (guild, channel, locked) = (spot.guild, spot.channel, spot.locked);
        let key = format!("uvs-{place:?}-{user}");
        let button = div()
            .id(SharedString::from(key.clone()))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .text_color(color("--interactive-icon-default"))
            .hover(|style| style.text_color(color("--interactive-icon-hover")))
            .child(svg().path(spot.glyph.icon()).size(px(16.)).flex_none())
            .on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
                cx.stop_propagation();
                this.user_voice_clicked(guild, channel, locked, event.click_count(), cx);
            }));
        let label = if guild == 0 {
            spot.name.clone()
        } else {
            format!("#{}", spot.name)
        };
        // `VoiceStateStore.getVoiceStatesForChannel(channel)`: who is in it, their avatars asked for now.
        let members: Vec<Id> = self
            .stores
            .voice_states
            .get(&guild)
            .map(|states| {
                states
                    .iter()
                    .filter(|state| state.channel_id == channel)
                    .map(|state| state.user_id)
                    .collect()
            })
            .unwrap_or_default();
        for member in members.iter().take(13) {
            if let Some(user) = self.stores.users.get(member) {
                let (key, url) = super::super::avatar_source(user);
                self.want_image(key, url, cx);
            }
        }
        Some(
            self.with_tip(
                key,
                Tip::body(
                    Body::VoiceChannel {
                        channel: SharedString::from(label),
                        locked,
                        members,
                    },
                    Side::Top,
                ),
                button,
                cx,
            )
            .ml(px(4.))
            .into_any_element(),
        )
    }

    /// `onClick`: one click opens the channel after 250 ms, a second within that time joins it.
    fn user_voice_clicked(
        &mut self,
        guild: Id,
        channel: Id,
        locked: bool,
        clicks: usize,
        cx: &mut Context<Self>,
    ) {
        if clicks > 1 {
            if locked {
                self.put_app_toast(
                    "You cannot join the user's Voice Channel".to_owned(),
                    false,
                    cx,
                );
                return;
            }
            PENDING.with(|pending| pending.set(None));
            // `selectVoiceChannel`: a DM or group call is joined as one, a server channel as a voice channel.
            if guild == 0 {
                self.join_dm_call(channel, false, cx);
            } else {
                self.join_voice(guild, channel, cx);
            }
            return;
        }
        let ticket = rand::random::<u64>();
        PENDING.with(|pending| pending.set(Some(ticket)));
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(250))
                .await;
            let _ = this.update(cx, |this, cx| {
                if PENDING.with(|pending| pending.get()) == Some(ticket) {
                    PENDING.with(|pending| pending.set(None));
                    // `transitionToChannel`: a DM opens under Home.
                    if guild == 0 {
                        this.select_home(Some(channel));
                    } else {
                        this.select(guild, Some(channel));
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn places_follow_their_switches_and_the_glyph_its_state() {
        assert!(!shown_in(&State::default(), Place::Message));
        let mut state = State::default();
        state.set_enabled(ID, true);
        for place in [Place::MemberList, Place::Message, Place::Profile] {
            assert!(shown_in(&state, place));
        }
        state.set_value(ID, "showInMessages", &json!(false));
        assert!(!shown_in(&state, Place::Message));
        assert_eq!(Glyph::of(true, true, true), Glyph::Locked);
        assert_eq!(Glyph::of(false, true, true), Glyph::Deaf);
        assert_eq!(Glyph::of(false, false, true), Glyph::Muted);
        assert_eq!(Glyph::of(false, false, false), Glyph::Speaker);
    }
}
