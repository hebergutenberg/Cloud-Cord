//! MessageLinkEmbeds (`src/plugins/messageLinkEmbeds/index.tsx`, GPL-3.0-or-later):
//! embeds Discord message previews below messages containing message links, with message cache and allow/block filters.

use super::super::{Root, avatar_source, color};
use super::action_chip;
use crate::net::Request;
use crate::plugins::State;
use crate::plugins::message_links::{
    AutomodMode, ListMode, allows_ids, extract_message_links, parse_id_list, preview_snippet,
};
use dc_state::{Id, Message, permissions};
use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, img, prelude::*, px,
};
use serde_json::Value;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

const ID: &str = "MessageLinkEmbeds";
const FETCH_PREFIX: &str = "plugin-mle-msg:";

#[derive(Clone)]
pub(in crate::ui) struct Cfg {
    pub background_color: bool,
    pub automod_embeds: AutomodMode,
    pub list_mode: ListMode,
    pub ids: Vec<Id>,
}

#[derive(Clone)]
pub(in crate::ui) enum CachedMsg {
    Loaded(Box<Message>),
    Deleted,
}

#[derive(Default)]
struct CacheState {
    messages: HashMap<(Id, Id), CachedMsg>,
    pending: HashSet<(Id, Id)>,
}

thread_local! {
    static CACHE: RefCell<CacheState> = RefCell::new(CacheState::default());
}

fn read_in(state: &State) -> Option<Cfg> {
    if !state.is_on(ID) {
        return None;
    }
    let flag = |k: &str| state.value(ID, k) == Value::Bool(true);
    let key = |k: &str| state.value(ID, k);
    let background_color = flag("messageBackgroundColor");
    let automod_embeds = AutomodMode::parse(key("automodEmbeds").as_str().unwrap_or("never"));
    let list_mode = ListMode::parse(key("listMode").as_str().unwrap_or("blacklist"));
    let ids = parse_id_list(key("idList").as_str().unwrap_or(""));
    Some(Cfg {
        background_color,
        automod_embeds,
        list_mode,
        ids,
    })
}

pub(in crate::ui) fn config() -> Option<Cfg> {
    if crate::plugins::bypassed() {
        return None;
    }
    crate::plugins::with(read_in)
}

pub(in crate::ui) fn clear_cache() {
    CACHE.with(|c| {
        let mut st = c.borrow_mut();
        st.messages.clear();
        st.pending.clear();
    });
}

pub(in crate::ui) fn cached_message(channel_id: Id, message_id: Id) -> Option<CachedMsg> {
    CACHE.with(|c| c.borrow().messages.get(&(channel_id, message_id)).cloned())
}

pub(in crate::ui) fn record_fetched(channel_id: Id, message_id: Id, msg: CachedMsg) {
    CACHE.with(|c| {
        let mut st = c.borrow_mut();
        st.pending.remove(&(channel_id, message_id));
        st.messages.insert((channel_id, message_id), msg);
    });
}

impl Root {
    /// Looks up a target message from stores or cache, queuing `GET /channels/{c}/messages?limit=1&around={m}` once.
    pub(in crate::ui) fn plugin_lookup_or_fetch_message(
        &self,
        channel_id: Id,
        message_id: Id,
    ) -> Option<CachedMsg> {
        if let Some(local) = self
            .stores
            .messages
            .get(&channel_id)
            .and_then(|list| list.iter().find(|m| m.id == message_id))
        {
            return Some(CachedMsg::Loaded(Box::new(local.clone())));
        }
        if let Some(hit) = cached_message(channel_id, message_id) {
            return Some(hit);
        }
        let already_asked = CACHE.with(|c| {
            let mut st = c.borrow_mut();
            !st.pending.insert((channel_id, message_id))
        });
        if !already_asked {
            let _ = self.requests.send(Request::Fetch {
                key: format!("{FETCH_PREFIX}{channel_id}:{message_id}"),
                route: format!("/channels/{channel_id}/messages?limit=1&around={message_id}"),
            });
        }
        None
    }

    pub(in crate::ui) fn message_link_cache_fetched(&mut self, key: &str, body: &Value) -> bool {
        let Some(rest) = key.strip_prefix(FETCH_PREFIX) else {
            return false;
        };
        let Some((ch_str, msg_str)) = rest.split_once(':') else {
            return true;
        };
        let (Ok(channel_id), Ok(message_id)) = (ch_str.parse::<Id>(), msg_str.parse::<Id>()) else {
            return true;
        };
        let parsed = body["body"]
            .as_array()
            .or_else(|| body.as_array())
            .and_then(|arr| arr.first())
            .and_then(Message::from_value);
        match parsed {
            Some(msg) if msg.id == message_id => {
                record_fetched(channel_id, message_id, CachedMsg::Loaded(Box::new(msg)));
            }
            _ => {
                record_fetched(channel_id, message_id, CachedMsg::Deleted);
            }
        }
        true
    }

    pub(in crate::ui) fn plugin_channel_readable(
        &self,
        guild_id: Option<Id>,
        channel_id: Id,
    ) -> bool {
        if let Some(gid) = guild_id
            && let Some(guild) = self.stores.guild(gid)
            && let Some(ch) = guild.channels.iter().find(|c| c.id == channel_id)
        {
            return self.can_in_channel(ch, permissions::VIEW_CHANNEL);
        }
        if guild_id.is_none() {
            return self
                .stores
                .private_channels
                .iter()
                .any(|dm| dm.id == channel_id);
        }
        true
    }

    pub(in crate::ui) fn message_link_embeds_accessories(
        &self,
        message: &Message,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let Some(cfg) = config() else {
            return Vec::new();
        };
        let links = extract_message_links(&message.content);
        if links.is_empty() {
            return Vec::new();
        }
        let has_automod_embed = message.embeds.iter().any(|e| {
            e.kind == "auto_moderation_message" || e.kind == "auto_moderation_notification"
        });
        if has_automod_embed && cfg.automod_embeds == AutomodMode::Never {
            return Vec::new();
        }
        crate::plugins::note(ID);
        let mut out = Vec::new();
        for (idx, link) in links.into_iter().enumerate() {
            if !self.plugin_channel_readable(link.guild_id, link.channel_id) {
                continue;
            }
            let Some(CachedMsg::Loaded(target)) =
                self.plugin_lookup_or_fetch_message(link.channel_id, link.message_id)
            else {
                continue;
            };
            if !allows_ids(
                cfg.list_mode,
                &cfg.ids,
                link.guild_id,
                link.channel_id,
                target.author.id,
            ) {
                continue;
            }
            let (av_key, av_url) = avatar_source(&target.author);
            let avatar = self.images.get(&av_key).cloned();
            if avatar.is_none() {
                self.want_image(av_key, av_url, cx);
            }
            let snippet = preview_snippet(
                &target.content,
                target.attachments.len(),
                target.embeds.len(),
                target.sticker_items.len(),
            );
            let ch_label = self
                .stores
                .guilds
                .iter()
                .find_map(|g| {
                    let ch = g.channels.iter().find(|c| c.id == link.channel_id)?;
                    Some(format!("#{} · {}", ch.name, g.name))
                })
                .unwrap_or_else(|| "Direct Message".to_owned());
            let jump_guild = link.guild_id;
            let jump_ch = link.channel_id;
            let jump_msg = link.message_id;
            let card_bg = if cfg.background_color {
                "--background-base-lower"
            } else {
                "--background-surface-high"
            };
            out.push(
                div()
                    .id(SharedString::from(format!(
                        "plugin-mle-{}-{idx}",
                        message.id
                    )))
                    .max_w(px(520.))
                    .rounded(px(6.))
                    .bg(color(card_bg))
                    .border_1()
                    .border_color(color("--border-subtle"))
                    .border_l(px(4.))
                    .border_color(color("--border-normal"))
                    .px(px(12.))
                    .py(px(8.))
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .when_some(avatar, |row, img_arc| {
                                row.child(img(img_arc).size(px(18.)).rounded_full().flex_none())
                            })
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .font_weight(FontWeight(600.))
                                    .text_color(color("--text-strong"))
                                    .child(target.author.display_name().to_owned()),
                            )
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(color("--text-muted"))
                                    .child(target.timestamp.format("%Y-%m-%d %H:%M").to_string()),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(13.))
                            .text_color(color("--text-default"))
                            .child(snippet),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!(
                                "plugin-mle-jump-{}-{idx}",
                                message.id
                            )))
                            .cursor_pointer()
                            .text_size(px(11.))
                            .text_color(color("--text-link"))
                            .hover(|s| s.underline())
                            .child(format!("Jump to {ch_label}"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.jump_to_message_in(jump_guild, jump_ch, jump_msg, true, None);
                                cx.notify();
                            })),
                    )
                    .into_any_element(),
            );
        }
        out
    }

    pub(in crate::ui) fn message_link_embeds_settings(&self, cx: &mut Context<Self>) -> AnyElement {
        let count = CACHE.with(|c| c.borrow().messages.len());
        div()
            .flex()
            .items_center()
            .gap(px(10.))
            .child(
                action_chip("mle-clear-cache", "Clear Message Cache", false, false).on_click(
                    cx.listener(|this, _, _, cx| {
                        clear_cache();
                        this.show_success_toast(
                            "Cleared cached message link previews.".to_owned(),
                            cx,
                        );
                        cx.notify();
                    }),
                ),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(color("--text-muted"))
                    .child(format!("{count} cached message(s)")),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_state_returns_none_and_on_reads_settings() {
        assert!(read_in(&State::default()).is_none());
        let mut s = State::default();
        s.set_enabled(ID, true);
        let cfg = read_in(&s).unwrap();
        assert!(!cfg.background_color);
        assert_eq!(cfg.automod_embeds, AutomodMode::Never);
        assert_eq!(cfg.list_mode, ListMode::Blacklist);
        assert!(cfg.ids.is_empty());
    }
}
