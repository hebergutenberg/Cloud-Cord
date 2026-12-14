//! Dearrow (`src/plugins/dearrow/index.tsx`, GPL-3.0-or-later):
//! replaces clickbait YouTube embed titles and thumbnails with community versions from sponsor.ajay.app
//! with an interactive toggle pill on each supported YouTube embed.

use super::super::Root;
use super::super::tooltip::{Body, Side, Tip};
use crate::net::Request;
use crate::plugins::dearrow::{BrandingData, branding_url, parse_branding, youtube_video_id};
use crate::plugins::{self, State};
use dc_state::{Embed, Id};
use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, px,
};
use serde_json::Value;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

const ID: &str = "Dearrow";
const KEY_PREFIX: &str = "plugin-dearrow:";
const THUMB_PREFIX: &str = "dearrow-thumb:";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Cfg {
    hide_button: bool,
    replace_elements: i64,
    dearrow_by_default: bool,
}

#[derive(Default)]
struct Cache {
    fetched: HashMap<String, Option<BrandingData>>,
    in_flight: HashSet<String>,
    toggled: HashMap<(Id, usize), bool>,
}

thread_local! {
    static CACHE: RefCell<Cache> = RefCell::new(Cache::default());
}

fn read_in(state: &State) -> Option<Cfg> {
    if !state.is_on(ID) {
        return None;
    }
    let replace_elements = state.value(ID, "replaceElements").as_i64().unwrap_or(0);
    let hide_button = state.value(ID, "hideButton") == Value::Bool(true);
    let dearrow_by_default = state
        .value(ID, "dearrowByDefault")
        .as_bool()
        .unwrap_or(true);
    Some(Cfg {
        hide_button,
        replace_elements,
        dearrow_by_default,
    })
}

fn video_id_for_embed(embed: &Embed) -> Option<&str> {
    if embed.provider.as_deref() != Some("YouTube") {
        return None;
    }
    embed
        .video
        .as_ref()
        .and_then(|v| youtube_video_id(&v.url))
        .or_else(|| embed.url.as_deref().and_then(youtube_video_id))
}

fn effective_enabled(cfg: Cfg, message_id: Id, index: usize) -> bool {
    CACHE.with(|c| {
        c.borrow()
            .toggled
            .get(&(message_id, index))
            .copied()
            .unwrap_or(cfg.dearrow_by_default)
    })
}

impl Root {
    pub(in crate::ui) fn dearrow_ensure(
        &self,
        embed: &Embed,
        cx: &mut Context<Self>,
    ) -> Option<BrandingData> {
        let _cfg = plugins::with(read_in)?;
        let video_id = video_id_for_embed(embed)?.to_owned();
        let cached = CACHE.with(|c| c.borrow().fetched.get(&video_id).cloned());
        if let Some(res) = cached {
            return res;
        }
        let should_send = CACHE.with(|c| c.borrow_mut().in_flight.insert(video_id.clone()));
        if should_send {
            let _ = self.requests.send(Request::PluginService {
                key: format!("{KEY_PREFIX}{video_id}"),
                method: reqwest::Method::GET,
                url: branding_url(&video_id),
                bearer: None,
                body: crate::net::ServiceBody::None,
                exchange: false,
            });
            cx.defer(|_| {});
        }
        None
    }

    pub(in crate::ui) fn dearrow_fetched(
        &mut self,
        key: &str,
        body: &Value,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(video_id) = key.strip_prefix(KEY_PREFIX) else {
            return false;
        };
        let parsed = if body["ok"].as_bool() == Some(true) {
            parse_branding(video_id, &body["body"])
        } else {
            None
        };
        if let Some(ref data) = parsed
            && let Some(ref thumb_url) = data.thumbnail_url
        {
            self.request_image(format!("{THUMB_PREFIX}{video_id}"), thumb_url.clone());
        }
        CACHE.with(|c| {
            let mut st = c.borrow_mut();
            st.in_flight.remove(video_id);
            st.fetched.insert(video_id.to_owned(), parsed);
        });
        cx.notify();
        true
    }

    pub(in crate::ui) fn dearrow_title(
        &self,
        message_id: Id,
        index: usize,
        embed: &Embed,
        cx: &mut Context<Self>,
    ) -> Option<String> {
        let cfg = (!plugins::bypassed())
            .then(|| plugins::with(read_in))
            .flatten()?;
        if cfg.replace_elements == 2 {
            return None;
        }
        if !effective_enabled(cfg, message_id, index) {
            return None;
        }
        let data = self.dearrow_ensure(embed, cx)?;
        data.title
    }

    pub(in crate::ui) fn dearrow_thumbnail_key(
        &self,
        message_id: Id,
        index: usize,
        embed: &Embed,
        cx: &mut Context<Self>,
    ) -> Option<String> {
        let cfg = (!plugins::bypassed())
            .then(|| plugins::with(read_in))
            .flatten()?;
        if cfg.replace_elements == 1 {
            return None;
        }
        if !effective_enabled(cfg, message_id, index) {
            return None;
        }
        let data = self.dearrow_ensure(embed, cx)?;
        data.thumbnail_url?;
        let vid = video_id_for_embed(embed)?;
        Some(format!("{THUMB_PREFIX}{vid}"))
    }

    pub(in crate::ui) fn dearrow_toggle_chip(
        &self,
        message_id: Id,
        index: usize,
        embed: &Embed,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let cfg = (!plugins::bypassed())
            .then(|| plugins::with(read_in))
            .flatten()?;
        if cfg.hide_button {
            return None;
        }
        let data = self.dearrow_ensure(embed, cx)?;
        if data.title.is_none() && data.thumbnail_url.is_none() {
            return None;
        }
        let active = effective_enabled(cfg, message_id, index);
        let tip = if active {
            "This embed has been dearrowed, click to restore"
        } else {
            "Click to dearrow"
        };
        let btn = div()
            .id(SharedString::from(format!(
                "dearrow-btn-{message_id}-{index}"
            )))
            .ml(px(6.))
            .h(px(18.))
            .px(px(6.))
            .rounded(px(4.))
            .cursor_pointer()
            .flex()
            .items_center()
            .bg(super::super::color(if active {
                "--brand-500"
            } else {
                "--background-mod-subtle"
            }))
            .text_size(px(10.))
            .font_weight(FontWeight(700.))
            .text_color(super::super::color(if active {
                "--white"
            } else {
                "--text-muted"
            }))
            .child(if active { "DA" } else { "YT" })
            .on_click(cx.listener(move |_, _, _, cx| {
                CACHE.with(|c| {
                    let mut st = c.borrow_mut();
                    let cur = st
                        .toggled
                        .get(&(message_id, index))
                        .copied()
                        .unwrap_or(cfg.dearrow_by_default);
                    st.toggled.insert((message_id, index), !cur);
                });
                cx.notify();
            }));
        Some(
            self.with_tip(
                format!("dearrow-tip-{message_id}-{index}"),
                Tip::body(Body::Text(tip.into()), Side::Top),
                btn,
                cx,
            )
            .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_by_default_and_reads_settings() {
        let mut state = State::default();
        assert!(read_in(&state).is_none());
        state.set_enabled(ID, true);
        let cfg = read_in(&state).expect("enabled config");
        assert!(!cfg.hide_button);
        assert_eq!(cfg.replace_elements, 0);
        assert!(cfg.dearrow_by_default);
    }
}
