//! RichPresence hub UI hooks: background service polling, response parsing, slot publishing,
//! and multi-service status card (Equicord `src/equicordplugins/richPresence`, GPL-3.0-or-later).

use super::super::{Root, color};
use super::action_chip;
use crate::net::Request;
use crate::plugins::State;
use crate::plugins::rich_presence::{
    ID, normalized_base_url, parse_abs_activity, parse_gensokyo_activity, parse_jellyfin_activity,
    parse_navidrome_activity, parse_plex_activity, parse_statsfm_activity, parse_tosu_activity,
    percent_encode, set_status, status_snapshot, subsonic_now_playing_url,
};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, Context, FontWeight, IntoElement, ParentElement, StatefulInteractiveElement,
    Styled, div, px,
};
use serde_json::Value;
use std::cell::Cell;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const KEY_ABS: &str = "rp-hub:abs";
const KEY_TOSU: &str = "rp-hub:tosu";
const KEY_SFM: &str = "rp-hub:sfm";
const KEY_JF: &str = "rp-hub:jf";
const KEY_GR: &str = "rp-hub:gr";
const KEY_ND: &str = "rp-hub:nd";
const KEY_PX: &str = "rp-hub:px";

thread_local! {
    static POLL_ACTIVE: Cell<bool> = const { Cell::new(false) };
    static TAB_IDX: Cell<usize> = const { Cell::new(0) };
}

fn on() -> bool {
    !crate::plugins::bypassed()
        && crate::plugins::with(|state| state.is_on(ID) && bool_of(state, "enabled"))
}

fn bool_of(state: &State, key: &str) -> bool {
    state.value(ID, key) == Value::Bool(true)
}

fn text_of(state: &State, key: &str) -> String {
    state.value(ID, key).as_str().unwrap_or("").to_owned()
}

fn num_of(state: &State, key: &str) -> f64 {
    state.value(ID, key).as_f64().unwrap_or(10.0)
}

fn snapshot_options(state: &State) -> Value {
    let pairs: [(&str, Value); 59] = [
        ("enabled", Value::from(bool_of(state, "enabled"))),
        ("abs_enabled", Value::from(bool_of(state, "abs_enabled"))),
        ("tosu_enabled", Value::from(bool_of(state, "tosu_enabled"))),
        ("sfm_enabled", Value::from(bool_of(state, "sfm_enabled"))),
        ("jf_enabled", Value::from(bool_of(state, "jf_enabled"))),
        ("gr_enabled", Value::from(bool_of(state, "gr_enabled"))),
        ("nd_enabled", Value::from(bool_of(state, "nd_enabled"))),
        ("px_enabled", Value::from(bool_of(state, "px_enabled"))),
        (
            "abs_serverUrl",
            Value::from(text_of(state, "abs_serverUrl")),
        ),
        ("abs_username", Value::from(text_of(state, "abs_username"))),
        ("abs_password", Value::from(text_of(state, "abs_password"))),
        ("sfm_username", Value::from(text_of(state, "sfm_username"))),
        (
            "sfm_shareUsername",
            Value::from(bool_of(state, "sfm_shareUsername")),
        ),
        (
            "sfm_shareSong",
            Value::from(bool_of(state, "sfm_shareSong")),
        ),
        (
            "sfm_hideWithSpotify",
            Value::from(bool_of(state, "sfm_hideWithSpotify")),
        ),
        (
            "sfm_hideWithExternalRPC",
            Value::from(bool_of(state, "sfm_hideWithExternalRPC")),
        ),
        (
            "sfm_statusName",
            Value::from(text_of(state, "sfm_statusName")),
        ),
        (
            "sfm_nameFormat",
            Value::from(text_of(state, "sfm_nameFormat")),
        ),
        (
            "sfm_useListeningStatus",
            Value::from(bool_of(state, "sfm_useListeningStatus")),
        ),
        (
            "sfm_missingArt",
            Value::from(text_of(state, "sfm_missingArt")),
        ),
        ("sfm_showLogo", Value::from(bool_of(state, "sfm_showLogo"))),
        (
            "sfm_alwaysHideArt",
            Value::from(bool_of(state, "sfm_alwaysHideArt")),
        ),
        (
            "tosu_serverUrl",
            Value::from(text_of(state, "tosu_serverUrl")),
        ),
        (
            "tosu_privacyMode",
            Value::from(bool_of(state, "tosu_privacyMode")),
        ),
        ("jf_serverUrl", Value::from(text_of(state, "jf_serverUrl"))),
        ("jf_apiKey", Value::from(text_of(state, "jf_apiKey"))),
        ("jf_userId", Value::from(text_of(state, "jf_userId"))),
        (
            "jf_nameDisplay",
            Value::from(text_of(state, "jf_nameDisplay")),
        ),
        (
            "jf_customName",
            Value::from(text_of(state, "jf_customName")),
        ),
        ("jf_coverType", Value::from(text_of(state, "jf_coverType"))),
        (
            "jf_episodeFormat",
            Value::from(text_of(state, "jf_episodeFormat")),
        ),
        (
            "jf_showEpisodeName",
            Value::from(bool_of(state, "jf_showEpisodeName")),
        ),
        (
            "jf_overrideType",
            Value::from(text_of(state, "jf_overrideType")),
        ),
        (
            "jf_showPausedState",
            Value::from(bool_of(state, "jf_showPausedState")),
        ),
        (
            "jf_privacyMode",
            Value::from(bool_of(state, "jf_privacyMode")),
        ),
        ("px_serverUrl", Value::from(text_of(state, "px_serverUrl"))),
        ("px_token", Value::from(text_of(state, "px_token"))),
        ("px_username", Value::from(text_of(state, "px_username"))),
        (
            "px_showEpisodeName",
            Value::from(bool_of(state, "px_showEpisodeName")),
        ),
        ("px_showCover", Value::from(bool_of(state, "px_showCover"))),
        (
            "px_showPausedState",
            Value::from(bool_of(state, "px_showPausedState")),
        ),
        (
            "px_privacyMode",
            Value::from(bool_of(state, "px_privacyMode")),
        ),
        (
            "gr_refreshInterval",
            Value::from(num_of(state, "gr_refreshInterval")),
        ),
        ("nd_serverUrl", Value::from(text_of(state, "nd_serverUrl"))),
        ("nd_username", Value::from(text_of(state, "nd_username"))),
        ("nd_password", Value::from(text_of(state, "nd_password"))),
        ("nd_clientId", Value::from(text_of(state, "nd_clientId"))),
        (
            "nd_showSmallImage",
            Value::from(bool_of(state, "nd_showSmallImage")),
        ),
        ("nd_showAlbum", Value::from(bool_of(state, "nd_showAlbum"))),
        (
            "nd_albumArtMode",
            Value::from(text_of(state, "nd_albumArtMode")),
        ),
        (
            "nd_lastfmApiKey",
            Value::from(text_of(state, "nd_lastfmApiKey")),
        ),
        (
            "nd_refreshInterval",
            Value::from(num_of(state, "nd_refreshInterval")),
        ),
        ("nd_activityType", state.value(ID, "nd_activityType")),
        (
            "nd_nameString",
            Value::from(text_of(state, "nd_nameString")),
        ),
        (
            "nd_detailsString",
            Value::from(text_of(state, "nd_detailsString")),
        ),
        (
            "nd_stateString",
            Value::from(text_of(state, "nd_stateString")),
        ),
        (
            "nd_largeTextString",
            Value::from(text_of(state, "nd_largeTextString")),
        ),
        (
            "nd_statusDisplayType",
            Value::from(text_of(state, "nd_statusDisplayType")),
        ),
        (
            "nd_hideOnPause",
            Value::from(bool_of(state, "nd_hideOnPause")),
        ),
    ];
    Value::Object(pairs.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

impl Root {
    pub(in crate::ui) fn rich_presence_ensure_poller(&mut self, cx: &mut Context<Self>) {
        if !on() {
            if POLL_ACTIVE.with(|c| c.get()) {
                POLL_ACTIVE.with(|c| c.set(false));
                self.set_rich_presence_hub_activity(None);
                set_status(None, "Disabled", None);
            }
            return;
        }
        if POLL_ACTIVE.with(|c| c.get()) {
            return;
        }
        POLL_ACTIVE.with(|c| c.set(true));
        self.rich_presence_poll_now(cx);
        cx.spawn(async move |this, cx| {
            loop {
                let secs = crate::plugins::with(|state| {
                    let g = num_of(state, "gr_refreshInterval");
                    let n = num_of(state, "nd_refreshInterval");
                    g.min(n).clamp(5.0, 60.0) as u64
                });
                cx.background_executor()
                    .timer(Duration::from_secs(secs))
                    .await;
                let keep_going = this.update(cx, |root, cx| {
                    if !on() {
                        POLL_ACTIVE.with(|c| c.set(false));
                        root.set_rich_presence_hub_activity(None);
                        return false;
                    }
                    root.rich_presence_poll_now(cx);
                    true
                });
                if !matches!(keep_going, Ok(true)) {
                    POLL_ACTIVE.with(|c| c.set(false));
                    break;
                }
            }
        })
        .detach();
    }

    pub(in crate::ui) fn rich_presence_poll_now(&mut self, cx: &mut Context<Self>) {
        if !on() {
            self.set_rich_presence_hub_activity(None);
            return;
        }
        let opts = crate::plugins::with(snapshot_options);
        let mut dispatched = false;

        if opts["abs_enabled"].as_bool() == Some(true)
            && let Some(base) = normalized_base_url(opts["abs_serverUrl"].as_str().unwrap_or(""))
        {
            let token = opts["abs_password"]
                .as_str()
                .unwrap_or("")
                .trim()
                .to_owned();
            let headers = if token.is_empty() {
                Vec::new()
            } else {
                vec![("Authorization".to_owned(), format!("Bearer {token}"))]
            };
            let _ = self.requests.send(Request::PluginRichPresenceHttp {
                key: KEY_ABS.to_owned(),
                url: format!("{base}/api/me/listening-sessions?itemsPerPage=1"),
                headers,
            });
            dispatched = true;
        }

        if opts["tosu_enabled"].as_bool() == Some(true) {
            let url = opts["tosu_serverUrl"].as_str().unwrap_or("").to_owned();
            let _ = self.requests.send(Request::PluginTosuOnce {
                key: KEY_TOSU.to_owned(),
                url,
            });
            dispatched = true;
        }

        if opts["sfm_enabled"].as_bool() == Some(true) {
            let user = opts["sfm_username"].as_str().unwrap_or("").trim();
            if !user.is_empty() {
                let _ = self.requests.send(Request::PluginRichPresenceHttp {
                    key: KEY_SFM.to_owned(),
                    url: format!(
                        "https://api.stats.fm/api/v1/users/{}/streams/current",
                        percent_encode(user)
                    ),
                    headers: Vec::new(),
                });
                dispatched = true;
            }
        }

        if opts["jf_enabled"].as_bool() == Some(true)
            && let Some(base) = normalized_base_url(opts["jf_serverUrl"].as_str().unwrap_or(""))
        {
            let api_key = opts["jf_apiKey"].as_str().unwrap_or("").trim().to_owned();
            let headers = if api_key.is_empty() {
                Vec::new()
            } else {
                vec![("X-Emby-Token".to_owned(), api_key)]
            };
            let _ = self.requests.send(Request::PluginRichPresenceHttp {
                key: KEY_JF.to_owned(),
                url: format!("{base}/Sessions"),
                headers,
            });
            dispatched = true;
        }

        if opts["px_enabled"].as_bool() == Some(true)
            && let Some(base) = normalized_base_url(opts["px_serverUrl"].as_str().unwrap_or(""))
        {
            let token = opts["px_token"].as_str().unwrap_or("").trim().to_owned();
            let headers = if token.is_empty() {
                Vec::new()
            } else {
                vec![("X-Plex-Token".to_owned(), token)]
            };
            let _ = self.requests.send(Request::PluginRichPresenceHttp {
                key: KEY_PX.to_owned(),
                url: format!("{base}/status/sessions"),
                headers,
            });
            dispatched = true;
        }

        if opts["gr_enabled"].as_bool() == Some(true) {
            let _ = self.requests.send(Request::PluginRichPresenceHttp {
                key: KEY_GR.to_owned(),
                url: "https://gensokyoradio.net/api/station/playing/".to_owned(),
                headers: Vec::new(),
            });
            dispatched = true;
        }

        if opts["nd_enabled"].as_bool() == Some(true) {
            let url = opts["nd_serverUrl"].as_str().unwrap_or("");
            let user = opts["nd_username"].as_str().unwrap_or("");
            let pass = opts["nd_password"].as_str().unwrap_or("");
            if let Some(full) = subsonic_now_playing_url(url, user, pass, "gvc7f2") {
                let _ = self.requests.send(Request::PluginRichPresenceHttp {
                    key: KEY_ND.to_owned(),
                    url: full,
                    headers: Vec::new(),
                });
                dispatched = true;
            }
        }

        if !dispatched {
            set_status(None, "No RichPresence service enabled", None);
            self.set_rich_presence_hub_activity(None);
        }
        cx.notify();
    }

    pub(in crate::ui) fn rich_presence_fetched(
        &mut self,
        key: &str,
        body: &Value,
        cx: &mut Context<Self>,
    ) -> bool {
        if !matches!(
            key,
            KEY_ABS | KEY_TOSU | KEY_SFM | KEY_JF | KEY_GR | KEY_ND | KEY_PX
        ) {
            return false;
        }
        if !on() {
            return true;
        }
        if body["ok"].as_bool() != Some(true) {
            let err = body["error"]
                .as_str()
                .unwrap_or("RichPresence endpoint error")
                .to_owned();
            set_status(Some(key), "Idle", Some(err));
            return true;
        }

        let opts = crate::plugins::with(snapshot_options);
        let data = &body["data"];
        let now = now_ms();
        let activity = match key {
            KEY_ABS => parse_abs_activity(data, opts["abs_serverUrl"].as_str().unwrap_or(""), now),
            KEY_TOSU => {
                parse_tosu_activity(data, opts["tosu_privacyMode"].as_bool().unwrap_or(false))
            }
            KEY_SFM => {
                let hide_ext = opts["sfm_hideWithExternalRPC"].as_bool().unwrap_or(false)
                    && self
                        .detect
                        .local
                        .rpc_activities()
                        .into_iter()
                        .any(|a| a["application_id"].as_str() != Some("1053240423712698388"));
                let hide_spotify = opts["sfm_hideWithSpotify"].as_bool().unwrap_or(false)
                    && self
                        .stores
                        .current_user
                        .as_ref()
                        .and_then(|u| self.stores.presence.get(u.id, None))
                        .is_some_and(|p| {
                            p.activities.iter().any(|a| {
                                a["name"]
                                    .as_str()
                                    .is_some_and(|n| n.eq_ignore_ascii_case("Spotify"))
                            })
                        });
                if hide_ext || hide_spotify {
                    None
                } else {
                    parse_statsfm_activity(
                        data,
                        opts["sfm_username"].as_str().unwrap_or(""),
                        &opts,
                        now,
                    )
                }
            }
            KEY_JF => parse_jellyfin_activity(
                data,
                opts["jf_serverUrl"].as_str().unwrap_or(""),
                &opts,
                now,
            ),
            KEY_PX => parse_plex_activity(
                data,
                opts["px_serverUrl"].as_str().unwrap_or(""),
                &opts,
                now,
            ),
            KEY_GR => parse_gensokyo_activity(data, now),
            KEY_ND => parse_navidrome_activity(
                data,
                opts["nd_username"].as_str().unwrap_or(""),
                opts["nd_password"].as_str().unwrap_or(""),
                opts["nd_serverUrl"].as_str().unwrap_or(""),
                "gvc7f2",
                &opts,
                now,
            ),
            _ => None,
        };

        if let Some(act) = activity {
            let summary = format!(
                "{} — {}",
                act["name"].as_str().unwrap_or("Activity"),
                act["details"].as_str().unwrap_or("")
            );
            set_status(Some(key), summary, None);
            self.set_rich_presence_hub_activity(Some(act));
        } else {
            self.set_rich_presence_hub_activity(None);
        }
        cx.notify();
        true
    }

    pub(in crate::ui) fn rich_presence_settings(&self, cx: &mut Context<Self>) -> AnyElement {
        let status = status_snapshot();
        let tab = TAB_IDX.with(|c| c.get());
        let services = [
            ("AudioBookShelf", "abs_enabled"),
            ("tosu", "tosu_enabled"),
            ("Stats.fm", "sfm_enabled"),
            ("Jellyfin", "jf_enabled"),
            ("Plex", "px_enabled"),
            ("Navidrome", "nd_enabled"),
            ("Gensokyo", "gr_enabled"),
        ];

        let mut tabs = div().flex().flex_wrap().gap(px(6.));
        for (idx, (label, key)) in services.iter().enumerate() {
            let active = crate::plugins::with(|s| s.value(ID, key) == Value::Bool(true));
            let text = if active {
                format!("{label} *")
            } else {
                (*label).to_owned()
            };
            tabs = tabs.child(
                action_chip(format!("rp-tab-{idx}"), text, tab == idx, false).on_click(
                    cx.listener(move |_, _, _, cx| {
                        TAB_IDX.with(|c| c.set(idx));
                        cx.notify();
                    }),
                ),
            );
        }

        let hint = match tab {
            0 => "Configure abs_enabled, abs_serverUrl, abs_username, and abs_password below.",
            1 => {
                "Enable tosu_enabled while osu! + tosu runs locally (default ws://127.0.0.1:24050/ws)."
            }
            2 => "Configure sfm_enabled and sfm_username (Stats.fm profile username) below.",
            3 => "Configure jf_enabled, jf_serverUrl, jf_apiKey, and jf_userId below.",
            4 => "Configure px_enabled, px_serverUrl, px_token, and px_username below.",
            5 => "Configure nd_enabled, nd_serverUrl, nd_username, and nd_password below.",
            _ => "Enable gr_enabled to display the live Gensokyo Radio Touhou broadcast.",
        };

        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .p(px(12.))
            .rounded(px(8.))
            .bg(color("--background-base-lowest"))
            .border_1()
            .border_color(color("--border-subtle"))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .font_weight(FontWeight(600.))
                                    .text_color(color("--text-strong"))
                                    .child(if status.summary.is_empty() {
                                        "RichPresence Hub Ready".to_owned()
                                    } else {
                                        format!("Status: {}", status.summary)
                                    }),
                            )
                            .when_some(status.last_error, |col, err| {
                                col.child(
                                    div()
                                        .text_size(px(11.))
                                        .text_color(color("--status-danger"))
                                        .child(err),
                                )
                            }),
                    )
                    .child(
                        action_chip("rp-refresh-now", "Poll Now", false, false).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.rich_presence_poll_now(cx);
                            }),
                        ),
                    ),
            )
            .child(tabs)
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(color("--text-muted"))
                    .child(hint),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_state_disables_rich_presence_hub() {
        assert!(!on());
    }
}
