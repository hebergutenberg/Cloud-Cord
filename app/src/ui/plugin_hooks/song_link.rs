//! SongLink (`src/equicordplugins/songLink.desktop`, GPL-3.0-or-later):
//! looks up music URLs in chat via `api.song.link` and renders platform chips below the message.

use super::super::Root;
use super::super::color;
use super::super::tooltip::{Body, Side, Tip};
use crate::net::{Request, ServiceBody};
use crate::plugins::song_link::{
    PROVIDERS, SongLinkResult, extract_music_urls, lookup_url, parse_songlink_response,
};
use crate::plugins::{self, State};
use dc_state::Message;
use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::*, px,
};
use serde_json::Value;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

const ID: &str = "SongLink";
const KEY_PREFIX: &str = "plugin-songlink:";

#[derive(Clone, Debug)]
struct ServicePref {
    enabled: bool,
    open_in_native: bool,
}

#[derive(Clone, Debug)]
struct Cfg {
    country: String,
    include_metadata: bool,
    prefs: HashMap<String, ServicePref>,
}

#[derive(Default)]
struct Cache {
    results: HashMap<String, Option<SongLinkResult>>,
    in_flight: HashSet<String>,
}

thread_local! {
    static CACHE: RefCell<Cache> = RefCell::new(Cache::default());
}

fn read_in(state: &State) -> Option<Cfg> {
    if !state.is_on(ID) {
        return None;
    }
    let country = state
        .value(ID, "userCountry")
        .as_str()
        .unwrap_or("US")
        .to_owned();
    let include_metadata = state.value(ID, "includeMetadata").as_bool().unwrap_or(true);
    let mut prefs = HashMap::new();
    if let Some(arr) = state.value(ID, "servicesSettings").as_array() {
        for item in arr {
            if let Some(svc) = item["service"].as_str() {
                prefs.insert(
                    svc.to_owned(),
                    ServicePref {
                        enabled: item["enabled"].as_bool().unwrap_or(true),
                        open_in_native: item["openInNative"].as_bool().unwrap_or(false),
                    },
                );
            }
        }
    }
    Some(Cfg {
        country,
        include_metadata,
        prefs,
    })
}

impl Root {
    pub(in crate::ui) fn song_link_fetched(
        &mut self,
        key: &str,
        body: &Value,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(url) = key.strip_prefix(KEY_PREFIX) else {
            return false;
        };
        let parsed = if body["ok"].as_bool() == Some(true) {
            parse_songlink_response(&body["body"])
        } else {
            None
        };
        CACHE.with(|c| {
            let mut st = c.borrow_mut();
            st.in_flight.remove(url);
            st.results.insert(url.to_owned(), parsed);
        });
        cx.notify();
        true
    }

    pub(in crate::ui) fn song_link_accessory(
        &self,
        message: &Message,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if plugins::bypassed() {
            return None;
        }
        let cfg = plugins::with(read_in)?;
        let urls = extract_music_urls(&message.content);
        if urls.is_empty() {
            return None;
        }
        let mut cards = Vec::new();
        let mut seen_tracks: HashSet<(Option<String>, Option<String>)> = HashSet::new();

        for (idx, track_url) in urls.into_iter().take(2).enumerate() {
            let cached = CACHE.with(|c| c.borrow().results.get(&track_url).cloned());
            let Some(maybe_res) = cached else {
                let send = CACHE.with(|c| c.borrow_mut().in_flight.insert(track_url.clone()));
                if send {
                    let api = lookup_url(&track_url, &cfg.country);
                    let _ = self.requests.send(Request::PluginService {
                        key: format!("{KEY_PREFIX}{track_url}"),
                        method: reqwest::Method::GET,
                        url: api,
                        bearer: None,
                        body: ServiceBody::None,
                        exchange: false,
                    });
                }
                continue;
            };
            let Some(res) = maybe_res else {
                continue;
            };
            let track_key = (res.title.clone(), res.artist.clone());
            if res.title.is_some() && !seen_tracks.insert(track_key) {
                continue;
            }
            let visible_links: Vec<_> = res
                .links
                .iter()
                .filter(|link| cfg.prefs.get(&link.key).is_none_or(|p| p.enabled))
                .collect();
            if visible_links.is_empty() {
                continue;
            }
            let meta = if cfg.include_metadata {
                match (&res.title, &res.artist) {
                    (Some(t), Some(a)) => Some(format!("{t} — {a}")),
                    (Some(t), None) => Some(t.clone()),
                    _ => None,
                }
            } else {
                None
            };
            let msg_id = message.id;
            cards.push(
                div()
                    .id(SharedString::from(format!("songlink-card-{msg_id}-{idx}")))
                    .mt(px(4.))
                    .p(px(8.))
                    .max_w(px(500.))
                    .rounded(px(8.))
                    .bg(color("--background-surface-higher"))
                    .border_1()
                    .border_color(color("--border-subtle"))
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .when_some(meta, |d, line| {
                        d.child(
                            div()
                                .text_size(px(12.))
                                .font_weight(FontWeight(600.))
                                .text_color(color("--text-strong"))
                                .truncate()
                                .child(line),
                        )
                    })
                    .child(div().flex().flex_wrap().gap(px(6.)).children(
                        visible_links.into_iter().enumerate().map(|(l_idx, link)| {
                            let open_native =
                                cfg.prefs.get(&link.key).is_some_and(|p| p.open_in_native);
                            let target = if open_native {
                                link.native_uri.clone().unwrap_or_else(|| link.url.clone())
                            } else {
                                link.url.clone()
                            };
                            let label = link.name;
                            let pill = div()
                                .id(SharedString::from(format!(
                                    "songlink-btn-{msg_id}-{idx}-{l_idx}"
                                )))
                                .h(px(24.))
                                .px(px(8.))
                                .rounded(px(6.))
                                .bg(color("--control-secondary-background-default"))
                                .hover(|s| s.bg(color("--control-secondary-background-hover")))
                                .border_1()
                                .border_color(color("--control-secondary-border-default"))
                                .cursor_pointer()
                                .flex()
                                .items_center()
                                .text_size(px(12.))
                                .font_weight(FontWeight(500.))
                                .text_color(color("--text-strong"))
                                .child(label)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.follow_link(&target, label, cx);
                                }));
                            self.with_tip(
                                format!("songlink-tip-{msg_id}-{idx}-{l_idx}"),
                                Tip::body(Body::Text(link.url.clone().into()), Side::Top),
                                pill,
                                cx,
                            )
                        }),
                    )),
            );
        }
        if cards.is_empty() {
            return None;
        }
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .children(cards)
                .into_any_element(),
        )
    }

    pub(in crate::ui) fn song_link_settings(&self, _cx: &mut Context<Self>) -> AnyElement {
        div()
            .text_size(px(12.))
            .text_color(color("--text-muted"))
            .child(format!(
                "Configured platforms available: {} (configure individual entries in the Services list above).",
                PROVIDERS.len()
            ))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_by_default_and_reads_all_settings() {
        let mut state = State::default();
        assert!(read_in(&state).is_none());
        state.set_enabled(ID, true);
        let cfg = read_in(&state).expect("enabled");
        assert_eq!(cfg.country, "US");
        assert!(cfg.include_metadata);
        assert!(!cfg.prefs.is_empty());
    }
}
