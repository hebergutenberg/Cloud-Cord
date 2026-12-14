//! PictureInPicture UI hooks (`Vencord/src/plugins/pictureInPicture/index.tsx`):
//! adds a PiP toggle button next to video Download controls and opens a topmost floating PiP window.

use super::super::tooltip::{Side, Tip};
use super::super::{Root, color, icon};
use super::action_chip;
use crate::plugins::picture_in_picture::{ID, should_show_button};
use crate::video_vod::{KEY_PREFIX, LoadStatus, VodPlayer};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, AppContext as _, Bounds, Context, InteractiveElement, IntoElement, ObjectFit,
    ParentElement, Render, StatefulInteractiveElement, Styled, StyledImage as _, TitlebarOptions,
    WeakEntity, Window, WindowBounds, WindowHandle, WindowOptions, div, img, px, rgba, size, svg,
};
use serde_json::Value;
use std::cell::RefCell;
use std::sync::Arc;
use std::time::Duration;

thread_local! {
    static PIP_WINDOW: RefCell<Option<WindowHandle<PiPWindow>>> = const { RefCell::new(None) };
    static PIP_PLAYING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static PIP_SOURCE_KEY: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// Whether the floating PictureInPicture window is currently playing video.
pub(in crate::ui) fn is_playing() -> bool {
    PIP_PLAYING.get()
}

/// Source key of the video currently open in the floating PictureInPicture window, if any.
pub(in crate::ui) fn active_source_key() -> Option<String> {
    PIP_SOURCE_KEY.with(|slot| slot.borrow().clone())
}

pub(in crate::ui) fn on() -> bool {
    !crate::plugins::bypassed() && crate::plugins::with(|s| s.is_on(ID))
}

pub(in crate::ui) fn loop_enabled() -> bool {
    crate::plugins::with(|s| s.value(ID, "loop") != Value::Bool(false))
}

pub(in crate::ui) fn is_visible_for(mime_type: Option<&str>, download_url: Option<&str>) -> bool {
    on() && should_show_button(mime_type, download_url)
}

pub(in crate::ui) struct PiPWindow {
    root: WeakEntity<Root>,
    source_key: String,
    player: VodPlayer,
    volume: f32,
    muted: bool,
    pump_started: bool,
    last_pos: f64,
    retired: Vec<Arc<gpui::RenderImage>>,
    retired_surfaces: Vec<u64>,
}

impl Drop for PiPWindow {
    fn drop(&mut self) {
        self.player.pause();
        PIP_PLAYING.set(false);
        PIP_SOURCE_KEY.with(|slot| {
            if slot.borrow().as_deref() == Some(self.source_key.as_str()) {
                *slot.borrow_mut() = None;
            }
        });
        PIP_WINDOW.with(|slot| *slot.borrow_mut() = None);
    }
}

impl PiPWindow {
    fn drain_retired(&mut self, window: &mut Window) {
        for old in self.retired.drain(..) {
            let _ = window.drop_image(old);
        }
        #[cfg(windows)]
        for surface in self.retired_surfaces.drain(..) {
            window.drop_nv12_surface(surface);
        }
        #[cfg(not(windows))]
        self.retired_surfaces.clear();
    }

    fn release_resources(&mut self, window: &mut Window) {
        self.player.pause();
        let (images, surfaces) = self.player.take_all_images();
        self.retired.extend(images);
        self.retired_surfaces.extend(surfaces);
        self.drain_retired(window);
    }

    fn close_and_restore(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let pos = self.last_pos;
        self.release_resources(window);
        PIP_PLAYING.set(false);
        let src_key = self.source_key.clone();
        if let Some(root) = self.root.upgrade() {
            root.update(cx, |this, cx| {
                this.resume_from_video_pip(&src_key, pos, cx);
                this.update_power_mode(cx);
            });
        }
        PIP_SOURCE_KEY.with(|slot| {
            if slot.borrow().as_deref() == Some(src_key.as_str()) {
                *slot.borrow_mut() = None;
            }
        });
        PIP_WINDOW.with(|slot| *slot.borrow_mut() = None);
        window.remove_window();
    }

    fn ensure_frame_pump(&mut self, cx: &mut Context<Self>) {
        if self.pump_started {
            return;
        }
        self.pump_started = true;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(16))
                    .await;
                let keep = this
                    .update(cx, |win, cx| {
                        let tick = win.player.tick();
                        win.last_pos = tick.position;
                        if !tick.retired.is_empty() {
                            win.retired.extend(tick.retired);
                        }
                        if !tick.retired_surfaces.is_empty() {
                            win.retired_surfaces.extend(tick.retired_surfaces);
                        }
                        if tick.ended && loop_enabled() {
                            win.player.seek(0.0);
                            win.player.play(win.volume, win.muted);
                        }
                        let playing_now = tick.playing || (tick.ended && loop_enabled());
                        if PIP_PLAYING.replace(playing_now) != playing_now
                            && let Some(root) = win.root.upgrade()
                        {
                            root.read(cx).update_power_mode(cx);
                        }
                        if tick.playing
                            || matches!(tick.status, LoadStatus::Loading | LoadStatus::Idle)
                        {
                            cx.notify();
                        }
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

impl Render for PiPWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.ensure_frame_pump(cx);
        self.drain_retired(window);
        let tick = self.player.tick();
        self.last_pos = tick.position;
        for old in tick.retired {
            let _ = window.drop_image(old);
        }
        #[cfg(windows)]
        for surface in tick.retired_surfaces {
            window.drop_nv12_surface(surface);
        }
        if tick.ended && loop_enabled() {
            self.player.seek(0.0);
            self.player.play(self.volume, self.muted);
        }
        let playing = tick.playing || (tick.ended && loop_enabled());
        PIP_PLAYING.set(playing);
        let muted = self.muted;
        let looping = loop_enabled();

        div()
            .id("pip-video-window")
            .size_full()
            .relative()
            .bg(gpui::black())
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(gpui::MouseButton::Left, |_, window, _| {
                window.start_window_move();
            })
            .children(tick.frame.map(|frame| match frame {
                crate::video_vod::VodFrame::Image(image) => img(image)
                    .size_full()
                    .object_fit(ObjectFit::Contain)
                    .into_any_element(),
                #[cfg(windows)]
                crate::video_vod::VodFrame::Nv12(nv12) => {
                    Root::video_nv12_view(nv12).size_full().into_any_element()
                }
            }))
            .when(matches!(tick.status, LoadStatus::Loading), |this| {
                this.child(
                    div()
                        .text_size(px(12.))
                        .text_color(gpui::white())
                        .child("Loading video..."),
                )
            })
            .child(
                div()
                    .absolute()
                    .top(px(8.))
                    .left(px(8.))
                    .right(px(8.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(6.))
                    .child(
                        div()
                            .px(px(8.))
                            .py(px(3.))
                            .rounded(px(4.))
                            .bg(rgba(0x00000099))
                            .text_size(px(11.))
                            .text_color(gpui::white())
                            .child(if looping { "PiP • Loop" } else { "PiP" }),
                    )
                    .child(
                        action_chip("pip-close-btn", "Close", false, false)
                            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| {
                                cx.stop_propagation();
                            })
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.close_and_restore(window, cx);
                            })),
                    ),
            )
            .child(
                div()
                    .absolute()
                    .bottom(px(8.))
                    .left(px(8.))
                    .right(px(8.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(6.))
                    .child(
                        div()
                            .id("pip-play-pause")
                            .px(px(8.))
                            .h(px(26.))
                            .rounded(px(4.))
                            .bg(rgba(0x000000aa))
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .cursor_pointer()
                            .text_size(px(11.))
                            .text_color(gpui::white())
                            .child(
                                svg()
                                    .path(if playing {
                                        "icons/clips_pause.svg"
                                    } else {
                                        "icons/clips_play.svg"
                                    })
                                    .size(px(14.)),
                            )
                            .child(if playing { "Pause" } else { "Play" })
                            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| {
                                cx.stop_propagation()
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                if this.player.playing() {
                                    this.player.pause();
                                } else {
                                    this.player.play(this.volume, this.muted);
                                }
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .id("pip-mute-btn")
                            .px(px(8.))
                            .h(px(26.))
                            .rounded(px(4.))
                            .bg(rgba(0x000000aa))
                            .flex()
                            .items_center()
                            .cursor_pointer()
                            .text_size(px(11.))
                            .text_color(gpui::white())
                            .child(if muted { "Unmute" } else { "Mute" })
                            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| {
                                cx.stop_propagation()
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.muted = !this.muted;
                                this.player.set_audio_output(this.volume, this.muted);
                                cx.notify();
                            })),
                    ),
            )
            .into_any_element()
    }
}

pub(in crate::ui) struct PipButtonSpec {
    pub id_suffix: String,
    pub video_key: String,
    pub src: String,
    pub aspect_size: (u32, u32),
    pub mime_type: Option<String>,
    pub icon_size: f32,
    pub btn_size: f32,
    pub white_tint: bool,
}

impl Root {
    /// PiP icon button rendered inside video attachment action bars and DVP control bars.
    pub(in crate::ui) fn picture_in_picture_button(
        &self,
        spec: PipButtonSpec,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let PipButtonSpec {
            id_suffix,
            video_key,
            src,
            aspect_size,
            mime_type,
            icon_size,
            btn_size,
            white_tint,
        } = spec;
        if !is_visible_for(mime_type.as_deref(), Some(&src)) {
            return None;
        }
        let tint = if white_tint {
            "--white"
        } else {
            "--interactive-text-default"
        };
        let btn = div()
            .id(gpui::SharedString::from(format!("vp-pip-{id_suffix}")))
            .size(px(btn_size))
            .rounded(px(4.))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .text_color(color(tint))
            .hover(|s| {
                s.bg(if white_tint {
                    rgba(0xffffff1a)
                } else {
                    color("--interactive-background-hover")
                })
            })
            .child(icon("plugin_pip", icon_size, tint))
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.open_video_pip(video_key.clone(), src.clone(), aspect_size, window, cx);
            }));
        Some(
            self.with_tip(
                format!("vp-pip-tip-{id_suffix}"),
                Tip::text("Toggle Picture in Picture", Side::Top),
                btn,
                cx,
            )
            .into_any_element(),
        )
    }

    pub(in crate::ui) fn open_video_pip(
        &mut self,
        video_key: String,
        src: String,
        aspect_size: (u32, u32),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(existing) = PIP_WINDOW.with(|slot| slot.borrow_mut().take()) {
            let _ = existing.update(cx, |pip, win, _| {
                pip.release_resources(win);
                win.remove_window();
            });
        }

        let (start_pos, volume, muted, preloaded) = {
            let mut hub = self.video_hub.borrow_mut();
            let pos = hub.entries_pos_and_pause(&video_key).unwrap_or(0.0);
            let (v, m) = hub.audio_settings();
            let pre = hub.preloaded_bytes(&src);
            (pos, v, m, pre)
        };

        let aspect = (aspect_size.0.max(1) as f32) / (aspect_size.1.max(1) as f32);
        let pip_w = 420.0f32;
        let pip_h = (pip_w / aspect.clamp(0.4, 2.5)).clamp(180.0, 420.0);
        let pip_key = format!("{KEY_PREFIX}pip:{video_key}");
        let fallback_luid = window.gpu_adapter_luid();

        let bounds = Bounds::centered(None, size(px(pip_w), px(pip_h)), cx);
        let root_weak = cx.entity().downgrade();
        let pip_source_key = video_key.clone();
        let handle = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some("Picture in Picture".into()),
                    appears_transparent: true,
                    traffic_light_position: None,
                }),
                focus: true,
                is_resizable: true,
                ..WindowOptions::default()
            },
            move |win, cx| {
                crate::autostart::set_topmost(win, true);
                let mut player = VodPlayer::new(pip_key, src.clone(), preloaded);
                player.set_gpu_adapter_luid(win.gpu_adapter_luid().or(fallback_luid));
                player.start_load();
                if start_pos > 0.05 {
                    player.seek(start_pos);
                }
                player.play(volume, muted);
                cx.new(|_| PiPWindow {
                    root: root_weak,
                    source_key: video_key,
                    player,
                    volume,
                    muted,
                    pump_started: false,
                    last_pos: start_pos,
                    retired: Vec::new(),
                    retired_surfaces: Vec::new(),
                })
            },
        );
        if let Ok(h) = handle {
            PIP_WINDOW.with(|slot| *slot.borrow_mut() = Some(h));
            PIP_SOURCE_KEY.with(|slot| *slot.borrow_mut() = Some(pip_source_key));
            PIP_PLAYING.set(true);
            self.update_power_mode(cx);
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn off_and_loop_setting_behave_as_expected() {
        let mut s = crate::plugins::State::default();
        assert!(!s.is_on(ID));
        s.set_enabled(ID, true);
        assert!(s.value(ID, "loop") != Value::Bool(false));
        s.set_value(ID, "loop", &json!(false));
        assert_eq!(s.value(ID, "loop"), Value::Bool(false));
    }
}
