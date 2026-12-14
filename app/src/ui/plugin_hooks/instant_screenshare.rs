//! InstantScreenshare (Equicord `src/equicordplugins/instantScreenshare`, GPL-3.0-or-later):
//! auto-shares the configured screen, window, or video device when joining a voice call,
//! plus a keybind toggle and settings card source picker.

use super::super::go_live::{Account, Prefs, settings_for};
use super::super::{Root, color};
use crate::plugins::State;
use crate::plugins::instant_screenshare::{
    MediaChoice, camera_key, channel_allows_stream, join_audio_toggles, load_saved_media,
    resolve_media, save_media, screen_key,
};
use dc_media::camera::CameraDevice;
use dc_media::screen::Source;
use dc_state::permissions::{ADMINISTRATOR, STREAM, member_channel_permissions};
use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::*, px,
};
use serde_json::Value;
use std::cell::RefCell;

const ID: &str = "InstantScreenshare";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Settings {
    include_video_devices: bool,
    auto_mute: bool,
    auto_deafen: bool,
    instant_screenshare: bool,
    keybind_screenshare: bool,
    focus_discord: bool,
    toolbox_management: bool,
}

#[derive(Default)]
struct UiState {
    has_streamed: bool,
    loading: bool,
    screens: Vec<Source>,
    cameras: Vec<CameraDevice>,
    fetched: bool,
}

thread_local! {
    static STATE: RefCell<UiState> = RefCell::new(UiState::default());
}

pub(super) fn read(state: &State) -> Option<Settings> {
    if !state.is_on(ID) {
        return None;
    }
    let flag = |key: &str| state.value(ID, key) == Value::Bool(true);
    Some(Settings {
        include_video_devices: flag("includeVideoDevices"),
        auto_mute: flag("autoMute"),
        auto_deafen: flag("autoDeafen"),
        instant_screenshare: flag("instantScreenshare"),
        keybind_screenshare: flag("keybindScreenshare"),
        focus_discord: flag("focusDiscord"),
        toolbox_management: flag("toolboxManagement"),
    })
}

fn current() -> Option<Settings> {
    if crate::plugins::bypassed() {
        return None;
    }
    crate::plugins::with(read)
}

pub(in crate::ui) fn instant_screenshare_keybind_on() -> bool {
    !crate::plugins::bypassed() && crate::plugins::with(keybind_on_in)
}

pub(super) fn keybind_on_in(state: &State) -> bool {
    read(state).is_some_and(|s| s.keybind_screenshare)
}

fn enumerate_media(include_video: bool) -> (Vec<Source>, Vec<CameraDevice>) {
    let screens = if cfg!(feature = "capture") {
        Vec::new()
    } else {
        dc_media::screen::sources().unwrap_or_default()
    };
    let cameras = if !include_video || cfg!(feature = "capture") {
        Vec::new()
    } else {
        dc_voice::camera_devices()
    };
    (screens, cameras)
}

impl Root {
    /// Resets per-call auto-stream state when leaving or switching voice channels.
    pub(in crate::ui) fn instant_screenshare_on_voice_end(&mut self) {
        STATE.with(|s| s.borrow_mut().has_streamed = false);
    }

    /// Fires once per voice channel join once RTC establishes so `STREAM_CREATE` is accepted.
    pub(in crate::ui) fn instant_screenshare_on_voice_connect(
        &mut self,
        first_connect: bool,
        cx: &mut Context<Self>,
    ) {
        if !first_connect {
            return;
        }
        let Some(settings) = current() else {
            return;
        };
        if !settings.instant_screenshare || !settings.toolbox_management {
            return;
        }
        let already = STATE.with(|s| {
            let mut st = s.borrow_mut();
            let prev = st.has_streamed;
            st.has_streamed = true;
            prev
        });
        if already {
            return;
        }
        crate::plugins::note(ID);
        self.trigger_instant_screenshare(settings, true, cx);
    }

    /// Fires on the `"INSTANT_SCREEN_SHARE"` keybind.
    pub(in crate::ui) fn instant_screenshare_keybind_trigger(&mut self, cx: &mut Context<Self>) {
        let Some(settings) = current() else {
            return;
        };
        if !settings.keybind_screenshare {
            return;
        }
        if settings.focus_discord && !self.notification_focused {
            return;
        }
        crate::plugins::note(ID);
        if self.video.sending_stream_key().is_some() {
            self.stream_stop(cx);
            return;
        }
        self.trigger_instant_screenshare(settings, false, cx);
    }

    fn trigger_instant_screenshare(
        &mut self,
        settings: Settings,
        instant: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(call) = &self.call else {
            return;
        };
        let (guild_id, channel_id) = (call.guild, call.channel);
        let is_dm = guild_id == 0;
        let (is_stage, has_stream) = if is_dm {
            (false, true)
        } else {
            let Some(guild) = self.stores.guild(guild_id) else {
                return;
            };
            let Some(channel) = guild.channels.iter().find(|c| c.id == channel_id) else {
                return;
            };
            let is_stage = channel.kind.as_u64() == 13;
            let me = self.stores.current_user.as_ref().map(|u| u.id);
            let has_stream = match me {
                Some(me) => {
                    let roles = self
                        .stores
                        .members
                        .get(guild.id, me)
                        .map(|m| m.roles.as_slice())
                        .unwrap_or(&guild.my_roles);
                    let perms = member_channel_permissions(guild, channel, me, roles);
                    (perms & (ADMINISTRATOR | STREAM)) != 0
                }
                None => false,
            };
            (is_stage, has_stream)
        };
        if !channel_allows_stream(is_stage, is_dm, has_stream) {
            return;
        }

        let (deaf, mute) = join_audio_toggles(
            settings.auto_deafen,
            settings.auto_mute,
            self.self_deaf,
            self.self_mute,
            instant,
        );
        if deaf {
            self.toggle_self_deaf(cx);
        } else if mute {
            self.toggle_self_mute(cx);
        }

        let include_video = settings.include_video_devices;
        let saved = load_saved_media();
        cx.spawn(async move |this, cx| {
            let (screens, cameras) = cx
                .background_executor()
                .spawn(async move { enumerate_media(include_video) })
                .await;
            let _ = this.update(cx, |root, cx| {
                let Some((resolved_key, choice)) =
                    resolve_media(&saved, include_video, &screens, &cameras)
                else {
                    return;
                };
                if resolved_key != saved {
                    save_media(&resolved_key);
                }
                match choice {
                    MediaChoice::Screen(source) => {
                        if let Some(live) = root.video.sending_stream_key() {
                            root.stream_stop_key(live, cx);
                            return;
                        }
                        let account: Account = root.stream_account();
                        let prefs = Prefs::load();
                        let (_, resolution, fps) = prefs.start_choice(account);
                        let Some((screen_settings, res_used, fps_used)) =
                            settings_for(&source, resolution, fps, prefs.sound)
                        else {
                            return;
                        };
                        root.stream_start(
                            dc_voice::StreamSource::Screen(screen_settings),
                            super::super::voice_video::Started {
                                name: source.name.clone(),
                                info: source,
                                quality: (res_used, fps_used),
                                icon: None,
                            },
                            cx,
                        );
                    }
                    MediaChoice::Camera(device) => {
                        if let Some(call) = &root.call
                            && !call.controls.camera_wanted()
                        {
                            call.controls.set_camera(Some(device.id));
                            cx.notify();
                        }
                    }
                }
            });
        })
        .detach();
    }

    fn refresh_instant_screenshare_sources(&self, include_video: bool, cx: &mut Context<Self>) {
        let should_fetch = STATE.with(|s| {
            let mut st = s.borrow_mut();
            if st.loading {
                false
            } else {
                st.loading = true;
                true
            }
        });
        if !should_fetch {
            return;
        }
        cx.spawn(async move |this, cx| {
            let (screens, cameras) = cx
                .background_executor()
                .spawn(async move { enumerate_media(include_video) })
                .await;
            STATE.with(|s| {
                let mut st = s.borrow_mut();
                st.screens = screens;
                st.cameras = cameras;
                st.loading = false;
                st.fetched = true;
            });
            let _ = this.update(cx, |_, cx| cx.notify());
        })
        .detach();
    }

    /// Custom source picker section rendered inside InstantScreenshare's settings card.
    pub(in crate::ui) fn instant_screenshare_settings(&self, cx: &mut Context<Self>) -> AnyElement {
        let include_video = crate::plugins::with(|state| {
            state.value(ID, "includeVideoDevices") == Value::Bool(true)
        });
        let (loading, fetched, screens, cameras) = STATE.with(|s| {
            let st = s.borrow();
            (
                st.loading,
                st.fetched,
                st.screens.clone(),
                st.cameras.clone(),
            )
        });
        if !fetched && !loading {
            self.refresh_instant_screenshare_sources(include_video, cx);
        }
        let saved = load_saved_media();
        let active_key = resolve_media(&saved, include_video, &screens, &cameras)
            .map(|(k, _)| k)
            .unwrap_or(saved);

        let mut list = div().flex().flex_col().gap(px(6.));
        if loading && !fetched {
            list = list.child(
                div()
                    .text_size(px(13.))
                    .text_color(color("--text-muted"))
                    .child("Loading media sources..."),
            );
        } else if screens.is_empty() && (!include_video || cameras.is_empty()) {
            list = list.child(
                div()
                    .text_size(px(13.))
                    .text_color(color("--text-muted"))
                    .child("No media sources found."),
            );
        } else {
            for (idx, source) in screens.iter().enumerate() {
                let key = screen_key(source.id);
                let selected = active_key == key;
                let pick_key = key.clone();
                list = list.child(
                    div()
                        .id(SharedString::from(format!("instant-screen-opt-{idx}")))
                        .px(px(10.))
                        .py(px(8.))
                        .rounded(px(6.))
                        .border_1()
                        .border_color(color(if selected {
                            "--control-primary-background-default"
                        } else {
                            "--border-subtle"
                        }))
                        .bg(color(if selected {
                            "--background-mod-subtle"
                        } else {
                            "--background-surface-high"
                        }))
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .justify_between()
                        .text_size(px(13.))
                        .text_color(color("--text-strong"))
                        .child(source.name.clone())
                        .when(selected, |this| {
                            this.child(
                                div()
                                    .text_size(px(11.))
                                    .font_weight(FontWeight(600.))
                                    .text_color(color("--text-brand"))
                                    .child("Selected"),
                            )
                        })
                        .on_click(cx.listener(move |_, _, _, cx| {
                            save_media(&pick_key);
                            cx.notify();
                        })),
                );
            }
            if include_video {
                for (idx, device) in cameras.iter().enumerate() {
                    let key = camera_key(&device.id);
                    let selected = active_key == key;
                    let pick_key = key.clone();
                    list = list.child(
                        div()
                            .id(SharedString::from(format!("instant-cam-opt-{idx}")))
                            .px(px(10.))
                            .py(px(8.))
                            .rounded(px(6.))
                            .border_1()
                            .border_color(color(if selected {
                                "--control-primary-background-default"
                            } else {
                                "--border-subtle"
                            }))
                            .bg(color(if selected {
                                "--background-mod-subtle"
                            } else {
                                "--background-surface-high"
                            }))
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .justify_between()
                            .text_size(px(13.))
                            .text_color(color("--text-strong"))
                            .child(format!("Camera: {}", device.name))
                            .when(selected, |this| {
                                this.child(
                                    div()
                                        .text_size(px(11.))
                                        .font_weight(FontWeight(600.))
                                        .text_color(color("--text-brand"))
                                        .child("Selected"),
                                )
                            })
                            .on_click(cx.listener(move |_, _, _, cx| {
                                save_media(&pick_key);
                                cx.notify();
                            })),
                    );
                }
            }
        }

        div()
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
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(
                                div()
                                    .text_size(px(15.))
                                    .font_weight(FontWeight(600.))
                                    .text_color(color("--text-strong"))
                                    .child("Media source to stream"),
                            )
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .text_color(color("--text-subtle"))
                                    .child("Resets to main screen if not found"),
                            ),
                    )
                    .child(
                        div()
                            .id("instant-screenshare-refresh")
                            .px(px(12.))
                            .h(px(30.))
                            .rounded(px(6.))
                            .flex()
                            .items_center()
                            .cursor_pointer()
                            .bg(color("--control-secondary-background-default"))
                            .hover(|s| s.bg(color("--control-secondary-background-hover")))
                            .text_size(px(13.))
                            .font_weight(FontWeight(500.))
                            .text_color(color("--text-strong"))
                            .child(if loading { "Refreshing..." } else { "Refresh" })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.refresh_instant_screenshare_sources(include_video, cx);
                            })),
                    ),
            )
            .child(list)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn auto_start_on_in(state: &State) -> bool {
        read(state).is_some_and(|s| s.instant_screenshare && s.toolbox_management)
    }

    #[test]
    fn off_state_keeps_auto_start_and_keybind_disabled() {
        let off = State::default();
        assert!(!keybind_on_in(&off));
        assert!(!auto_start_on_in(&off));

        let mut on = State::default();
        on.set_enabled(ID, true);
        assert!(!keybind_on_in(&on));
        assert!(auto_start_on_in(&on));
        on.set_value(ID, "keybindScreenshare", &serde_json::json!(true));
        assert!(keybind_on_in(&on));
        on.set_value(ID, "toolboxManagement", &serde_json::json!(false));
        assert!(!auto_start_on_in(&on));
    }
}
