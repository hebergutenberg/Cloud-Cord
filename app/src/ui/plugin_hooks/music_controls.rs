//! MusicControls UI hooks (`Equicord/src/equicordplugins/musicControls`):
//! renders the Spotify and Tidal player & synced lyrics bars above the account panel in `user_panel`,
//! manages Tidal WebSocket subscription, lyrics fetching/translation, and plugin card actions.

use super::super::{Root, color};
use super::action_chip;
use crate::net::Request;
use crate::plugins::music_controls::{
    SyncedLyric, TidalSnapshot, active_lyric_index, clear_lyrics_cache, format_duration_ms,
    get_cached_lyrics, lyrics_cache_count, next_spotify_repeat, parse_tidal_update,
    should_restart_on_previous, spotify_open_url, store_cached_lyrics, store_translated_lyrics,
};
use crate::spotify::{Command, Operation};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, img, px,
};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

pub(crate) const ID: &str = "MusicControls";
const LYRICS_PREFIX: &str = "music-controls:lyrics:";
const TIDAL_KEY: &str = "music-controls:tidal";
const TIDAL_DISCONNECTED_KEY: &str = "music-controls:tidal-disconnected";

type LyricsInFlightMap = RefCell<HashMap<String, (String, String, Option<String>)>>;

thread_local! {
    static TIDAL_STATE: RefCell<TidalSnapshot> = RefCell::new(TidalSnapshot::default());
    static LYRICS_IN_FLIGHT: LyricsInFlightMap = RefCell::new(HashMap::new());
    static FAILED_LYRICS: RefCell<HashSet<String>> = RefCell::new(HashSet::new());
    static STATUS_NOTE: RefCell<Option<String>> = const { RefCell::new(None) };
    static TIDAL_TICK_MS: RefCell<Option<(String, i64)>> = const { RefCell::new(None) };
    static LAST_LYRICS_LANG: RefCell<Option<String>> = const { RefCell::new(None) };
}

pub(in crate::ui) fn on() -> bool {
    !crate::plugins::bypassed() && crate::plugins::with(|s| s.is_on(ID))
}

fn flag(key: &str) -> bool {
    on() && crate::plugins::with(|s| s.value(ID, key) == Value::Bool(true))
}

fn text(key: &str) -> String {
    crate::plugins::with(|s| s.value(ID, key).as_str().unwrap_or("").to_owned())
}

pub(crate) fn tidal_active() -> bool {
    flag("showTidalControls") || flag("showTidalLyrics")
}

pub(in crate::ui) fn hover_controls() -> bool {
    flag("hoverControls")
}

pub(in crate::ui) fn show_music_note_on_no_lyrics() -> bool {
    flag("showMusicNoteOnNoLyrics")
}

pub(in crate::ui) fn lyrics_position_above() -> bool {
    on() && text("lyricsPosition") == "above"
}

pub(in crate::ui) fn translate_to_language() -> String {
    if !on() {
        return "auto".to_owned();
    }
    let val = text("translateTo");
    if val.is_empty() {
        "auto".to_owned()
    } else {
        val
    }
}

pub(in crate::ui) fn lyrics_conversion() -> String {
    if !on() {
        return "None".to_owned();
    }
    let val = text("lyricsConversion");
    if val.is_empty() {
        "None".to_owned()
    } else {
        val
    }
}

pub(in crate::ui) fn hide_failed_toasts() -> bool {
    flag("showFailedToasts")
}

pub(in crate::ui) fn lyric_delay_ms() -> f64 {
    if !on() {
        return 0.0;
    }
    crate::plugins::with(|s| s.value(ID, "lyricDelay").as_f64())
        .unwrap_or(0.0)
        .clamp(-2500.0, 2500.0)
}

pub(in crate::ui) fn show_spotify_controls() -> bool {
    flag("showSpotifyControls")
}

pub(in crate::ui) fn show_spotify_lyrics() -> bool {
    flag("showSpotifyLyrics")
}

pub(in crate::ui) fn use_spotify_uris() -> bool {
    flag("useSpotifyUris")
}

pub(in crate::ui) fn previous_button_restarts_track() -> bool {
    flag("previousButtonRestartsTrack")
}

pub(in crate::ui) fn show_tidal_controls() -> bool {
    flag("showTidalControls")
}

pub(in crate::ui) fn show_tidal_lyrics() -> bool {
    flag("showTidalLyrics")
}

pub(in crate::ui) fn tidal_websocket_url() -> String {
    let raw = text("websocketURL");
    if raw.trim().is_empty() {
        "ws://localhost:24123".to_owned()
    } else {
        raw.trim().to_owned()
    }
}

fn live_position_ms(
    base_ms: i64,
    updated_at_ms: i64,
    now_ms: i64,
    playing: bool,
    duration_ms: i64,
) -> i64 {
    let elapsed = if playing && updated_at_ms > 0 {
        (now_ms - updated_at_ms).max(0)
    } else {
        0
    };
    let pos = base_ms.saturating_add(elapsed);
    if duration_ms > 0 {
        pos.min(duration_ms)
    } else {
        pos
    }
}

fn send_spotify(root: &Root, operation: Operation) {
    let _ = root.requests.send(Request::Spotify(Command::Perform {
        request: 0,
        operation,
    }));
}

fn send_tidal(root: &Root, payload: Value) {
    let _ = root.requests.send(Request::PluginTidalCommand {
        ws_url: tidal_websocket_url(),
        command: Some(payload.to_string()),
    });
}

impl Root {
    /// Custom settings card section: Spotify / Tidal headings, Purge Lyrics Cache button, TidaLuna setup note.
    pub(in crate::ui) fn music_controls_settings(&self, cx: &mut Context<Self>) -> AnyElement {
        let cached = lyrics_cache_count();
        let status = STATUS_NOTE.with(|s| s.borrow().clone());
        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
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
                                    .child("Lyrics Cache"),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(color("--text-muted"))
                                    .child(format!("{cached} cached track(s)")),
                            ),
                    )
                    .child(
                        action_chip("music-controls-purge-cache", "Purge Cache", false, false)
                            .on_click(cx.listener(|_, _, _, cx| {
                                clear_lyrics_cache();
                                FAILED_LYRICS.with(|f| f.borrow_mut().clear());
                                STATUS_NOTE.with(|s| {
                                    *s.borrow_mut() = Some("Lyrics cache purged.".into());
                                });
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div()
                    .p(px(10.))
                    .rounded(px(6.))
                    .bg(color("--background-base-low"))
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .text_size(px(12.))
                            .font_weight(FontWeight(700.))
                            .text_color(color("--text-strong"))
                            .child("Tidal Integration (TidaLuna)"),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(color("--text-muted"))
                            .child("Install TidaLuna, then in TidaLuna settings -> Plugin stores install @vmohammad/api and enable Show Tidal Player."),
                    )
                    .child(
                        action_chip("music-controls-tidaluna-link", "Open TidaLuna Guide", false, false)
                            .on_click(|_, _, cx| {
                                cx.open_url("https://github.com/Inrixia/TidaLuna#installation");
                            }),
                    ),
            )
            .children(status.map(|msg| {
                div()
                    .text_size(px(12.))
                    .text_color(color("--text-muted"))
                    .child(msg)
            }))
            .into_any_element()
    }

    pub(in crate::ui) fn music_controls_sync(&mut self) {
        if !on() {
            return;
        }
        if let Some(snap) = self.stores.spotify.snapshot().cloned()
            && let Some(track) = snap.track
            && let Some(art) = track.album_image_url
        {
            self.request_image(format!("mc-sp-art:{}", track.id), art);
        }
        let tidal =
            TIDAL_STATE.with(|s| (s.borrow().track_id.clone(), s.borrow().cover_url.clone()));
        if !tidal.0.is_empty()
            && let Some(art) = tidal.1
        {
            self.request_image(format!("mc-td-art:{}", tidal.0), art);
        }
        if tidal_active() {
            let _ = self.requests.send(Request::PluginTidalCommand {
                ws_url: tidal_websocket_url(),
                command: None,
            });
        }
        let target_lang = translate_to_language();
        LAST_LYRICS_LANG.with(|slot| {
            let mut cur = slot.borrow_mut();
            if cur.as_deref() != Some(target_lang.as_str()) {
                *cur = Some(target_lang.clone());
            }
        });
    }

    fn ensure_lyrics_for(&self, track_key: &str, artist: &str, title: &str) {
        if track_key.is_empty() || title.is_empty() {
            return;
        }
        let conv = lyrics_conversion();
        let target_lang = translate_to_language();
        let wants_translation = conv == "Translated" && target_lang != "auto";
        if let Some(cached) = get_cached_lyrics(track_key) {
            let need_retranslate = wants_translation
                && cached.translated_lang.as_deref() != Some(target_lang.as_str());
            if !need_retranslate {
                return;
            }
        }
        if FAILED_LYRICS.with(|f| f.borrow().contains(track_key)) {
            return;
        }
        let req_key = format!("{LYRICS_PREFIX}{track_key}");
        let already = LYRICS_IN_FLIGHT.with(|m| m.borrow().contains_key(&req_key));
        if already {
            return;
        }
        LYRICS_IN_FLIGHT.with(|m| {
            m.borrow_mut().insert(
                req_key.clone(),
                (
                    track_key.to_owned(),
                    title.to_owned(),
                    wants_translation.then(|| target_lang.clone()),
                ),
            );
        });
        let _ = self.requests.send(Request::PluginLyricsFetch {
            key: req_key,
            artist: artist.to_owned(),
            title: title.to_owned(),
            translate_to: wants_translation.then_some(target_lang),
        });
    }

    pub(in crate::ui) fn music_controls_fetched(
        &mut self,
        key: &str,
        body: &Value,
        cx: &mut Context<Self>,
    ) -> bool {
        if key == TIDAL_KEY {
            TIDAL_STATE.with(|slot| {
                let mut guard = slot.borrow_mut();
                if let Some(next) = parse_tidal_update(body, &guard) {
                    *guard = next;
                }
            });
            TIDAL_TICK_MS.with(|slot| {
                *slot.borrow_mut() = Some((
                    TIDAL_STATE.with(|s| s.borrow().track_id.clone()),
                    chrono::Utc::now().timestamp_millis(),
                ));
            });
            cx.notify();
            return true;
        }
        if key == TIDAL_DISCONNECTED_KEY {
            TIDAL_STATE.with(|slot| {
                let mut guard = slot.borrow_mut();
                guard.connected = false;
                guard.is_playing = false;
            });
            cx.notify();
            return true;
        }
        if let Some((track_key, _title, requested_lang)) =
            LYRICS_IN_FLIGHT.with(|m| m.borrow_mut().remove(key))
        {
            if body["ok"] == true
                && let Ok(lines) = serde_json::from_value::<Vec<SyncedLyric>>(body["lines"].clone())
            {
                store_cached_lyrics(&track_key, lines);
                if let Some(lang) = requested_lang
                    && let Ok(tr) =
                        serde_json::from_value::<Vec<SyncedLyric>>(body["translated"].clone())
                {
                    store_translated_lyrics(&track_key, &lang, tr);
                }
                FAILED_LYRICS.with(|f| {
                    f.borrow_mut().remove(&track_key);
                });
            } else {
                FAILED_LYRICS.with(|f| {
                    f.borrow_mut().insert(track_key);
                });
                if !hide_failed_toasts() {
                    STATUS_NOTE.with(|s| {
                        *s.borrow_mut() = body["error"].as_str().map(str::to_owned);
                    });
                }
            }
            cx.notify();
            return true;
        }
        false
    }

    /// Player & lyrics panels mounted inside `user_panel` directly above the voice / user row.
    pub(in crate::ui) fn music_controls_panels(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        if !on() {
            return Vec::new();
        }
        let spotify_controls = show_spotify_controls();
        let spotify_lyrics = show_spotify_lyrics();
        let tidal_controls = show_tidal_controls();
        let tidal_lyrics = show_tidal_lyrics();
        if !(spotify_controls || spotify_lyrics || tidal_controls || tidal_lyrics) {
            return Vec::new();
        }

        let mut panels = Vec::new();

        if let Some(snap) = self.stores.spotify.snapshot().cloned()
            && let Some(track) = snap.track.clone()
            && (spotify_controls || spotify_lyrics)
        {
            let primary_artist = track
                .artists
                .first()
                .map(|(_, name)| name.as_str())
                .unwrap_or("Unknown Artist");
            if spotify_lyrics {
                self.ensure_lyrics_for(&format!("sp:{}", track.id), primary_artist, &track.name);
            }
            let pos = live_position_ms(
                snap.position_ms,
                snap.updated_at_ms,
                dc_http::spotify::server_now_ms(),
                snap.is_playing,
                track.duration,
            );
            let above = lyrics_position_above();
            if spotify_lyrics
                && above
                && let Some(bar) = self.music_lyrics_line(&format!("sp:{}", track.id), pos)
            {
                panels.push(bar);
            }
            if spotify_controls {
                let art = self.images.get(&format!("mc-sp-art:{}", track.id)).cloned();
                let artists_line = track
                    .artists
                    .iter()
                    .map(|(_, name)| name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ");
                let account_prev = snap.account_id.clone();
                let dev_prev = snap.device_id.clone();
                let account_play = snap.account_id.clone();
                let dev_play = snap.device_id.clone();
                let account_next = snap.account_id.clone();
                let dev_next = snap.device_id.clone();
                let account_shuf = snap.account_id.clone();
                let dev_shuf = snap.device_id.clone();
                let account_rep = snap.account_id.clone();
                let dev_rep = snap.device_id.clone();
                let account_seek = snap.account_id.clone();
                let dev_seek = snap.device_id.clone();
                let account_vd = snap.account_id.clone();
                let dev_vd = snap.device_id.clone();
                let account_vu = snap.account_id.clone();
                let dev_vu = snap.device_id.clone();
                let vol_down = snap.volume_percent.saturating_sub(10);
                let vol_up = snap.volume_percent.saturating_add(10).min(100);
                let open_track = spotify_open_url("track", &track.id, use_spotify_uris());
                let cur_repeat = snap.repeat_state.clone();
                let cur_shuffle = snap.shuffle;
                let restart_prev =
                    should_restart_on_previous(pos, previous_button_restarts_track());
                let is_playing = snap.is_playing;
                let dur = track.duration.max(1);
                let pct = (pos as f32 / dur as f32).clamp(0.0, 1.0);
                let hover_only = hover_controls();

                let sync_badge = self.stores.spotify.syncing_with().map(|sync| {
                    let host = self
                        .stores
                        .users
                        .get(&sync.user_id)
                        .map(|u| u.display_name().to_owned())
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| sync.user_id.to_string());
                    format!("Synced to {host}")
                });

                panels.push(self.render_player_card(
                    "mc-spotify",
                    art,
                    track.name.clone(),
                    artists_line,
                    sync_badge,
                    pos,
                    dur,
                    pct,
                    is_playing,
                    cur_shuffle,
                    cur_repeat.clone(),
                    hover_only,
                    open_track,
                    cx.listener(move |this, _, _, cx| {
                        if restart_prev {
                            send_spotify(
                                this,
                                Operation::Seek {
                                    account: account_prev.clone(),
                                    position_ms: 0,
                                    device: dev_prev.clone(),
                                },
                            );
                        } else {
                            send_spotify(
                                this,
                                Operation::Previous {
                                    account: account_prev.clone(),
                                    device: dev_prev.clone(),
                                },
                            );
                        }
                        cx.notify();
                    }),
                    cx.listener(move |this, _, _, cx| {
                        let op = if is_playing {
                            Operation::Pause {
                                account: account_play.clone(),
                                device: dev_play.clone(),
                            }
                        } else {
                            Operation::Resume {
                                account: account_play.clone(),
                                device: dev_play.clone(),
                            }
                        };
                        send_spotify(this, op);
                        cx.notify();
                    }),
                    cx.listener(move |this, _, _, cx| {
                        send_spotify(
                            this,
                            Operation::Next {
                                account: account_next.clone(),
                                device: dev_next.clone(),
                            },
                        );
                        cx.notify();
                    }),
                    cx.listener(move |this, _, _, cx| {
                        send_spotify(
                            this,
                            Operation::Shuffle {
                                account: account_shuf.clone(),
                                state: !cur_shuffle,
                                device: dev_shuf.clone(),
                            },
                        );
                        cx.notify();
                    }),
                    cx.listener(move |this, _, _, cx| {
                        let next = next_spotify_repeat(&cur_repeat).to_owned();
                        send_spotify(
                            this,
                            Operation::Repeat {
                                account: account_rep.clone(),
                                state: next,
                                device: dev_rep.clone(),
                            },
                        );
                        cx.notify();
                    }),
                    cx.listener(move |this, _, _, cx| {
                        let next_pos = (pos + 10_000).min(dur);
                        send_spotify(
                            this,
                            Operation::Seek {
                                account: account_seek.clone(),
                                position_ms: next_pos,
                                device: dev_seek.clone(),
                            },
                        );
                        cx.notify();
                    }),
                    cx.listener(move |this, _, _, cx| {
                        send_spotify(
                            this,
                            Operation::Volume {
                                account: account_vd.clone(),
                                percent: vol_down,
                                device: dev_vd.clone(),
                            },
                        );
                        cx.notify();
                    }),
                    cx.listener(move |this, _, _, cx| {
                        send_spotify(
                            this,
                            Operation::Volume {
                                account: account_vu.clone(),
                                percent: vol_up,
                                device: dev_vu.clone(),
                            },
                        );
                        cx.notify();
                    }),
                ));
            }
            if spotify_lyrics
                && !above
                && let Some(bar) = self.music_lyrics_line(&format!("sp:{}", track.id), pos)
            {
                panels.push(bar);
            }
        }

        let tidal = TIDAL_STATE.with(|s| s.borrow().clone());
        if (tidal_controls || tidal_lyrics) && tidal.connected && !tidal.track_id.is_empty() {
            if tidal_lyrics {
                self.ensure_lyrics_for(
                    &format!("td:{}", tidal.track_id),
                    &tidal.artist,
                    &tidal.name,
                );
            }
            let updated_ms = TIDAL_TICK_MS
                .with(|slot| slot.borrow().as_ref().map(|(_, t)| *t))
                .unwrap_or(0);
            let pos = live_position_ms(
                tidal.position_ms,
                updated_ms,
                chrono::Utc::now().timestamp_millis(),
                tidal.is_playing,
                tidal.duration_ms,
            );
            let above = lyrics_position_above();
            if tidal_lyrics
                && above
                && let Some(bar) = self.music_lyrics_line(&format!("td:{}", tidal.track_id), pos)
            {
                panels.push(bar);
            }
            if tidal_controls {
                let art = self
                    .images
                    .get(&format!("mc-td-art:{}", tidal.track_id))
                    .cloned();
                let open_url = tidal
                    .track_url
                    .clone()
                    .unwrap_or_default()
                    .replace("http://www.tidal.com", "tidal://");
                let dur = tidal.duration_ms.max(1);
                let pct = (pos as f32 / dur as f32).clamp(0.0, 1.0);
                let is_playing = tidal.is_playing;
                let cur_shuffle = tidal.shuffle;
                let cur_repeat = match tidal.repeat_mode {
                    1 => "context".to_owned(),
                    2 => "track".to_owned(),
                    _ => "off".to_owned(),
                };
                let next_repeat = (tidal.repeat_mode + 1) % 3;
                let restart_prev =
                    should_restart_on_previous(pos, previous_button_restarts_track());
                let hover_only = hover_controls();
                let td_vol_down = tidal.volume.saturating_sub(10).max(1);
                let td_vol_up = tidal.volume.saturating_add(10).min(100);

                panels.push(self.render_player_card(
                    "mc-tidal",
                    art,
                    tidal.name.clone(),
                    tidal.artist.clone(),
                    None,
                    pos,
                    dur,
                    pct,
                    is_playing,
                    cur_shuffle,
                    cur_repeat,
                    hover_only,
                    open_url,
                    cx.listener(move |this, _, _, _| {
                        if restart_prev {
                            send_tidal(this, json!({"action": "seek", "time": 0}));
                        } else {
                            send_tidal(this, json!({"action": "previous"}));
                        }
                    }),
                    cx.listener(move |this, _, _, _| {
                        send_tidal(
                            this,
                            json!({"action": if is_playing { "pause" } else { "resume" }}),
                        );
                    }),
                    cx.listener(|this, _, _, _| {
                        send_tidal(this, json!({"action": "next"}));
                    }),
                    cx.listener(move |this, _, _, _| {
                        send_tidal(
                            this,
                            json!({"action": "setShuffleMode", "shuffle": !cur_shuffle}),
                        );
                    }),
                    cx.listener(move |this, _, _, _| {
                        send_tidal(
                            this,
                            json!({"action": "setRepeatMode", "mode": next_repeat}),
                        );
                    }),
                    cx.listener(move |this, _, _, _| {
                        let next_secs = ((pos + 10_000).min(dur) as f64 / 1000.0).round() as i64;
                        send_tidal(this, json!({"action": "seek", "time": next_secs}));
                    }),
                    cx.listener(move |this, _, _, _| {
                        send_tidal(this, json!({"action": "volume", "volume": td_vol_down}));
                    }),
                    cx.listener(move |this, _, _, _| {
                        send_tidal(this, json!({"action": "volume", "volume": td_vol_up}));
                    }),
                ));
            }
            if tidal_lyrics
                && !above
                && let Some(bar) = self.music_lyrics_line(&format!("td:{}", tidal.track_id), pos)
            {
                panels.push(bar);
            }
        }

        panels
    }

    fn music_lyrics_line(&self, track_key: &str, pos_ms: i64) -> Option<AnyElement> {
        let conv = lyrics_conversion();
        let cached = get_cached_lyrics(track_key);
        let active_text = cached.as_ref().and_then(|entry| {
            let lines = if conv == "Translated" {
                entry.translated.as_deref().unwrap_or(&entry.lines)
            } else {
                &entry.lines
            };
            let idx = active_lyric_index(lines, pos_ms, lyric_delay_ms())?;
            lines.get(idx).and_then(|l| l.text.clone())
        });
        let display = match active_text {
            Some(line) => line,
            None if show_music_note_on_no_lyrics() => "\u{266A}".to_owned(),
            None => return None,
        };
        Some(
            div()
                .px(px(10.))
                .py(px(4.))
                .border_b_1()
                .border_color(color("--background-mod-subtle"))
                .bg(color("--background-base-low"))
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .w_full()
                        .truncate()
                        .text_size(px(12.))
                        .font_weight(FontWeight(500.))
                        .text_color(color("--text-default"))
                        .child(display),
                )
                .into_any_element(),
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn render_player_card(
        &self,
        id: &'static str,
        art: Option<std::sync::Arc<gpui::Image>>,
        title: String,
        artist: String,
        sync_badge: Option<String>,
        pos_ms: i64,
        dur_ms: i64,
        pct: f32,
        is_playing: bool,
        shuffle: bool,
        repeat_mode: String,
        hover_only: bool,
        open_url: String,
        on_prev: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
        on_play: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
        on_next: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
        on_shuffle: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
        on_repeat: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
        on_seek: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
        on_vol_down: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
        on_vol_up: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
    ) -> AnyElement {
        let group = SharedString::from(format!("{id}-group"));
        let ctrl_btn = |suffix: &str, glyph: &str, active: bool| {
            div()
                .id(SharedString::from(format!("{id}-{suffix}")))
                .size(px(24.))
                .rounded(px(4.))
                .cursor_pointer()
                .flex()
                .items_center()
                .justify_center()
                .hover(|s| s.bg(color("--background-mod-normal")))
                .text_size(px(12.))
                .font_weight(FontWeight(700.))
                .text_color(if active {
                    color("--brand-500")
                } else {
                    color("--interactive-text-default")
                })
                .child(glyph.to_owned())
        };
        let controls = div()
            .flex()
            .items_center()
            .justify_between()
            .mt(px(4.))
            .when(hover_only, |d| {
                d.opacity(0.).group_hover(group.clone(), |s| s.opacity(1.))
            })
            .child(ctrl_btn("shuffle", "SHF", shuffle).on_click(on_shuffle))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .child(ctrl_btn("prev", "|<", false).on_click(on_prev))
                    .child(
                        ctrl_btn("play", if is_playing { "||" } else { ">" }, true)
                            .on_click(on_play),
                    )
                    .child(ctrl_btn("next", ">|", false).on_click(on_next)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(2.))
                    .child(ctrl_btn("vdown", "-", false).on_click(on_vol_down))
                    .child(
                        ctrl_btn(
                            "repeat",
                            if repeat_mode == "track" { "R1" } else { "REP" },
                            repeat_mode != "off",
                        )
                        .on_click(on_repeat),
                    )
                    .child(ctrl_btn("vup", "+", false).on_click(on_vol_up)),
            );

        div()
            .id(SharedString::from(id))
            .group(group)
            .px(px(10.))
            .py(px(8.))
            .border_b_1()
            .border_color(color("--background-mod-subtle"))
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .id(SharedString::from(format!("{id}-open")))
                            .size(px(32.))
                            .rounded(px(4.))
                            .overflow_hidden()
                            .bg(color("--background-mod-subtle"))
                            .flex()
                            .items_center()
                            .justify_center()
                            .when(!open_url.is_empty(), |d| {
                                let url = open_url.clone();
                                d.cursor_pointer().on_click(move |_, _, cx| {
                                    cx.open_url(&url);
                                })
                            })
                            .children(art.map(|pic| img(pic).size(px(32.)))),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(12.))
                                    .font_weight(FontWeight(600.))
                                    .text_color(color("--text-strong"))
                                    .child(title),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(11.))
                                    .text_color(color("--text-muted"))
                                    .child(artist),
                            )
                            .children(sync_badge.map(|badge| {
                                div()
                                    .mt(px(2.))
                                    .px(px(5.))
                                    .py(px(1.))
                                    .rounded(px(4.))
                                    .bg(gpui::rgba(0x1db95424))
                                    .text_size(px(10.))
                                    .line_height(px(12.))
                                    .font_weight(FontWeight(600.))
                                    .text_color(gpui::rgba(0x1db954ff))
                                    .truncate()
                                    .child(badge)
                            })),
                    ),
            )
            .child(
                div()
                    .id(SharedString::from(format!("{id}-bar")))
                    .w_full()
                    .cursor_pointer()
                    .on_click(on_seek)
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(
                        div()
                            .w_full()
                            .h(px(4.))
                            .rounded(px(2.))
                            .bg(color("--background-mod-normal"))
                            .overflow_hidden()
                            .child(
                                div()
                                    .h_full()
                                    .w(gpui::relative(pct))
                                    .bg(color("--brand-500")),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .justify_between()
                            .text_size(px(10.))
                            .text_color(color("--text-muted"))
                            .child(format_duration_ms(pos_ms))
                            .child(format_duration_ms(dur_ms)),
                    ),
            )
            .child(controls)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_state_disables_player_and_lyrics_hooks() {
        assert!(!show_spotify_controls());
        assert!(!show_spotify_lyrics());
        assert!(!show_tidal_controls());
        assert!(!show_tidal_lyrics());
        assert!(!hover_controls());
        assert!(!previous_button_restarts_track());
        assert_eq!(lyric_delay_ms(), 0.0);
        assert_eq!(lyrics_conversion(), "None");
    }
}
