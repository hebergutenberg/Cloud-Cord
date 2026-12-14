//! Moving voice channel participants between voice and Stage channels by dragging their sidebar row.
//!
//! Mirrors official module `296216` (`"DRAGGABLE_USER"`), `588224` (`canDrag` with `MOVE_MEMBERS` and guest/lurker
//! exclusion), `778858` (`setChannel` -> `PATCH /guilds/{guild}/members/{user}`), and stylesheet `f4b2f93f8f92b799`
//! (`.containerUserOver_Wx6SnQ:after`).

use super::{Root, color, member_actions, voice_alerts};
use dc_state::members::Member;
use dc_state::{Channel, ChannelKind, Guild, Id, VoiceState, permissions};
use gpui::{
    AnyElement, Bounds, Context, DragMoveEvent, FontWeight, Image, IntoElement, Pixels, Render,
    Rgba, SharedString, Window, canvas, div, img, prelude::*, px,
};
use serde_json::json;
use std::cell::RefCell;
use std::sync::Arc;

/// Member flag bit `1 << 4` (`IS_GUEST`).
const MEMBER_FLAG_IS_GUEST: u64 = 1 << 4;

/// Drag payload for moving a voice participant (`"DRAGGABLE_USER"`).
#[derive(Clone)]
pub(super) struct VoiceUserDrag {
    pub guild: Id,
    pub user: Id,
    pub from_channel: Id,
    pub label: SharedString,
    pub avatar: Option<Arc<Image>>,
}

pub(super) struct Ghost {
    label: SharedString,
    avatar: Option<Arc<Image>>,
}

impl Render for Ghost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .h(px(32.))
            .max_w(px(220.))
            .px(px(8.))
            .flex()
            .items_center()
            .gap(px(8.))
            .rounded(px(6.))
            .opacity(0.85)
            .bg(color("--background-surface-high"))
            .border_1()
            .border_color(color("--border-subtle"))
            .shadow(vec![gpui::BoxShadow {
                color: color("--opacity-black-40").into(),
                offset: gpui::point(px(0.), px(2.)),
                blur_radius: px(6.),
                spread_radius: px(0.),
                inset: false,
            }])
            .child(
                div()
                    .size(px(24.))
                    .flex_none()
                    .rounded_full()
                    .overflow_hidden()
                    .bg(color("--background-mod-normal"))
                    .children(
                        self.avatar
                            .clone()
                            .map(|picture| img(picture).size(px(24.)).rounded_full()),
                    ),
            )
            .child(
                div()
                    .min_w(px(0.))
                    .truncate()
                    .text_size(px(14.))
                    .line_height(px(18.))
                    .font_weight(FontWeight(500.))
                    .text_color(color("--text-strong"))
                    .child(self.label.clone()),
            )
    }
}

#[derive(Default)]
pub(super) struct State {
    /// Active drag `(guild, user, from_channel)`, set while dragging over the sidebar.
    pub active: Option<(Id, Id, Id)>,
    /// Target voice or Stage channel currently highlighted with the green drop border.
    pub over: Option<Id>,
}

struct DropZone {
    channel: Id,
    top: f32,
    height: f32,
}

thread_local! {
    static ZONES: RefCell<Vec<DropZone>> = const { RefCell::new(Vec::new()) };
}

/// Whether `channel` is a voice or Stage channel that accepts dropped participants.
pub(super) fn is_vocal_channel(kind: ChannelKind) -> bool {
    matches!(kind, ChannelKind::Voice | ChannelKind::Other(13))
}

/// Module `588224` guest/lurker exclusion (`joined_at == null` or `IS_GUEST`), waived for `CONFERENCE` guilds.
pub(super) fn is_guest_or_lurker(guild: &Guild, member: Option<&Member>) -> bool {
    if guild.features.iter().any(|feature| feature == "CONFERENCE") {
        return false;
    }
    member.is_some_and(|m| m.joined_at.is_none() || (m.flags & MEMBER_FLAG_IS_GUEST) != 0)
}

/// Whether `me` may start dragging `member` out of `source` (module `588224` `canDrag`).
pub(super) fn can_drag_voice_user(
    guild: &Guild,
    source: &Channel,
    me: permissions::Me,
    member: Option<&Member>,
) -> bool {
    is_vocal_channel(source.kind)
        && permissions::can_in_channel(guild, source, me, permissions::MOVE_MEMBERS)
        && !is_guest_or_lurker(guild, member)
}

/// Whether `me` may drop a dragged voice participant into `target` (module `296216` `canDrop`).
///
/// Mirrors `296216`: requires `MOVE_MEMBERS` and `CONNECT` on `target`, bypasses `user_limit`
/// (`mover = true`), and rejects non-Stage voice channels whose video call reached `max_video_channel_users + 1`.
pub(super) fn can_drop_voice_user(
    guild: &Guild,
    target: &Channel,
    me: permissions::Me,
    target_states: &[&VoiceState],
) -> bool {
    if !is_vocal_channel(target.kind) {
        return false;
    }
    if !permissions::can_in_channel(guild, target, me, permissions::MOVE_MEMBERS)
        || !permissions::can_in_channel(guild, target, me, permissions::CONNECT)
    {
        return false;
    }
    if target.kind == ChannelKind::Other(13) {
        return true;
    }
    let has_video = target_states.iter().any(|state| state.self_video);
    !voice_alerts::voice_channel_full(
        target_states.len() as u64,
        target.user_limit,
        has_video,
        guild.max_video_channel_users,
        true,
    )
}

/// Pure decision for whether a drop should emit `PATCH /guilds/{guild}/members/{user}` with `channel_id`.
pub(super) fn should_move_on_drop(
    guild: &Guild,
    target: &Channel,
    me: permissions::Me,
    current_channel: Option<Id>,
    target_states: &[&VoiceState],
) -> bool {
    current_channel != Some(target.id) && can_drop_voice_user(guild, target, me, target_states)
}

impl Root {
    /// Clears stale drop highlight once GPUI finishes or cancels the active drag.
    pub(super) fn voice_drag_frame(&mut self, cx: &mut Context<Self>) {
        if (self.voice_drag.active.is_some() || self.voice_drag.over.is_some())
            && !cx.has_active_drag()
        {
            self.voice_drag.active = None;
            self.voice_drag.over = None;
        }
    }

    /// Resets painted drop zones before rebuilding the sidebar channel list.
    pub(super) fn voice_drag_begin(&self) {
        ZONES.with(|zones| zones.borrow_mut().clear());
    }

    /// Whether the current user can drag `member` from `(guild, channel)`.
    pub(super) fn can_drag_voice_member(&self, guild: Id, channel: Id, member: Id) -> bool {
        let Some(me) = self.stores.me() else {
            return false;
        };
        let Some(known) = self.stores.guild(guild) else {
            return false;
        };
        let Some(source) = known.channels.iter().find(|ch| ch.id == channel) else {
            return false;
        };
        can_drag_voice_user(known, source, me, self.stores.members.get(guild, member))
    }

    /// Builds the drag preview entity for a voice participant row.
    pub(super) fn voice_drag_ghost(
        drag: &VoiceUserDrag,
        cx: &mut gpui::App,
    ) -> gpui::Entity<Ghost> {
        let label = drag.label.clone();
        let avatar = drag.avatar.clone();
        cx.new(|_| Ghost { label, avatar })
    }

    /// Wraps a voice or Stage channel header together with its participant/activity/invite rows as one
    /// drop target, painting `.containerUserOver_Wx6SnQ:after` (`--green-360` 10% fill, 2px 50% border)
    /// while a valid dragged user hovers anywhere in the group.
    pub(super) fn voice_drag_target_wrap(
        &self,
        channel: Id,
        header: AnyElement,
        children: Vec<AnyElement>,
    ) -> AnyElement {
        let highlighted = self.voice_drag.over == Some(channel);
        let mut group = div()
            .id(SharedString::from(format!("voice-drop-{channel}")))
            .relative()
            .flex_none()
            .flex()
            .flex_col()
            .child(
                canvas(
                    move |bounds: Bounds<Pixels>, _, _| {
                        ZONES.with(|zones| {
                            zones.borrow_mut().push(DropZone {
                                channel,
                                top: f32::from(bounds.origin.y),
                                height: f32::from(bounds.size.height),
                            })
                        });
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            .child(header)
            .children(children);
        if highlighted {
            let base = color("--green-360");
            let fill_color = Rgba { a: 0.1, ..base };
            let border_color = Rgba { a: 0.5, ..base };
            group = group.child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(px(8.))
                    .right(px(9.))
                    .rounded(px(4.))
                    .bg(fill_color)
                    .border_2()
                    .border_color(border_color),
            );
        }
        group.into_any_element()
    }

    /// Updates which voice or Stage channel is hovered during a `VoiceUserDrag`.
    pub(super) fn voice_drag_moved(
        &mut self,
        event: &DragMoveEvent<VoiceUserDrag>,
        cx: &mut Context<Self>,
    ) {
        let drag = event.drag(cx);
        let (guild_id, user_id, from_channel) = (drag.guild, drag.user, drag.from_channel);
        let y = f32::from(event.event.position.y);
        let hit = ZONES.with(|zones| {
            zones
                .borrow()
                .iter()
                .find(|zone| y >= zone.top && y < zone.top + zone.height)
                .map(|zone| zone.channel)
        });
        let next_over = hit.filter(|&target_id| {
            target_id != from_channel
                && self.guild == Some(guild_id)
                && self.stores.me().is_some_and(|me| {
                    self.stores.guild(guild_id).is_some_and(|guild| {
                        guild
                            .channels
                            .iter()
                            .find(|ch| ch.id == target_id)
                            .is_some_and(|target| {
                                let states = self.stores.voice_members(guild_id, target_id);
                                can_drop_voice_user(guild, target, me, &states)
                            })
                    })
                })
        });
        let next_active = Some((guild_id, user_id, from_channel));
        if self.voice_drag.active != next_active || self.voice_drag.over != next_over {
            self.voice_drag.active = next_active;
            self.voice_drag.over = next_over;
            self.tip = None;
            cx.notify();
        }
    }

    /// Commits a dropped `VoiceUserDrag` via `PATCH /guilds/{guild}/members/{user}` (`channel_id`).
    pub(super) fn voice_user_dropped(&mut self, drag: &VoiceUserDrag, cx: &mut Context<Self>) {
        let target_id = self.voice_drag.over.take();
        self.voice_drag.active = None;
        let Some(target_id) = target_id else {
            cx.notify();
            return;
        };
        if self.guild != Some(drag.guild) {
            cx.notify();
            return;
        }
        let Some(me) = self.stores.me() else {
            cx.notify();
            return;
        };
        let Some(guild) = self.stores.guild(drag.guild) else {
            cx.notify();
            return;
        };
        let Some(target) = guild.channels.iter().find(|ch| ch.id == target_id) else {
            cx.notify();
            return;
        };
        let current_channel = self
            .stores
            .voice_states
            .get(&drag.guild)
            .and_then(|states| states.iter().find(|s| s.user_id == drag.user))
            .map(|s| s.channel_id);
        let target_states = self.stores.voice_members(drag.guild, target_id);
        if should_move_on_drop(guild, target, me, current_channel, &target_states) {
            let _ = self.requests.send(member_actions::member_patch(
                drag.guild,
                drag.user,
                "channel_id",
                json!(target_id.to_string()),
            ));
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dc_state::permissions::{ADMINISTRATOR, CONNECT, MOVE_MEMBERS};

    fn make_guild(owner: Id, everyone_perms: u64, features: Vec<&str>, max_video: u64) -> Guild {
        Guild::from_value(&json!({
            "id": "10",
            "name": "G",
            "owner_id": owner.to_string(),
            "max_video_channel_users": max_video,
            "features": features,
            "roles": [{"id": "10", "name": "@everyone", "permissions": everyone_perms.to_string(), "position": 0}],
            "channels": [
                {"id": "100", "type": 2, "name": "VC 1", "position": 0, "user_limit": 2},
                {"id": "101", "type": 2, "name": "VC 2", "position": 1, "user_limit": 2},
                {"id": "102", "type": 13, "name": "Stage", "position": 2},
                {"id": "103", "type": 0, "name": "text", "position": 3},
                {
                    "id": "104",
                    "type": 2,
                    "name": "Locked VC",
                    "position": 4,
                    "permission_overwrites": [
                        {"id": "10", "type": 0, "allow": "0", "deny": CONNECT.to_string()}
                    ]
                }
            ]
        }))
        .expect("guild builds")
    }

    fn make_member(id: Id, joined_at: Option<&str>, flags: u64) -> Member {
        Member::from_value(
            &json!({
                "user": {"id": id.to_string(), "username": format!("u{id}")},
                "roles": [],
                "joined_at": joined_at,
                "flags": flags
            }),
            None,
        )
        .expect("member builds")
    }

    fn make_vs(user: Id, channel: Id, video: bool) -> VoiceState {
        VoiceState {
            user_id: user,
            channel_id: channel,
            self_video: video,
            ..Default::default()
        }
    }

    fn me(id: Id) -> permissions::Me {
        permissions::Me {
            id,
            mfa_enabled: true,
        }
    }

    #[test]
    fn can_drag_checks_move_members_and_guest_exclusion() {
        let no_perm = make_guild(999, CONNECT, vec![], 25);
        let vc1 = no_perm.channels.iter().find(|c| c.id == 100).unwrap();
        let regular = make_member(2, Some("2025-01-01T00:00:00Z"), 0);
        assert!(!can_drag_voice_user(&no_perm, vc1, me(1), Some(&regular)));
        // Guild owner bypasses role permissions.
        assert!(can_drag_voice_user(&no_perm, vc1, me(999), Some(&regular)));

        let mod_guild = make_guild(999, CONNECT | MOVE_MEMBERS, vec![], 25);
        let vc1 = mod_guild.channels.iter().find(|c| c.id == 100).unwrap();
        // Self-drag allowed with MOVE_MEMBERS.
        assert!(can_drag_voice_user(&mod_guild, vc1, me(1), Some(&regular)));
        // Uncached sparse member allowed rather than silently blocking valid moves.
        assert!(can_drag_voice_user(&mod_guild, vc1, me(1), None));
        // Guest/lurker (`joined_at: null` or `IS_GUEST` flag) blocked outside CONFERENCE guilds.
        let lurker = make_member(3, None, 0);
        let guest = make_member(4, Some("2025-01-01T00:00:00Z"), MEMBER_FLAG_IS_GUEST);
        assert!(!can_drag_voice_user(&mod_guild, vc1, me(1), Some(&lurker)));
        assert!(!can_drag_voice_user(&mod_guild, vc1, me(1), Some(&guest)));

        // CONFERENCE guilds waive guest/lurker restriction.
        let conf = make_guild(999, CONNECT | MOVE_MEMBERS, vec!["CONFERENCE"], 25);
        let vc1 = conf.channels.iter().find(|c| c.id == 100).unwrap();
        assert!(can_drag_voice_user(&conf, vc1, me(1), Some(&lurker)));
        assert!(can_drag_voice_user(&conf, vc1, me(1), Some(&guest)));
    }

    #[test]
    fn can_drop_enforces_perms_user_limit_bypass_video_cap_and_stage() {
        let guild = make_guild(999, CONNECT | MOVE_MEMBERS, vec![], 2);
        let vc2 = guild.channels.iter().find(|c| c.id == 101).unwrap();
        let stage = guild.channels.iter().find(|c| c.id == 102).unwrap();
        let text = guild.channels.iter().find(|c| c.id == 103).unwrap();
        let locked = guild.channels.iter().find(|c| c.id == 104).unwrap();

        // Text channels never accept voice user drops.
        assert!(!can_drop_voice_user(&guild, text, me(1), &[]));
        // Locked channel (CONNECT denied) rejected for non-admin, allowed for admin/owner.
        assert!(!can_drop_voice_user(&guild, locked, me(1), &[]));
        assert!(can_drop_voice_user(&guild, locked, me(999), &[]));
        let admin_guild = make_guild(999, ADMINISTRATOR, vec![], 2);
        let admin_locked = admin_guild.channels.iter().find(|c| c.id == 104).unwrap();
        assert!(can_drop_voice_user(&admin_guild, admin_locked, me(1), &[]));

        // `user_limit = 2` is bypassed for a mover when no video is active.
        let s1 = make_vs(11, 101, false);
        let s2 = make_vs(12, 101, false);
        let s3 = make_vs(13, 101, false);
        assert!(can_drop_voice_user(&guild, vc2, me(1), &[&s1, &s2]));
        assert!(can_drop_voice_user(&guild, vc2, me(1), &[&s1, &s2, &s3]));

        // With active video and `max_video_channel_users = 2`, mover gets +1 seat (2 ok, 3 full).
        let v1 = make_vs(11, 101, true);
        assert!(can_drop_voice_user(&guild, vc2, me(1), &[&v1, &s2]));
        assert!(!can_drop_voice_user(&guild, vc2, me(1), &[&v1, &s2, &s3]));

        // Stage channels accept drops and have no voice video cap.
        assert!(can_drop_voice_user(&guild, stage, me(1), &[&v1, &s2, &s3]));

        // Dropping onto the user's current channel is a no-op.
        assert!(!should_move_on_drop(&guild, vc2, me(1), Some(101), &[]));
        assert!(should_move_on_drop(&guild, vc2, me(1), Some(100), &[]));
    }
}
