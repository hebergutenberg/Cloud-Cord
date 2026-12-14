//! MessageLinkTooltip (`src/equicordplugins/messageLinkTooltip/index.tsx`, GPL-3.0-or-later):
//! displays message preview tooltips when hovering message links, reply headers, and forwarded messages.

use super::super::Root;
use super::super::tooltip::{Body, Side, Tip};
use super::message_link_embeds::CachedMsg;
use crate::plugins::State;
use crate::plugins::message_links::{TooltipDisplay, parse_discord_message_url, preview_snippet};
use dc_markdown::{Kind, Span};
use dc_state::Message;
use serde_json::Value;

const ID: &str = "MessageLinkTooltip";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::ui) struct Cfg {
    pub on_link: bool,
    pub on_reply: bool,
    pub on_forward: bool,
    pub display: TooltipDisplay,
}

fn read_in(state: &State) -> Option<Cfg> {
    if !state.is_on(ID) {
        return None;
    }
    let flag = |k: &str| state.value(ID, k) == Value::Bool(true);
    let text = |k: &str| state.value(ID, k);
    Some(Cfg {
        on_link: flag("onLink"),
        on_reply: flag("onReply"),
        on_forward: flag("onForward"),
        display: TooltipDisplay::parse(text("display").as_str().unwrap_or("auto")),
    })
}

pub(in crate::ui) fn config() -> Option<Cfg> {
    if crate::plugins::bypassed() {
        return None;
    }
    crate::plugins::with(read_in)
}

fn format_tip(msg: &Message, channel_label: Option<String>, display: TooltipDisplay) -> Tip {
    let author = msg.author.display_name();
    let snippet = preview_snippet(
        &msg.content,
        msg.attachments.len(),
        msg.embeds.len(),
        msg.sticker_items.len(),
    );
    let header = match (display, channel_label) {
        (TooltipDisplay::Compact, _) => author.to_owned(),
        (_, Some(ch)) => format!("{author} · {ch}"),
        (_, None) => format!("{author} · {}", msg.timestamp.format("%Y-%m-%d %H:%M")),
    };
    Tip::body(Body::Rich(header.into(), snippet.into()), Side::Top).after(200)
}

impl Root {
    pub(in crate::ui) fn link_tooltip_for_span(&self, span: &Span) -> Option<Tip> {
        let cfg = config().filter(|c| c.on_link)?;
        let (guild_id, channel_id, message_id) = match &span.kind {
            Kind::ChannelUrl {
                guild,
                channel,
                message: Some(msg_id),
                ..
            } => (*guild, *channel, *msg_id),
            Kind::Link(url) => {
                let parsed = parse_discord_message_url(url)?;
                (parsed.guild_id, parsed.channel_id, parsed.message_id)
            }
            _ => return None,
        };
        if !self.plugin_channel_readable(guild_id, channel_id) {
            return None;
        }
        crate::plugins::note(ID);
        let cached = self.plugin_lookup_or_fetch_message(channel_id, message_id);
        let ch_name = self.stores.guilds.iter().find_map(|g| {
            g.channels
                .iter()
                .find(|c| c.id == channel_id)
                .map(|c| format!("#{}", c.name))
        });
        match cached {
            Some(CachedMsg::Loaded(msg)) => Some(format_tip(&msg, ch_name, cfg.display)),
            Some(CachedMsg::Deleted) => Some(
                Tip::body(
                    Body::Rich(
                        "Message unavailable".into(),
                        "Original message could not be loaded.".into(),
                    ),
                    Side::Top,
                )
                .after(200),
            ),
            None => Some(Tip::text("Loading message preview...", Side::Top).after(150)),
        }
    }

    pub(in crate::ui) fn reply_tooltip_for_message(&self, target: &Message) -> Option<Tip> {
        let cfg = config().filter(|c| c.on_reply)?;
        crate::plugins::note(ID);
        Some(format_tip(target, None, cfg.display))
    }

    pub(in crate::ui) fn forward_tooltip_for_message(
        &self,
        snapshot_content: &str,
        author_or_source: &str,
    ) -> Option<Tip> {
        let cfg = config().filter(|c| c.on_forward)?;
        crate::plugins::note(ID);
        let snippet = preview_snippet(snapshot_content, 0, 0, 0);
        let title = if cfg.display == TooltipDisplay::Compact || author_or_source.is_empty() {
            "Forwarded message".to_owned()
        } else {
            format!("Forwarded from {author_or_source}")
        };
        Some(Tip::body(Body::Rich(title.into(), snippet.into()), Side::Top).after(200))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_state_returns_none_and_defaults_match_upstream() {
        assert_eq!(read_in(&State::default()), None);
        let mut s = State::default();
        s.set_enabled(ID, true);
        let cfg = read_in(&s).unwrap();
        assert!(cfg.on_link);
        assert!(cfg.on_reply);
        assert!(cfg.on_forward);
        assert_eq!(cfg.display, TooltipDisplay::Auto);
    }
}
