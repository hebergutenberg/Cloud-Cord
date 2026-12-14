//! SongSpotlight UI hooks (`Equicord/src/equicordplugins/songSpotlight.desktop`):
//! Discord OAuth2 sign-in & backend song sync, Spotify/AppleMusic/SoundCloud/Tidal/song.link parsing
//! & metadata cards, profile widgets & full-profile tab, audio preview playback, and settings manager.

use super::super::tooltip::{Body, Side, Tip};
use super::super::{Root, color, editor_style};
use super::{action_chip, plugin_modal};
use crate::editor::Editor;
use crate::net::Request;
use crate::plugins::song_spotlight::{
    AudioPreview, ID, OAUTH_CLIENT_ID, OAUTH_REDIRECT_URL, RenderSongInfo, SONG_LIMIT,
    SUPPORTED_LABELS, Song, format_cover_tooltip, format_duration_ms, is_list_layout,
    service_label, song_id,
};
use base64::Engine as _;
use dc_state::Id;
use dc_voice::voice_player::{self, Clip};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, AppContext as _, Context, Entity, FontWeight, InteractiveElement, IntoElement,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, div, img, px, svg,
};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

pub(in crate::ui) const SERVICE: &str = "songspotlight";

const AUTH_EXCHANGE_KEY: &str = "song-spotlight:auth-exchange";
const DATA_SELF_KEY: &str = "song-spotlight:self-data";
const DATA_USER_PREFIX: &str = "song-spotlight:user-data:";
const SAVE_KEY: &str = "song-spotlight:save-data";
const DELETE_KEY: &str = "song-spotlight:delete-data";
const RESOLVE_KEY: &str = "song-spotlight:resolve-link";
const VALIDATE_KEY: &str = "song-spotlight:validate-import";
const RENDER_PREFIX: &str = "song-spotlight:render:";
const AUDIO_PREFIX: &str = "song-spotlight:audio:";

#[derive(Clone, Default)]
struct CachedUserSongs {
    data: Vec<Song>,
    last_modified: Option<String>,
}

#[derive(Default)]
struct ManagerModalState {
    open: bool,
    add_open: bool,
    local_data: Vec<Song>,
    pending: bool,
    add_error: Option<String>,
    pending_import: Option<Vec<Song>>,
}

#[derive(Default)]
struct SpotlightState {
    users: HashMap<Id, CachedUserSongs>,
    in_flight_users: HashSet<Id>,
    renders: HashMap<String, Option<RenderSongInfo>>,
    in_flight_renders: HashSet<String>,
    audios: HashMap<String, Option<Arc<Clip>>>,
    in_flight_audios: HashSet<String>,
    playing_key: Option<String>,
    expanded_profiles: HashSet<Id>,
    manager: ManagerModalState,
}

thread_local! {
    static SPOTLIGHT: RefCell<SpotlightState> = RefCell::new(SpotlightState::default());
    static ADD_LINK_EDITOR: RefCell<Option<Entity<Editor>>> = const { RefCell::new(None) };
}

pub(in crate::ui) fn on() -> bool {
    !crate::plugins::bypassed() && crate::plugins::with(|s| s.is_on(ID))
}

fn flag(key: &str) -> bool {
    on() && crate::plugins::with(|s| s.value(ID, key) == Value::Bool(true))
}

pub(in crate::ui) fn collapse_song_list() -> bool {
    flag("collapseSongList")
}

pub(in crate::ui) fn profile_songs_limit() -> usize {
    crate::plugins::with(|s| {
        s.value(ID, "profileSongsLimit")
            .as_f64()
            .unwrap_or(SONG_LIMIT as f64)
    })
    .round()
    .clamp(1.0, SONG_LIMIT as f64) as usize
}

pub(in crate::ui) fn preview_volume() -> f32 {
    (crate::plugins::with(|s| s.value(ID, "previewVolume").as_f64().unwrap_or(100.0)) as f32
        / 100.0)
        .clamp(0.0, 1.0)
}

#[cfg(feature = "capture")]
pub(in crate::ui) fn editors() -> Vec<Entity<Editor>> {
    ADD_LINK_EDITOR.with(|c| c.borrow().iter().cloned().collect())
}

fn ensure_add_editor(cx: &mut Context<Root>) -> Entity<Editor> {
    ADD_LINK_EDITOR.with(|cell| {
        cell.borrow_mut()
            .get_or_insert_with(|| {
                cx.new(|cx| {
                    let mut ed = Editor::new(editor_style(), cx);
                    ed.set_single_line(true);
                    ed.set_placeholder("https://open.spotify.com/...".to_owned());
                    ed
                })
            })
            .clone()
    })
}

fn split_tokens(raw: Option<String>) -> Option<(String, String)> {
    let raw = raw?;
    if let Ok(v) = serde_json::from_str::<Value>(&raw)
        && let Some(access) = v["access"].as_str()
    {
        let refresh = v["refresh"].as_str().unwrap_or_default();
        return Some((access.to_owned(), refresh.to_owned()));
    }
    Some((raw, String::new()))
}

fn encode_tokens(access: &str, refresh: &str) -> String {
    json!({"access": access, "refresh": refresh}).to_string()
}

fn render_expired(render: &RenderSongInfo) -> bool {
    render.expires_at_ms.is_some_and(|exp| {
        let now = chrono::Utc::now().timestamp_millis().max(0) as u64;
        now >= exp
    })
}

impl Root {
    fn song_spotlight_tokens(&self, cx: &mut Context<Self>) -> Option<(String, String)> {
        let me = self.stores.current_user.as_ref()?.id;
        if !super::service_auth::token_known(SERVICE, me) {
            cx.spawn(async move |this, cx| {
                let _ = this.update(cx, |root, cx| {
                    root.service_token_load(
                        SERVICE,
                        me,
                        |this, cx| this.song_spotlight_token_ready(cx),
                        cx,
                    );
                });
            })
            .detach();
            return None;
        }
        split_tokens(super::service_auth::token(SERVICE, me))
    }

    pub(in crate::ui) fn song_spotlight_token_ready(&mut self, cx: &mut Context<Self>) {
        if !on() {
            return;
        }
        if let Some(me) = self.stores.current_user.as_ref().map(|u| u.id) {
            self.song_spotlight_fetch_user(me, cx);
        }
        cx.notify();
    }

    pub(in crate::ui) fn song_spotlight_code(&mut self, code: String, cx: &mut Context<Self>) {
        let mut path = format!(
            "api/auth/authorize?code={}&whois=equicord",
            percent_encoding::utf8_percent_encode(&code, percent_encoding::NON_ALPHANUMERIC)
        );
        if path.is_empty() {
            return;
        }
        let _ = self.requests.send(Request::PluginSongSpotlightHttp {
            key: AUTH_EXCHANGE_KEY.to_owned(),
            method: reqwest::Method::GET,
            path: std::mem::take(&mut path),
            access: String::new(),
            refresh: String::new(),
            body: None,
            if_modified_since: None,
            exchange: true,
        });
        cx.notify();
    }

    fn song_spotlight_fetch_user(&self, user_id: Id, cx: &mut Context<Self>) {
        if !on() {
            return;
        }
        let Some((access, refresh)) = self.song_spotlight_tokens(cx) else {
            return;
        };
        let already = SPOTLIGHT.with(|s| s.borrow().users.contains_key(&user_id));
        if already {
            return;
        }
        let send = SPOTLIGHT.with(|s| s.borrow_mut().in_flight_users.insert(user_id));
        if !send {
            return;
        }
        let me = self.stores.current_user.as_ref().map(|u| u.id);
        let is_self = me == Some(user_id);
        let ims = SPOTLIGHT.with(|s| {
            s.borrow()
                .users
                .get(&user_id)
                .and_then(|c| c.last_modified.clone())
        });
        let path = if is_self {
            "api/data".to_owned()
        } else {
            format!("api/data/{user_id}")
        };
        let key = if is_self {
            DATA_SELF_KEY.to_owned()
        } else {
            format!("{DATA_USER_PREFIX}{user_id}")
        };
        let _ = self.requests.send(Request::PluginSongSpotlightHttp {
            key,
            method: reqwest::Method::GET,
            path,
            access,
            refresh,
            body: None,
            if_modified_since: ims,
            exchange: false,
        });
    }

    fn song_spotlight_ensure_render(
        &self,
        song: &Song,
        cx: &mut Context<Self>,
    ) -> Option<RenderSongInfo> {
        let key = song_id(song);
        let cached = SPOTLIGHT.with(|s| s.borrow().renders.get(&key).cloned());
        if let Some(Some(info)) = cached {
            if !render_expired(&info) {
                if let Some(thumb) = &info.thumbnail_url {
                    self.want_image(thumb.clone(), thumb.clone(), cx);
                }
                return Some(info);
            }
        } else if let Some(None) = cached {
            return None;
        }

        let send = SPOTLIGHT.with(|s| s.borrow_mut().in_flight_renders.insert(key.clone()));
        if send {
            let _ = self.requests.send(Request::PluginSongSpotlightRender {
                key: format!("{RENDER_PREFIX}{key}"),
                song: song.clone(),
            });
        }
        None
    }

    fn toggle_preview_audio(&mut self, audio: &AudioPreview, cx: &mut Context<Self>) {
        let audio_key = format!("{AUDIO_PREFIX}{}", audio.preview_url);
        let current_playing = SPOTLIGHT.with(|s| s.borrow().playing_key.clone());
        let engine = voice_player::engine();
        engine.set_volume(preview_volume());

        if current_playing.as_deref() == Some(&audio_key) {
            let st = engine.status();
            if st.playing {
                engine.pause();
                SPOTLIGHT.with(|s| s.borrow_mut().playing_key = None);
            } else if let Some(Some(clip)) =
                SPOTLIGHT.with(|s| s.borrow().audios.get(&audio_key).cloned())
            {
                let start = audio.preview_start.unwrap_or(0) as f64 / 1000.0;
                engine.play(&audio_key, clip, start);
                SPOTLIGHT.with(|s| s.borrow_mut().playing_key = Some(audio_key));
            }
            cx.notify();
            return;
        }

        if let Some(Some(clip)) = SPOTLIGHT.with(|s| s.borrow().audios.get(&audio_key).cloned()) {
            let start = audio.preview_start.unwrap_or(0) as f64 / 1000.0;
            engine.play(&audio_key, clip, start);
            SPOTLIGHT.with(|s| s.borrow_mut().playing_key = Some(audio_key));
            cx.notify();
            return;
        }

        SPOTLIGHT.with(|s| {
            let mut st = s.borrow_mut();
            st.playing_key = Some(audio_key.clone());
            if st.in_flight_audios.insert(audio_key.clone()) {
                let _ = self.requests.send(Request::PluginFetchBytes {
                    key: audio_key,
                    url: audio.preview_url.clone(),
                });
            }
        });
        cx.notify();
    }

    pub(in crate::ui) fn song_spotlight_fetched(
        &mut self,
        key: &str,
        body: &Value,
        cx: &mut Context<Self>,
    ) -> bool {
        if let (Some(na), Some(nr)) = (body["new_access"].as_str(), body["new_refresh"].as_str())
            && let Some(me) = self.stores.current_user.as_ref().map(|u| u.id)
        {
            self.service_token_set(SERVICE, me, encode_tokens(na, nr));
        }

        if key == AUTH_EXCHANGE_KEY {
            let access = body["text"].as_str().unwrap_or_default().trim().to_owned();
            let refresh = body["refresh_header"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            if body["ok"].as_bool() == Some(true) && !access.is_empty() && !refresh.is_empty() {
                if let Some(me) = self.stores.current_user.as_ref().map(|u| u.id) {
                    self.service_token_set(SERVICE, me, encode_tokens(&access, &refresh));
                    self.song_spotlight_fetch_user(me, cx);
                }
                self.put_app_toast(
                    "Successfully authorized Song Spotlight!".to_owned(),
                    true,
                    cx,
                );
            } else {
                self.put_app_toast("Failed to authorize Song Spotlight".to_owned(), false, cx);
            }
            cx.notify();
            return true;
        }

        if key == DATA_SELF_KEY || key.starts_with(DATA_USER_PREFIX) {
            let target_id = if key == DATA_SELF_KEY {
                self.stores.current_user.as_ref().map(|u| u.id)
            } else {
                key.strip_prefix(DATA_USER_PREFIX)
                    .and_then(|s| s.parse::<u64>().ok())
            };
            if let Some(uid) = target_id {
                SPOTLIGHT.with(|s| {
                    let mut st = s.borrow_mut();
                    st.in_flight_users.remove(&uid);
                    if body["status"].as_u64() == Some(401)
                        && let Some(me) = self.stores.current_user.as_ref().map(|u| u.id)
                        && uid == me
                    {
                        self.service_token_forget(SERVICE, me);
                        return;
                    }
                    if body["ok"].as_bool() == Some(true) {
                        let songs: Vec<Song> =
                            serde_json::from_value(body["body"].clone()).unwrap_or_default();
                        let last_mod = body["last_modified"].as_str().map(str::to_owned);
                        st.users.insert(
                            uid,
                            CachedUserSongs {
                                data: songs.clone(),
                                last_modified: last_mod,
                            },
                        );
                        if Some(uid) == self.stores.current_user.as_ref().map(|u| u.id)
                            && st.manager.local_data.is_empty()
                        {
                            st.manager.local_data = songs;
                        }
                    }
                });
            }
            cx.notify();
            return true;
        }

        if key == SAVE_KEY {
            let ok = body["ok"].as_bool() == Some(true);
            SPOTLIGHT.with(|s| {
                let mut st = s.borrow_mut();
                st.manager.pending = false;
                if ok && let Some(me) = self.stores.current_user.as_ref().map(|u| u.id) {
                    let saved = st.manager.local_data.clone();
                    st.users.insert(
                        me,
                        CachedUserSongs {
                            data: saved,
                            last_modified: Some(chrono::Utc::now().to_rfc2822()),
                        },
                    );
                }
            });
            self.put_app_toast(
                if ok {
                    "Successfully saved songs!".to_owned()
                } else {
                    "Failed to save songs".to_owned()
                },
                ok,
                cx,
            );
            cx.notify();
            return true;
        }

        if key == DELETE_KEY {
            let ok = body["ok"].as_bool() == Some(true);
            if ok && let Some(me) = self.stores.current_user.as_ref().map(|u| u.id) {
                self.service_token_forget(SERVICE, me);
                SPOTLIGHT.with(|s| {
                    let mut st = s.borrow_mut();
                    st.users.remove(&me);
                    st.manager = ManagerModalState::default();
                });
            }
            self.put_app_toast(
                if ok {
                    "Successfully deleted songs!".to_owned()
                } else {
                    "Failed to delete songs".to_owned()
                },
                ok,
                cx,
            );
            cx.notify();
            return true;
        }

        if key == RESOLVE_KEY {
            let song: Option<Song> = serde_json::from_value(body["song"].clone()).ok();
            SPOTLIGHT.with(|s| {
                let mut st = s.borrow_mut();
                st.manager.pending = false;
                if let Some(song) = song {
                    if st.manager.local_data.len() >= SONG_LIMIT {
                        st.manager.add_error = Some("You don't have enough space!".to_owned());
                    } else if st
                        .manager
                        .local_data
                        .iter()
                        .any(|x| song_id(x) == song_id(&song))
                    {
                        st.manager.add_error = Some("You already have this song added!".to_owned());
                    } else {
                        st.manager.local_data.push(song);
                        st.manager.add_open = false;
                        st.manager.add_error = None;
                    }
                } else {
                    st.manager.add_error = Some("Invalid or unsupported music link.".to_owned());
                }
            });
            cx.notify();
            return true;
        }

        if key == VALIDATE_KEY {
            let ok = body["ok"].as_bool() == Some(true);
            SPOTLIGHT.with(|s| {
                let mut st = s.borrow_mut();
                st.manager.pending = false;
                if ok && let Some(imported) = st.manager.pending_import.take() {
                    st.manager.local_data = imported;
                }
            });
            self.put_app_toast(
                if ok {
                    "Imported songs from clipboard!".to_owned()
                } else {
                    "One or more imported songs were invalid.".to_owned()
                },
                ok,
                cx,
            );
            cx.notify();
            return true;
        }

        if let Some(sid_key) = key.strip_prefix(RENDER_PREFIX) {
            let render: Option<RenderSongInfo> =
                serde_json::from_value(body["render"].clone()).ok();
            if let Some(r) = &render
                && let Some(thumb) = &r.thumbnail_url
            {
                self.request_image(thumb.clone(), thumb.clone());
            }
            SPOTLIGHT.with(|s| {
                let mut st = s.borrow_mut();
                st.in_flight_renders.remove(sid_key);
                st.renders.insert(sid_key.to_owned(), render);
            });
            cx.notify();
            return true;
        }

        if key.starts_with(AUDIO_PREFIX) {
            let clip = if body["ok"].as_bool() == Some(true)
                && let Some(b64) = body["b64"].as_str()
                && let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(b64)
            {
                Clip::from_file(bytes).ok().map(Arc::new)
            } else {
                None
            };
            let should_play = SPOTLIGHT.with(|s| {
                let mut st = s.borrow_mut();
                st.in_flight_audios.remove(key);
                st.audios.insert(key.to_owned(), clip.clone());
                st.playing_key.as_deref() == Some(key)
            });
            if should_play && let Some(clip) = clip {
                let eng = voice_player::engine();
                eng.set_volume(preview_volume());
                eng.play(key, clip, 0.0);
            }
            cx.notify();
            return true;
        }

        false
    }

    pub(in crate::ui) fn song_spotlight_should_show_tab(&self, user: Id) -> bool {
        on() && SPOTLIGHT.with(|s| {
            s.borrow()
                .users
                .get(&user)
                .is_some_and(|c| !c.data.is_empty())
        })
    }

    pub(in crate::ui) fn song_spotlight_profile_section(
        &self,
        user: Id,
        sidebar: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !on() {
            return None;
        }
        self.song_spotlight_fetch_user(user, cx);
        let songs = SPOTLIGHT.with(|s| s.borrow().users.get(&user).map(|c| c.data.clone()))?;
        if songs.is_empty() {
            return None;
        }

        if collapse_song_list() {
            return Some(self.song_spotlight_collapsed_card(user, &songs, sidebar, cx));
        }

        let expanded = SPOTLIGHT.with(|s| s.borrow().expanded_profiles.contains(&user));
        let limit = profile_songs_limit();
        let shown: Vec<Song> = if expanded {
            songs.clone()
        } else {
            songs.iter().take(limit).cloned().collect()
        };
        let owned = self
            .stores
            .current_user
            .as_ref()
            .is_some_and(|u| u.id == user);
        let remaining = songs.len().saturating_sub(limit);
        let cards: Vec<AnyElement> = shown
            .iter()
            .enumerate()
            .filter_map(|(i, s)| self.render_song_card(s, i, owned, false, cx))
            .collect();
        if cards.is_empty() {
            return None;
        }

        Some(
            div()
                .w_full()
                .p(px(12.))
                .rounded(px(8.))
                .bg(color("--background-surface-high"))
                .border_1()
                .border_color(color("--border-subtle"))
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_size(px(12.))
                                .font_weight(FontWeight(600.))
                                .text_color(color("--text-muted"))
                                .child("Song Spotlight"),
                        )
                        .when(owned, |d| {
                            d.child(
                                action_chip(
                                    SharedString::from(format!("ss-edit-prof-{user}")),
                                    "Edit",
                                    false,
                                    false,
                                )
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.open_song_spotlight_manager(None, cx);
                                    },
                                )),
                            )
                        }),
                )
                .children(cards)
                .when(!expanded && remaining > 0, |d| {
                    d.child(
                        div()
                            .id(("ss-show-more", user))
                            .cursor_pointer()
                            .text_size(px(12.))
                            .font_weight(FontWeight(500.))
                            .text_color(color("--text-link"))
                            .child(format!("Show {remaining} more"))
                            .on_click(cx.listener(move |_, _, _, cx| {
                                SPOTLIGHT.with(|s| {
                                    s.borrow_mut().expanded_profiles.insert(user);
                                });
                                cx.notify();
                            })),
                    )
                })
                .into_any_element(),
        )
    }

    fn song_spotlight_collapsed_card(
        &self,
        user: Id,
        songs: &[Song],
        _sidebar: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut icons = Vec::new();
        for s in songs.iter().take(4) {
            if let Some(render) = self.song_spotlight_ensure_render(s, cx)
                && let Some(thumb) = render.thumbnail_url
                && let Some(im) = self.images.get(&thumb).cloned()
            {
                icons.push(img(im).size(px(22.)).rounded(px(4.)).into_any_element());
            }
        }
        div()
            .id(("ss-collapsed", user))
            .w_full()
            .p(px(10.))
            .rounded(px(8.))
            .bg(color("--background-surface-high"))
            .border_1()
            .border_color(color("--border-subtle"))
            .cursor_pointer()
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .text_size(px(12.))
                    .font_weight(FontWeight(600.))
                    .text_color(color("--text-strong"))
                    .child("Song Spotlight"),
            )
            .child(div().flex().items_center().gap(px(4.)).children(icons))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.open_full_profile_tab(
                    user,
                    super::super::full_profile::Tab::SongSpotlight,
                    window,
                    cx,
                );
            }))
            .into_any_element()
    }

    pub(in crate::ui) fn song_spotlight_tab_panel(
        &self,
        user: Id,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.song_spotlight_fetch_user(user, cx);
        let songs = SPOTLIGHT
            .with(|s| s.borrow().users.get(&user).map(|c| c.data.clone()))
            .unwrap_or_default();
        let owned = self
            .stores
            .current_user
            .as_ref()
            .is_some_and(|u| u.id == user);
        if songs.is_empty() {
            return div()
                .w_full()
                .pt(px(24.))
                .flex()
                .flex_col()
                .items_center()
                .gap(px(8.))
                .child(
                    div()
                        .text_size(px(15.))
                        .font_weight(FontWeight(600.))
                        .text_color(color("--text-strong"))
                        .child("Looks like there's nothing here!"),
                )
                .when(owned, |d| {
                    d.child(
                        action_chip("ss-tab-edit-empty", "Edit songs", false, false).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.open_song_spotlight_manager(None, cx);
                            }),
                        ),
                    )
                })
                .into_any_element();
        }
        let cards: Vec<AnyElement> = songs
            .iter()
            .enumerate()
            .filter_map(|(i, s)| self.render_song_card(s, i, owned, true, cx))
            .collect();
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(10.))
            .children(cards)
            .into_any_element()
    }

    fn render_song_card(
        &self,
        song: &Song,
        idx: usize,
        owned: bool,
        big: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let render = self.song_spotlight_ensure_render(song, cx)?;
        let list_mode = is_list_layout(song, Some(&render));
        let cover = render
            .thumbnail_url
            .as_ref()
            .and_then(|u| self.images.get(u).cloned());
        let playing_key = SPOTLIGHT.with(|s| s.borrow().playing_key.clone());
        let eng_status = voice_player::engine().status();
        let active_audio = eng_status.playing.then_some(eng_status.key).flatten();
        let single_audio = render.audio.clone();
        let main_audio_url = single_audio
            .as_ref()
            .map(|a| format!("{AUDIO_PREFIX}{}", a.preview_url))
            .or_else(|| {
                render.list.iter().find_map(|e| {
                    e.audio
                        .as_ref()
                        .map(|a| format!("{AUDIO_PREFIX}{}", a.preview_url))
                })
            });
        let is_playing = playing_key.as_ref().is_some_and(|pk| {
            active_audio.as_ref() == Some(pk) && main_audio_url.as_ref() == Some(pk)
        });

        let cover_el = div()
            .size(px(if big { 48. } else { 38. }))
            .flex_none()
            .rounded(px(6.))
            .bg(color("--background-base-low"))
            .overflow_hidden()
            .flex()
            .items_center()
            .justify_center()
            .children(cover.map(|im| img(im).size_full()));
        let tip = format_cover_tooltip(song, &render);
        let cover_wrapped = self.with_tip(
            format!("ss-cover-tip-{idx}-{}", song.id),
            Tip::body(Body::Text(tip.into()), Side::Top),
            cover_el,
            cx,
        );

        let song_clone = song.clone();
        let link_for_open = render.link.clone();
        let play_audio = single_audio
            .clone()
            .or_else(|| render.list.iter().find_map(|e| e.audio.clone()));

        Some(
            div()
                .id(SharedString::from(format!("ss-card-{idx}-{}", song.id)))
                .w_full()
                .p(px(10.))
                .rounded(px(8.))
                .bg(color("--background-base-low"))
                .border_1()
                .border_color(color("--border-subtle"))
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .child(cover_wrapped)
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.))
                                .flex()
                                .flex_col()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.))
                                        .child(
                                            div()
                                                .text_size(px(if big { 14. } else { 13. }))
                                                .font_weight(FontWeight(600.))
                                                .text_color(color("--text-strong"))
                                                .truncate()
                                                .child(render.label.clone()),
                                        )
                                        .when(render.explicit, |d| {
                                            d.child(
                                                div()
                                                    .px(px(4.))
                                                    .rounded(px(3.))
                                                    .bg(color("--background-mod-subtle"))
                                                    .text_size(px(10.))
                                                    .font_weight(FontWeight(700.))
                                                    .text_color(color("--text-muted"))
                                                    .child("E"),
                                            )
                                        }),
                                )
                                .child(
                                    div()
                                        .text_size(px(12.))
                                        .text_color(color("--text-muted"))
                                        .truncate()
                                        .child(render.sublabel.clone()),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.))
                                        .text_color(color("--text-muted"))
                                        .child(service_label(&song.service)),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .when_some(single_audio.as_ref(), |d, a| {
                                    d.child(
                                        div()
                                            .text_size(px(11.))
                                            .text_color(color("--text-muted"))
                                            .child(format_duration_ms(a.duration)),
                                    )
                                })
                                .when_some(play_audio, |d, a| {
                                    d.child(
                                        div()
                                            .id(SharedString::from(format!("ss-play-{idx}")))
                                            .size(px(28.))
                                            .rounded(px(14.))
                                            .bg(color("--brand-500"))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .cursor_pointer()
                                            .child(
                                                svg()
                                                    .path(if is_playing {
                                                        "icons/clips_pause.svg"
                                                    } else {
                                                        "icons/clips_play.svg"
                                                    })
                                                    .size(px(14.))
                                                    .text_color(gpui::white()),
                                            )
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.toggle_preview_audio(&a, cx);
                                            })),
                                    )
                                })
                                .when_some(link_for_open, |d, link| {
                                    d.child(
                                        action_chip(
                                            SharedString::from(format!("ss-open-{idx}")),
                                            "Open",
                                            false,
                                            false,
                                        )
                                        .on_click(
                                            cx.listener(move |_, _, _, cx| {
                                                cx.open_url(&link);
                                            }),
                                        ),
                                    )
                                })
                                .when(!owned, |d| {
                                    let steal = song_clone.clone();
                                    d.child(
                                        action_chip(
                                            SharedString::from(format!("ss-steal-{idx}")),
                                            "Steal",
                                            false,
                                            false,
                                        )
                                        .on_click(
                                            cx.listener(move |this, _, _, cx| {
                                                this.open_song_spotlight_manager(
                                                    Some(steal.clone()),
                                                    cx,
                                                );
                                            }),
                                        ),
                                    )
                                }),
                        ),
                )
                .when(list_mode && !render.list.is_empty(), |d| {
                    let rows: Vec<AnyElement> = render
                        .list
                        .iter()
                        .take(if big { 15 } else { 5 })
                        .enumerate()
                        .map(|(li, entry)| {
                            let ea = entry.audio.clone();
                            let is_row_playing = ea.as_ref().is_some_and(|a| {
                                let ak = format!("{AUDIO_PREFIX}{}", a.preview_url);
                                playing_key.as_ref() == Some(&ak)
                                    && active_audio.as_ref() == Some(&ak)
                            });
                            div()
                                .id(SharedString::from(format!("ss-entry-{idx}-{li}")))
                                .px(px(8.))
                                .py(px(4.))
                                .rounded(px(4.))
                                .when(is_row_playing, |s| s.bg(color("--background-mod-subtle")))
                                .hover(|s| s.bg(color("--background-mod-subtle")))
                                .when(ea.is_some(), |s| s.cursor_pointer())
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(8.))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w(px(0.))
                                        .text_size(px(12.))
                                        .text_color(color("--text-strong"))
                                        .truncate()
                                        .child(format!(
                                            "{}. {} — {}",
                                            li + 1,
                                            entry.label,
                                            entry.sublabel
                                        )),
                                )
                                .when_some(ea, |s, audio| {
                                    let a2 = audio.clone();
                                    s.child(
                                        div()
                                            .text_size(px(11.))
                                            .text_color(color("--text-muted"))
                                            .child(format_duration_ms(audio.duration)),
                                    )
                                    .on_click(cx.listener(
                                        move |this, _, _, cx| {
                                            this.toggle_preview_audio(&a2, cx);
                                        },
                                    ))
                                })
                                .into_any_element()
                        })
                        .collect();
                    d.child(
                        div()
                            .border_t_1()
                            .border_color(color("--border-subtle"))
                            .pt(px(6.))
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .children(rows),
                    )
                })
                .into_any_element(),
        )
    }

    pub(in crate::ui) fn open_song_spotlight_manager(
        &mut self,
        steal: Option<Song>,
        cx: &mut Context<Self>,
    ) {
        if !on() {
            return;
        }
        let me = self.stores.current_user.as_ref().map(|u| u.id);
        let existing = me
            .and_then(|id| SPOTLIGHT.with(|s| s.borrow().users.get(&id).map(|c| c.data.clone())))
            .unwrap_or_default();
        SPOTLIGHT.with(|s| {
            let mut st = s.borrow_mut();
            st.manager.open = true;
            st.manager.add_open = false;
            st.manager.add_error = None;
            st.manager.local_data = existing;
            if let Some(song) = steal
                && !st
                    .manager
                    .local_data
                    .iter()
                    .any(|x| song_id(x) == song_id(&song))
                && st.manager.local_data.len() < SONG_LIMIT
            {
                st.manager.local_data.push(song);
            }
        });
        if let Some(id) = me {
            self.song_spotlight_fetch_user(id, cx);
        }
        cx.notify();
    }

    pub(in crate::ui) fn song_spotlight_settings(&self, cx: &mut Context<Self>) -> AnyElement {
        let enabled = on();
        let authorized = self.song_spotlight_tokens(cx).is_some();
        div()
            .p(px(12.))
            .rounded(px(8.))
            .bg(color("--background-surface-high"))
            .border_1()
            .border_color(color("--border-subtle"))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.))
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
                            .child("Song Spotlight Manager"),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(color("--text-muted"))
                            .child(if authorized {
                                "Manage your profile songs, order, and authorization."
                            } else {
                                "Sign in with Discord OAuth2 to showcase songs on your profile."
                            }),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .when(!authorized, |d| {
                        d.child(
                            action_chip("ss-auth-btn", "Sign in", enabled, !enabled).on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.service_sign_in(
                                        SERVICE,
                                        OAUTH_CLIENT_ID.to_owned(),
                                        OAUTH_REDIRECT_URL.to_owned(),
                                        cx,
                                    );
                                }),
                            ),
                        )
                    })
                    .child(
                        action_chip("ss-open-mgr", "Open Manager", enabled, !enabled).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.open_song_spotlight_manager(None, cx);
                            }),
                        ),
                    ),
            )
            .into_any_element()
    }

    pub(in crate::ui) fn song_spotlight_dialog(
        &mut self,
        _window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (is_open, add_open, local_data, pending, add_error) = SPOTLIGHT.with(|s| {
            let st = s.borrow();
            (
                st.manager.open,
                st.manager.add_open,
                st.manager.local_data.clone(),
                st.manager.pending,
                st.manager.add_error.clone(),
            )
        });
        if !is_open || !on() {
            return None;
        }
        let tokens = self.song_spotlight_tokens(cx);
        let authorized = tokens.is_some();

        let body = if !authorized {
            div()
                .p(px(18.))
                .flex()
                .flex_col()
                .items_center()
                .gap(px(10.))
                .child(
                    div()
                        .text_size(px(13.))
                        .text_color(color("--text-muted"))
                        .child("Sign in to Song Spotlight via Discord OAuth2 to manage songs on your profile."),
                )
                .child(
                    action_chip("ss-modal-signin", "Sign in to Song Spotlight", true, false)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.service_sign_in(
                                SERVICE,
                                OAUTH_CLIENT_ID.to_owned(),
                                OAUTH_REDIRECT_URL.to_owned(),
                                cx,
                            );
                        })),
                )
                .into_any_element()
        } else if add_open {
            let ed = ensure_add_editor(cx);
            div()
                .p(px(16.))
                .flex()
                .flex_col()
                .gap(px(10.))
                .child(
                    div()
                        .text_size(px(13.))
                        .text_color(color("--text-muted"))
                        .child(format!("Supported services: {SUPPORTED_LABELS}")),
                )
                .child(
                    div()
                        .h(px(36.))
                        .px(px(10.))
                        .rounded(px(6.))
                        .bg(color("--input-background-default"))
                        .border_1()
                        .border_color(color("--border-subtle"))
                        .flex()
                        .items_center()
                        .child(ed.clone()),
                )
                .when_some(add_error, |d, e| {
                    d.child(
                        div()
                            .text_size(px(12.))
                            .text_color(color("--text-feedback-critical"))
                            .child(e),
                    )
                })
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap(px(8.))
                        .child(action_chip("ss-add-back", "Back", false, pending).on_click(
                            cx.listener(|_, _, _, cx| {
                                SPOTLIGHT.with(|s| {
                                    s.borrow_mut().manager.add_open = false;
                                });
                                cx.notify();
                            }),
                        ))
                        .child(
                            action_chip("ss-add-confirm", "Add song", true, pending).on_click(
                                cx.listener(move |this, _, _, cx| {
                                    let url = ed.read(cx).text().trim().to_owned();
                                    if url.is_empty() {
                                        return;
                                    }
                                    SPOTLIGHT.with(|s| {
                                        let mut st = s.borrow_mut();
                                        st.manager.pending = true;
                                        st.manager.add_error = None;
                                    });
                                    let _ =
                                        this.requests.send(Request::PluginSongSpotlightResolve {
                                            key: RESOLVE_KEY.to_owned(),
                                            url,
                                        });
                                    cx.notify();
                                }),
                            ),
                        ),
                )
                .into_any_element()
        } else {
            let rows: Vec<AnyElement> = local_data
                .iter()
                .enumerate()
                .map(|(i, s)| {
                    let info = self.song_spotlight_ensure_render(s, cx);
                    let title = info
                        .as_ref()
                        .map(|r| format!("{} — {}", r.label, r.sublabel))
                        .unwrap_or_else(|| song_id(s));
                    div()
                        .p(px(10.))
                        .rounded(px(6.))
                        .bg(color("--background-base-low"))
                        .border_1()
                        .border_color(color("--border-subtle"))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.))
                                .text_size(px(13.))
                                .font_weight(FontWeight(500.))
                                .text_color(color("--text-strong"))
                                .truncate()
                                .child(format!("[{}] {}", service_label(&s.service), title)),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(4.))
                                .when(i > 0, |d| {
                                    d.child(
                                        action_chip(
                                            SharedString::from(format!("ss-up-{i}")),
                                            "Up",
                                            false,
                                            pending,
                                        )
                                        .on_click(
                                            cx.listener(move |_, _, _, cx| {
                                                SPOTLIGHT.with(|st| {
                                                    st.borrow_mut()
                                                        .manager
                                                        .local_data
                                                        .swap(i, i - 1);
                                                });
                                                cx.notify();
                                            }),
                                        ),
                                    )
                                })
                                .when(i + 1 < local_data.len(), |d| {
                                    d.child(
                                        action_chip(
                                            SharedString::from(format!("ss-dn-{i}")),
                                            "Down",
                                            false,
                                            pending,
                                        )
                                        .on_click(
                                            cx.listener(move |_, _, _, cx| {
                                                SPOTLIGHT.with(|st| {
                                                    st.borrow_mut()
                                                        .manager
                                                        .local_data
                                                        .swap(i, i + 1);
                                                });
                                                cx.notify();
                                            }),
                                        ),
                                    )
                                })
                                .child(
                                    action_chip(
                                        SharedString::from(format!("ss-rm-{i}")),
                                        "Remove",
                                        false,
                                        pending,
                                    )
                                    .on_click(cx.listener(
                                        move |_, _, _, cx| {
                                            SPOTLIGHT.with(|st| {
                                                let mut m = st.borrow_mut();
                                                if i < m.manager.local_data.len() {
                                                    m.manager.local_data.remove(i);
                                                }
                                            });
                                            cx.notify();
                                        },
                                    )),
                                ),
                        )
                        .into_any_element()
                })
                .collect();

            div()
                .p(px(16.))
                .flex()
                .flex_col()
                .gap(px(10.))
                .children(rows)
                .when(local_data.len() < SONG_LIMIT, |d| {
                    d.child(
                        action_chip("ss-add-new-btn", "+ Add Song", false, pending).on_click(
                            cx.listener(|_, _, _, cx| {
                                SPOTLIGHT.with(|s| {
                                    let mut st = s.borrow_mut();
                                    st.manager.add_open = true;
                                    st.manager.add_error = None;
                                });
                                cx.notify();
                            }),
                        ),
                    )
                })
                .child(
                    div()
                        .pt(px(6.))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            action_chip("ss-copy-json", "Copy to clipboard", false, pending)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let txt =
                                        serde_json::to_string(&local_data).unwrap_or_default();
                                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(txt));
                                    this.put_app_toast("Copied to clipboard!".to_owned(), true, cx);
                                })),
                        )
                        .child(
                            action_chip("ss-import-json", "Import from clipboard", false, pending)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    let Some(item) = cx.read_from_clipboard() else {
                                        return;
                                    };
                                    let Some(txt) = item.text() else {
                                        return;
                                    };
                                    let Ok(parsed) = serde_json::from_str::<Vec<Song>>(&txt) else {
                                        this.put_app_toast(
                                            "Invalid Song Spotlight JSON in clipboard!".to_owned(),
                                            false,
                                            cx,
                                        );
                                        return;
                                    };
                                    if parsed.len() > SONG_LIMIT {
                                        this.put_app_toast(
                                            "Too many songs in clipboard!".to_owned(),
                                            false,
                                            cx,
                                        );
                                        return;
                                    }
                                    SPOTLIGHT.with(|s| {
                                        let mut st = s.borrow_mut();
                                        st.manager.pending = true;
                                        st.manager.pending_import = Some(parsed.clone());
                                    });
                                    let _ =
                                        this.requests.send(Request::PluginSongSpotlightValidate {
                                            key: VALIDATE_KEY.to_owned(),
                                            songs: parsed,
                                        });
                                    cx.notify();
                                })),
                        )
                        .child(
                            action_chip("ss-sign-out", "Sign out", false, pending).on_click(
                                cx.listener(|this, _, _, cx| {
                                    if let Some(me) =
                                        this.stores.current_user.as_ref().map(|u| u.id)
                                    {
                                        this.service_token_forget(SERVICE, me);
                                    }
                                    SPOTLIGHT.with(|s| s.borrow_mut().manager.open = false);
                                    this.put_app_toast(
                                        "Successfully signed out!".to_owned(),
                                        true,
                                        cx,
                                    );
                                    cx.notify();
                                }),
                            ),
                        )
                        .child(
                            action_chip("ss-delete-all", "Delete songs", false, pending).on_click(
                                cx.listener(|this, _, _, cx| {
                                    if let Some((access, refresh)) = this.song_spotlight_tokens(cx)
                                    {
                                        let _ =
                                            this.requests.send(Request::PluginSongSpotlightHttp {
                                                key: DELETE_KEY.to_owned(),
                                                method: reqwest::Method::DELETE,
                                                path: "api/data".to_owned(),
                                                access,
                                                refresh,
                                                body: None,
                                                if_modified_since: None,
                                                exchange: false,
                                            });
                                    }
                                }),
                            ),
                        ),
                )
                .into_any_element()
        };

        let mut footer_btns = Vec::new();
        if authorized && !add_open {
            footer_btns.push(
                action_chip("ss-save-btn", "Save", true, pending)
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some((access, refresh)) = this.song_spotlight_tokens(cx) {
                            let data = SPOTLIGHT.with(|s| {
                                let mut st = s.borrow_mut();
                                st.manager.pending = true;
                                st.manager.local_data.clone()
                            });
                            let _ = this.requests.send(Request::PluginSongSpotlightHttp {
                                key: SAVE_KEY.to_owned(),
                                method: reqwest::Method::PUT,
                                path: "api/data".to_owned(),
                                access,
                                refresh,
                                body: Some(
                                    serde_json::to_value(&data).unwrap_or(Value::Array(Vec::new())),
                                ),
                                if_modified_since: None,
                                exchange: false,
                            });
                            cx.notify();
                        }
                    }))
                    .into_any_element(),
            );
        }
        footer_btns.push(
            action_chip("ss-mgr-close", "Close", false, false)
                .on_click(cx.listener(|_, _, _, cx| {
                    SPOTLIGHT.with(|s| s.borrow_mut().manager.open = false);
                    cx.notify();
                }))
                .into_any_element(),
        );

        let card = plugin_modal::shell("song-spotlight-modal", 560.)
            .child(plugin_modal::header(
                "Song Spotlight",
                None,
                cx.listener(|_, _, _, cx| {
                    SPOTLIGHT.with(|s| s.borrow_mut().manager.open = false);
                    cx.notify();
                }),
            ))
            .child(body)
            .child(plugin_modal::footer(footer_btns));

        Some(plugin_modal::backdrop(
            "song-spotlight-backdrop",
            card,
            cx.listener(|_, _, _, cx| {
                SPOTLIGHT.with(|s| s.borrow_mut().manager.open = false);
                cx.notify();
            }),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn settings_and_token_encoding_round_trip() {
        let mut s = crate::plugins::State::default();
        s.set_enabled(ID, true);
        s.set_value(ID, "collapseSongList", &json!(true));
        s.set_value(ID, "profileSongsLimit", &json!(3.));
        s.set_value(ID, "previewVolume", &json!(50.));
        assert_eq!(s.value(ID, "collapseSongList"), Value::Bool(true));
        assert_eq!(s.value(ID, "profileSongsLimit").as_f64(), Some(3.0));
        assert_eq!(s.value(ID, "previewVolume").as_f64(), Some(50.0));
        let raw = encode_tokens("acc-1", "ref-2");
        assert_eq!(
            split_tokens(Some(raw)),
            Some(("acc-1".to_owned(), "ref-2".to_owned()))
        );
    }
}
