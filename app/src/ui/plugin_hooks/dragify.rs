//! Dragify UI hooks: user/channel/server drag ghosts, composer & chat body drop targets, and invite resolution
//! (Equicord `src/equicordplugins/dragify`, GPL-3.0-or-later).

use super::super::{Root, channel_drag, color, rail_folders};
use crate::net::Request;
use crate::plugins::dragify::{
    DragEntity, ID, InviteCacheEntry, cached_reusable_invite, format_channel_output,
    format_user_output, invite_url, now_millis, parse_drag_text, pick_reusable_invite,
    store_invite,
};
use dc_state::Id;
use gpui::{
    AppContext as _, Context, Div, InteractiveElement, IntoElement, ParentElement, Render,
    SharedString, Stateful, StatefulInteractiveElement, Styled, Window, div, px,
};
use serde_json::{Value, json};

#[derive(Clone, Debug)]
pub(in crate::ui) struct DragifyUserDrag {
    pub user_id: Id,
    pub label: SharedString,
}

struct UserGhost {
    label: SharedString,
}

impl Render for UserGhost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px(px(10.))
            .py(px(6.))
            .rounded(px(8.))
            .bg(color("--background-surface-higher"))
            .border_1()
            .border_color(color("--border-subtle"))
            .text_size(px(13.))
            .text_color(color("--text-strong"))
            .child(self.label.clone())
    }
}

pub(in crate::ui) fn on() -> bool {
    !crate::plugins::bypassed() && crate::plugins::with(|s| s.is_on(ID))
}

fn flag(key: &str) -> bool {
    on() && crate::plugins::with(|s| s.value(ID, key) == Value::Bool(true))
}

fn int_of(state: &crate::plugins::State, key: &str) -> i64 {
    state
        .value(ID, key)
        .as_i64()
        .or_else(|| state.value(ID, key).as_f64().map(|n| n as i64))
        .unwrap_or(0)
}

pub(in crate::ui) fn allow_chat_body_drop() -> bool {
    flag("allowChatBodyDrop")
}

pub(in crate::ui) fn wrap_user_drag(
    el: Stateful<Div>,
    user_id: Id,
    label: impl Into<SharedString>,
) -> Stateful<Div> {
    if !on() {
        return el;
    }
    let drag = DragifyUserDrag {
        user_id,
        label: label.into(),
    };
    el.on_drag(drag, |drag, _, _, cx| {
        cx.new(|_| UserGhost {
            label: drag.label.clone(),
        })
    })
}

pub(in crate::ui) fn attach_drop_handlers(el: Div, cx: &mut Context<Root>) -> Div {
    el.on_drop(cx.listener(|this, drag: &DragifyUserDrag, _, cx| {
        if on() {
            this.dragify_insert_user(drag.user_id, cx);
        }
    }))
    .on_drop(cx.listener(
        |this, drag: &super::super::voice_drag::VoiceUserDrag, _, cx| {
            if on() {
                this.dragify_insert_user(drag.user, cx);
            }
        },
    ))
    .on_drop(
        cx.listener(|this, drag: &channel_drag::ChannelDrag, _, cx| {
            if on() {
                this.dragify_insert_channel(drag.id, cx);
            }
        }),
    )
    .on_drop(cx.listener(|this, drag: &rail_folders::RailDrag, _, cx| {
        if on() && !drag.folder {
            this.dragify_drop_guild(drag.id, cx);
        }
    }))
    .on_drop(cx.listener(|this, raw: &String, _, cx| {
        if on() {
            this.dragify_drop_text(raw, cx);
        }
    }))
}

impl Root {
    fn dragify_drop_text(&mut self, raw: &str, cx: &mut Context<Self>) {
        match parse_drag_text(raw) {
            Some(DragEntity::User(id)) => self.dragify_insert_user(id, cx),
            Some(DragEntity::Channel { id, .. }) => self.dragify_insert_channel(id, cx),
            Some(DragEntity::Guild(id)) => self.dragify_drop_guild(id, cx),
            None => {}
        }
    }
    fn dragify_append_composer(&mut self, snippet: &str, cx: &mut Context<Self>) {
        if snippet.is_empty() {
            return;
        }
        let existing = self.composer.read(cx).text().to_owned();
        let insert = if existing.is_empty() || existing.ends_with([' ', '\n']) {
            format!("{snippet} ")
        } else {
            format!(" {snippet} ")
        };
        self.composer
            .update(cx, |editor, cx| editor.insert(&insert, cx));
        cx.notify();
    }

    pub(in crate::ui) fn dragify_insert_user(&mut self, user_id: Id, cx: &mut Context<Self>) {
        let mode = crate::plugins::with(|s| {
            s.value(ID, "userOutput")
                .as_str()
                .unwrap_or("mention")
                .to_owned()
        });
        let out = format_user_output(user_id, &mode);
        self.dragify_append_composer(&out, cx);
    }

    pub(in crate::ui) fn dragify_insert_channel(&mut self, channel_id: Id, cx: &mut Context<Self>) {
        let mode = crate::plugins::with(|s| {
            s.value(ID, "channelOutput")
                .as_str()
                .unwrap_or("mention")
                .to_owned()
        });
        let is_dm = self
            .stores
            .private_channels
            .iter()
            .any(|p| p.id == channel_id);
        let guild_id = if is_dm {
            None
        } else {
            self.guild_of_channel(channel_id).or(self.guild)
        };
        let out = format_channel_output(channel_id, guild_id, is_dm, &mode);
        self.dragify_append_composer(&out, cx);
    }

    fn dragify_resolve_invite_channel(&self, guild_id: Id) -> Option<Id> {
        let guild = self.stores.guild(guild_id)?;
        if let Some(current_ch) = self.channel
            && self.guild == Some(guild_id)
            && let Some(ch) = guild.channels.iter().find(|c| c.id == current_ch)
            && ch.kind != dc_state::ChannelKind::Category
            && self.can_in_channel(ch, dc_state::permissions::CREATE_INSTANT_INVITE)
        {
            return Some(ch.id);
        }
        let mut candidates: Vec<&dc_state::Channel> = guild
            .channels
            .iter()
            .filter(|ch| {
                ch.kind != dc_state::ChannelKind::Category
                    && self.can_in_channel(ch, dc_state::permissions::CREATE_INSTANT_INVITE)
            })
            .collect();
        candidates.sort_by_key(|ch| (ch.position, ch.id));
        candidates.first().map(|ch| ch.id)
    }

    pub(in crate::ui) fn dragify_drop_guild(&mut self, guild_id: Id, cx: &mut Context<Self>) {
        if !on() {
            return;
        }
        let reuse = flag("reuseExistingInvites");
        if reuse && let Some(url) = cached_reusable_invite(guild_id, now_millis()) {
            self.dragify_append_composer(&url, cx);
            return;
        }
        let Some(channel_id) = self.dragify_resolve_invite_channel(guild_id) else {
            self.put_app_toast("No channel available for invites.".to_owned(), false, cx);
            return;
        };
        if reuse {
            let _ = self.requests.send(Request::Rest {
                key: Some(format!("dragify:reuse:{guild_id}:{channel_id}")),
                method: reqwest::Method::GET,
                route: format!("/channels/{channel_id}/invites"),
                body: None,
            });
            return;
        }
        let max_age = crate::plugins::with(|state| int_of(state, "inviteExpireAfter")).max(0);
        let max_uses = crate::plugins::with(|state| int_of(state, "inviteMaxUses")).max(0);
        let temporary = flag("inviteTemporaryMembership");
        let _ = self.requests.send(Request::Rest {
            key: Some(format!("dragify:create:{guild_id}:{channel_id}")),
            method: reqwest::Method::POST,
            route: format!("/channels/{channel_id}/invites"),
            body: Some(json!({
                "max_age": max_age,
                "max_uses": max_uses,
                "temporary": temporary,
                "unique": true,
            })),
        });
    }

    pub(in crate::ui) fn dragify_fetched(
        &mut self,
        key: &str,
        body: &Value,
        cx: &mut Context<Self>,
    ) -> bool {
        if let Some(rest) = key.strip_prefix("dragify:reuse:") {
            let guild_id = rest
                .split(':')
                .next()
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or(0);
            let now = now_millis();
            if let Some(arr) = body.as_array()
                && let Some(entry) = pick_reusable_invite(arr, now)
            {
                let url = invite_url(&entry.code);
                if guild_id != 0 {
                    store_invite(guild_id, entry);
                }
                self.dragify_append_composer(&url, cx);
            } else {
                self.put_app_toast("No reusable invite available.".to_owned(), false, cx);
            }
            return true;
        }
        if let Some(rest) = key.strip_prefix("dragify:create:") {
            let guild_id = rest
                .split(':')
                .next()
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or(0);
            let now = now_millis();
            if let Some(entry) = InviteCacheEntry::from_json(body, now) {
                let url = invite_url(&entry.code);
                if guild_id != 0 {
                    store_invite(guild_id, entry);
                }
                self.show_success_toast("Invite created.".to_owned(), cx);
                self.dragify_append_composer(&url, cx);
            } else {
                self.put_app_toast("Unable to create invite.".to_owned(), false, cx);
            }
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_state_disables_dragify_hooks() {
        assert!(!on());
        assert!(!allow_chat_body_drop());
        assert!(!flag("reuseExistingInvites"));
    }
}
