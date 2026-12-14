//! MusicRichPresence (`src/plugins/musicRichPresence/index.tsx`, GPL-3.0-or-later):
//! polls Last.fm or ListenBrainz for now-playing tracks, resolves assets, and updates local rich presence.

use super::super::Root;
use crate::net::Request;
use crate::plugins::State;
use crate::plugins::music_rich_presence::{
    APP_ID, LASTFM_LOGO_URL, LASTFM_PLACEHOLDER_URL, LISTENBRAINZ_LOGO_URL, MissingArt, NameFormat,
    NowPlaying, ScrobblerBackend, Settings, StatusDisplayType, build_activity_value, cover_art_url,
    extract_release_mbid_from_musicbrainz, lastfm_recent_tracks_url, listenbrainz_playing_now_url,
    musicbrainz_recording_url, parse_lastfm_now_playing, parse_listenbrainz_now_playing,
};
use gpui::Context;
use serde_json::Value;
use std::cell::RefCell;
use std::collections::HashMap;
use std::time::{Duration, Instant};

const ID: &str = "MusicRichPresence";
const TRACK_KEY: &str = "plugin-mrp-track:";
const MB_KEY: &str = "plugin-mrp-mb:";
const ASSETS_KEY: &str = "plugin-mrp-assets:";
const POLL_INTERVAL: Duration = Duration::from_secs(10);

#[derive(Default)]
struct MrpState {
    config: Option<(u64, Option<Settings>)>,
    last_poll: Option<Instant>,
    polling: bool,
    timer_running: bool,
    pending_track: Option<NowPlaying>,
    resolved_assets: HashMap<String, Option<String>>,
    assets_pending: bool,
    active_sent: bool,
}

thread_local! {
    static STATE: RefCell<MrpState> = RefCell::new(MrpState::default());
}

fn read_in(state: &State) -> Option<Settings> {
    if !state.is_on(ID) {
        return None;
    }
    let flag = |k: &str| state.value(ID, k) == Value::Bool(true);
    let key = |k: &str| state.value(ID, k);
    let str_or = |v: Value, d: &str| v.as_str().unwrap_or(d).to_owned();
    Some(Settings {
        backend: ScrobblerBackend::parse(&str_or(key("scrobblerBackend"), "lastfm")),
        instance_base_url: str_or(key("instanceBaseURL"), ""),
        instance_api_base_url: str_or(key("instanceAPIBaseUrl"), ""),
        api_key: str_or(key("apiKey"), ""),
        username: str_or(key("username"), ""),
        share_username: flag("shareUsername"),
        clickable_links: flag("clickableLinks"),
        hide_with_spotify: flag("hideWithSpotify"),
        hide_with_activity: flag("hideWithActivity"),
        status_name: str_or(key("statusName"), "some music"),
        status_display_type: StatusDisplayType::parse(&str_or(key("statusDisplayType"), "artist")),
        name_format: NameFormat::parse(&str_or(key("nameFormat"), "status-name")),
        use_listening_status: flag("useListeningStatus"),
        missing_art: MissingArt::parse(&str_or(key("missingArt"), "logo")),
        show_logo: flag("showLogo"),
        show_album_cover: flag("showAlbumCover"),
    })
}

fn current_cfg() -> Option<Settings> {
    if crate::plugins::bypassed() {
        return None;
    }
    let rev = crate::plugins::revision();
    STATE.with(|c| {
        let mut st = c.borrow_mut();
        if let Some((r, cached)) = &st.config
            && *r == rev
        {
            return cached.clone();
        }
        let fresh = crate::plugins::with(read_in);
        st.config = Some((rev, fresh.clone()));
        fresh
    })
}

fn logo_url(cfg: &Settings) -> &'static str {
    match cfg.backend {
        ScrobblerBackend::LastFm => LASTFM_LOGO_URL,
        ScrobblerBackend::ListenBrainz | ScrobblerBackend::ListenBrainzCompatible => {
            LISTENBRAINZ_LOGO_URL
        }
    }
}

impl Root {
    pub(in crate::ui) fn music_rich_presence_frame(&mut self, cx: &mut Context<Self>) {
        if self.stores.current_user.is_none() || crate::inert::on() {
            return;
        }
        let Some(cfg) = current_cfg() else {
            let was_active = STATE.with(|c| {
                let mut st = c.borrow_mut();
                st.pending_track = None;
                let was = st.active_sent;
                st.active_sent = false;
                was
            });
            if was_active {
                self.set_music_plugin_activity(None);
            }
            return;
        };
        if cfg.username.trim().is_empty() {
            let was_active = STATE.with(|c| {
                let mut st = c.borrow_mut();
                st.pending_track = None;
                let was = st.active_sent;
                st.active_sent = false;
                was
            });
            if was_active {
                self.set_music_plugin_activity(None);
            }
            return;
        }
        let suppressed_spotify = cfg.hide_with_spotify && self.stores.spotify.player().is_some();
        let suppressed_activity = cfg.hide_with_activity
            && (self
                .detect
                .local
                .application_activities()
                .keys()
                .any(|&sock| sock != u64::MAX - 1)
                || self.detect.store.activity().is_some());
        if suppressed_spotify || suppressed_activity {
            let was_active = STATE.with(|c| {
                let mut st = c.borrow_mut();
                let was = st.active_sent;
                st.active_sent = false;
                was
            });
            if was_active {
                self.set_music_plugin_activity(None);
            }
            return;
        }

        crate::plugins::note(ID);
        let should_poll = STATE.with(|c| {
            let st = c.borrow();
            !st.polling && st.last_poll.is_none_or(|t| t.elapsed() >= POLL_INTERVAL)
        });
        if should_poll {
            self.music_rich_presence_poll_now(&cfg);
        }

        let need_timer = STATE.with(|c| {
            let mut st = c.borrow_mut();
            if !st.timer_running {
                st.timer_running = true;
                true
            } else {
                false
            }
        });
        if need_timer {
            let root = cx.weak_entity();
            cx.spawn(async move |_, cx| {
                loop {
                    cx.background_executor().timer(POLL_INTERVAL).await;
                    let keep = root
                        .update(cx, |this, cx| {
                            let active =
                                current_cfg().is_some_and(|c| !c.username.trim().is_empty());
                            if !active {
                                STATE.with(|c| c.borrow_mut().timer_running = false);
                                return false;
                            }
                            this.music_rich_presence_frame(cx);
                            true
                        })
                        .unwrap_or(false);
                    if !keep {
                        break;
                    }
                }
            })
            .detach();
        }
    }

    fn music_rich_presence_poll_now(&self, cfg: &Settings) {
        STATE.with(|c| {
            let mut st = c.borrow_mut();
            st.polling = true;
            st.last_poll = Some(Instant::now());
        });
        let url = match cfg.backend {
            ScrobblerBackend::LastFm => lastfm_recent_tracks_url(&cfg.api_key, &cfg.username),
            ScrobblerBackend::ListenBrainz | ScrobblerBackend::ListenBrainzCompatible => {
                listenbrainz_playing_now_url(cfg)
            }
        };
        let _ = self.requests.send(Request::FetchPublicJson {
            key: format!("{TRACK_KEY}{}", cfg.username.trim()),
            url,
        });
    }

    pub(in crate::ui) fn music_rich_presence_fetched(
        &mut self,
        key: &str,
        body: &Value,
        cx: &mut Context<Self>,
    ) -> bool {
        if key.starts_with(TRACK_KEY) {
            STATE.with(|c| c.borrow_mut().polling = false);
            let Some(cfg) = current_cfg() else {
                return true;
            };
            let track = match cfg.backend {
                ScrobblerBackend::LastFm => parse_lastfm_now_playing(body),
                ScrobblerBackend::ListenBrainz | ScrobblerBackend::ListenBrainzCompatible => {
                    parse_listenbrainz_now_playing(body)
                }
            };
            let Some(track) = track else {
                STATE.with(|c| {
                    let mut st = c.borrow_mut();
                    st.pending_track = None;
                    st.active_sent = false;
                });
                self.set_music_plugin_activity(None);
                cx.notify();
                return true;
            };
            if cfg.show_album_cover
                && track.image_url.is_none()
                && let Some(rec_mbid) = track.recording_mbid.as_deref()
            {
                STATE.with(|c| c.borrow_mut().pending_track = Some(track.clone()));
                let _ = self.requests.send(Request::FetchPublicJson {
                    key: format!("{MB_KEY}{rec_mbid}"),
                    url: musicbrainz_recording_url(rec_mbid),
                });
                return true;
            }
            self.apply_music_track(&cfg, track, cx);
            return true;
        }

        if key.starts_with(MB_KEY) {
            let Some(cfg) = current_cfg() else {
                return true;
            };
            let Some(mut track) = STATE.with(|c| c.borrow().pending_track.clone()) else {
                return true;
            };
            if let Some(rel) = extract_release_mbid_from_musicbrainz(body) {
                track.release_mbid = Some(rel.clone());
                track.image_url = Some(cover_art_url(&rel));
            }
            self.apply_music_track(&cfg, track, cx);
            return true;
        }

        if key.starts_with(ASSETS_KEY) {
            STATE.with(|c| {
                let mut st = c.borrow_mut();
                st.assets_pending = false;
                if let Some(map) = body.as_object() {
                    for (k, v) in map {
                        st.resolved_assets
                            .insert(k.clone(), v.as_str().map(str::to_owned));
                    }
                }
            });
            if let (Some(cfg), Some(track)) = (
                current_cfg(),
                STATE.with(|c| c.borrow().pending_track.clone()),
            ) {
                self.commit_music_activity(&cfg, &track, cx);
            }
            return true;
        }
        false
    }

    fn apply_music_track(&mut self, cfg: &Settings, track: NowPlaying, cx: &mut Context<Self>) {
        STATE.with(|c| c.borrow_mut().pending_track = Some(track.clone()));
        let mut needed = Vec::new();
        let logo = logo_url(cfg);
        if cfg.show_logo {
            needed.push(logo.to_owned());
        }
        if cfg.show_album_cover {
            let large_url = track.image_url.as_deref().unwrap_or(match cfg.missing_art {
                MissingArt::Logo => logo,
                MissingArt::Placeholder => LASTFM_PLACEHOLDER_URL,
            });
            needed.push(large_url.to_owned());
        }
        let uncached: Vec<String> = STATE.with(|c| {
            let st = c.borrow();
            needed
                .into_iter()
                .filter(|u| !st.resolved_assets.contains_key(u))
                .collect()
        });
        if !uncached.is_empty() {
            let can_ask = STATE.with(|c| {
                let mut st = c.borrow_mut();
                if st.assets_pending {
                    false
                } else {
                    st.assets_pending = true;
                    true
                }
            });
            if can_ask {
                let _ = self.requests.send(Request::PluginRpcAssets {
                    key: format!("{ASSETS_KEY}{}", track.song),
                    app_id: APP_ID.to_owned(),
                    keys: uncached,
                });
            }
            return;
        }
        self.commit_music_activity(cfg, &track, cx);
    }

    fn commit_music_activity(
        &mut self,
        cfg: &Settings,
        track: &NowPlaying,
        cx: &mut Context<Self>,
    ) {
        let logo = logo_url(cfg);
        let large_url = if cfg.show_album_cover {
            Some(track.image_url.as_deref().unwrap_or(match cfg.missing_art {
                MissingArt::Logo => logo,
                MissingArt::Placeholder => LASTFM_PLACEHOLDER_URL,
            }))
        } else {
            None
        };
        let (large_asset, small_asset) = STATE.with(|c| {
            let st = c.borrow();
            let large = large_url.and_then(|u| st.resolved_assets.get(u).and_then(|v| v.clone()));
            let small = if cfg.show_logo {
                st.resolved_assets.get(logo).and_then(|v| v.clone())
            } else {
                None
            };
            (large, small)
        });
        let val = build_activity_value(cfg, track, large_asset.as_deref(), small_asset.as_deref());
        STATE.with(|c| c.borrow_mut().active_sent = true);
        self.set_music_plugin_activity(Some(val));
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_state_returns_none_and_reads_all_sixteen_settings() {
        assert!(read_in(&State::default()).is_none());
        let mut s = State::default();
        s.set_enabled(ID, true);
        let cfg = read_in(&s).unwrap();
        assert_eq!(cfg.backend, ScrobblerBackend::LastFm);
        assert!(cfg.clickable_links);
        assert!(cfg.hide_with_spotify);
        assert!(!cfg.hide_with_activity);
        assert_eq!(cfg.status_name, "some music");
    }
}
