//! The volume control at the right of the call tray (`renderBottomRight` of module 540462, modules 821747 and 20504):
//! shown while a tile of someone else is focused. The speaker mutes and unmutes that person, or their stream when
//! the tile is a stream; while the pointer is over it a vertical bar above sets the level, 0 to 200 percent, and
//! hides 150 ms after the pointer leaves.
//!
//! `volumeButtonSlider_QlL4f-` sits 16px above the button and `volumeSlider_hbKzX7` lifts it 16px more; the bar is
//! the media bar of the voice message player (`mediaBarInteractionVolume_s1cr3c`: 14 by 88, an 8px padding round a
//! 6 by 72 rail).

use super::audio_menu::{slider_to_volume, volume_to_slider};
use super::video_tiles::TileKind;
use super::voice_message::position_of;
use super::{Root, color, icon};
use gpui::{
    AnyElement, Bounds, Context, DispatchPhase, IntoElement, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, canvas, div, fill, point, prelude::*, px, size,
};
use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

/// Delay before the volume slider closes after the pointer leaves both the speaker button and slider popout
/// (`_hoverTimeout`, module 20504).
const HIDE_DELAY: Duration = Duration::from_millis(150);

/// `maxValue` on the desktop client (200), or more with the VolumeBooster plugin (`plugin_hooks.rs`).
fn max() -> f32 {
    super::plugin_hooks::user_volume_max() as f32
}

#[derive(Default)]
pub(super) struct State {
    /// The pointer is over the speaker button.
    over_btn: bool,
    /// The pointer is over the zero-gap hover bridge or vertical slider popout above the button.
    over_pop: bool,
    /// Whether the vertical slider popout is currently shown (stays true across the 150 ms leave grace).
    volume_open: bool,
    /// Generation counter for pending hide timers so re-entering cancels older timers cleanly.
    hide_gen: u64,
    dragging: bool,
    /// A stream's level while its bar is dragged (the owner, the percent, muted): stored once, when the drag ends.
    live: Option<(u64, f32, bool)>,
    /// Where the rail was painted.
    track: Rc<Cell<Bounds<Pixels>>>,
}

impl State {
    pub(super) fn over(&self) -> bool {
        self.over_btn || self.over_pop
    }

    pub(super) fn holds_idle(&self) -> bool {
        self.over() || self.dragging
    }

    fn set_btn_hover(&mut self, inside: bool) -> Option<u64> {
        self.over_btn = inside;
        self.update_hover()
    }

    fn set_pop_hover(&mut self, inside: bool) -> Option<u64> {
        self.over_pop = inside;
        self.update_hover()
    }

    fn update_hover(&mut self) -> Option<u64> {
        self.hide_gen = self.hide_gen.wrapping_add(1);
        if self.over() {
            self.volume_open = true;
            None
        } else if self.volume_open && !self.dragging {
            Some(self.hide_gen)
        } else {
            None
        }
    }

    fn request_hide_after_drag(&mut self) -> Option<u64> {
        if self.over() || !self.volume_open {
            None
        } else {
            self.hide_gen = self.hide_gen.wrapping_add(1);
            Some(self.hide_gen)
        }
    }

    fn finish_hide_if_idle(&mut self, epoch: u64) -> bool {
        if self.hide_gen == epoch && !self.over() && !self.dragging && self.volume_open {
            self.volume_open = false;
            true
        } else {
            false
        }
    }

    /// Clears hover/open state when the volume button unmounts so call idle cannot stay held forever.
    pub(super) fn clear_hover(&mut self) {
        if self.over_btn || self.over_pop || self.volume_open {
            self.over_btn = false;
            self.over_pop = false;
            self.volume_open = false;
            self.hide_gen = self.hide_gen.wrapping_add(1);
        }
    }
}

/// The glyph of module 20504: `VoiceX` at the minimum or muted, `VoiceLow` under half, `VoiceNormal` above.
fn glyph(position: f32, muted: bool) -> &'static str {
    if muted || position <= 0. {
        "vm_voice_x"
    } else if position < 0.5 {
        "vm_voice_low"
    } else {
        "sound_speaker"
    }
}

/// Whether the bottom-right call volume control (`renderBottomRight` of module 540462) should target a tile.
/// `selectedParticipant` is strictly `null` in DM voice-only mode (`guild == 0 && !video`), never targets the local
/// user, and ignores ended streams.
fn resolve_target(
    guild: u64,
    dm_video: bool,
    focus: Option<(u64, TileKind)>,
    ended_stream_owner: Option<u64>,
    me: Option<u64>,
) -> Option<(u64, bool)> {
    if guild == 0 && !dm_video {
        return None;
    }
    let (user, kind) = focus?;
    if kind == TileKind::Stream && ended_stream_owner == Some(user) {
        return None;
    }
    (Some(user) != me).then_some((user, kind == TileKind::Stream))
}

impl Root {
    /// The focused tile of someone else: the user and whether the tile is their stream.
    pub(super) fn call_volume_target(&self) -> Option<(u64, bool)> {
        let (guild, _) = self.vv.shown_call;
        let ended_owner = self.video.ended_focus.map(|ended| ended.owner());
        let me = self.stores.current_user.as_ref().map(|me| me.id);
        resolve_target(guild, self.dmc.video, self.vv.focus.tile, ended_owner, me)
    }

    fn schedule_call_volume_hide(&self, epoch: u64, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(HIDE_DELAY).await;
            let _ = this.update(cx, |this, cx| {
                if this.call_volume.finish_hide_if_idle(epoch) {
                    this.watch_call_idle(cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The level in percent (100 is unity) and whether the target is muted here.
    fn call_volume_level(&self, user: u64, stream: bool) -> (f32, bool) {
        if stream {
            match self.call_volume.live {
                Some((owner, percent, muted)) if owner == user => (percent, muted),
                _ => (
                    super::stream_volume::percent(user),
                    super::stream_volume::muted(user),
                ),
            }
        } else {
            let (factor, muted) = self.context.mix.get(&user).copied().unwrap_or((1., false));
            (factor * 100., muted)
        }
    }

    /// A drag that ended, or was cut short: its last level is stored.
    pub(super) fn call_volume_drag_end(&mut self) {
        self.call_volume.dragging = false;
        if let Some((owner, percent, muted)) = self.call_volume.live.take() {
            super::stream_volume::set_percent(owner, percent);
            if super::stream_volume::muted(owner) != muted {
                super::stream_volume::set_muted(owner, muted);
            }
            self.apply_stream_volume(owner);
        }
    }

    /// The drags of the call view end with the button, wherever it was let go.
    pub(super) fn call_drags_end(&mut self) {
        if self.call_volume.dragging || self.call_volume.live.is_some() {
            self.call_volume_drag_end();
        }
        self.stream_zoom.release();
    }

    fn call_volume_set(&mut self, user: u64, stream: bool, percent: f32, muted: bool) {
        if stream && self.call_volume.dragging {
            // Storage is written once at the end of the drag; the mix follows the pointer.
            self.call_volume.live = Some((user, percent, muted));
            if let Some(call) = &self.call {
                call.controls
                    .hub()
                    .set_stream_volume(user, if muted { 0. } else { percent / 100. });
            }
            return;
        }
        if stream {
            super::stream_volume::set_percent(user, percent);
            super::stream_volume::set_muted(user, muted);
            self.apply_stream_volume(user);
        } else {
            self.set_user_mix(user, percent / 100., muted);
        }
    }

    /// A press or drag on the bar at `y`: the level under the pointer; a level above zero unmutes.
    fn call_volume_drag_to(&mut self, y: Pixels, cx: &mut Context<Self>) {
        let Some((user, stream)) = self.call_volume_target() else {
            return;
        };
        let position = position_of(y, self.call_volume.track.get());
        let percent = slider_to_volume(position * max());
        let (_, muted) = self.call_volume_level(user, stream);
        self.call_volume_set(user, stream, percent, muted && percent <= 0.);
        cx.notify();
    }

    /// The control, or nothing while no tile of someone else is focused.
    pub(super) fn call_volume_control(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (user, stream) = self.call_volume_target()?;
        let (percent, muted) = self.call_volume_level(user, stream);
        let position = if muted {
            0.
        } else {
            (volume_to_slider(percent) / max()).clamp(0., 1.)
        };
        let state = &self.call_volume;
        let open = state.volume_open || state.over() || state.dragging;
        let button = div()
            .id("call-volume")
            .size(px(24.))
            .cursor_pointer()
            .on_hover(cx.listener(|this, inside: &bool, _, cx| {
                if let Some(epoch) = this.call_volume.set_btn_hover(*inside) {
                    this.schedule_call_volume_hide(epoch, cx);
                }
                if !this.call_volume.holds_idle() {
                    this.watch_call_idle(cx);
                }
                cx.notify();
            }))
            .on_click(cx.listener(move |this, _, _, cx| {
                let (percent, muted) = this.call_volume_level(user, stream);
                this.call_volume_set(user, stream, percent, !muted);
                cx.notify();
            }))
            .child(icon(
                glyph(position, muted),
                24.,
                "--interactive-icon-default",
            ));
        let weak = cx.entity().downgrade();
        let track = state.track.clone();
        let dragging = state.dragging;
        // `volumeButtonSlider_QlL4f-` sits 16px above the button and `volumeSlider_hbKzX7` lifts it 16px more (32px gap).
        // In GPUI `on_hover` tracks each element's own layout bounds (not overflowing absolute children), so wrap the
        // 14x88 pill in a zero-gap, occluding 36px-wide bridge anchored right at the top of the 24x24 speaker button.
        let bar = div()
            .id("call-volume-bar")
            .w(px(14.))
            .h(px(88.))
            .rounded(px(8.))
            .bg(color("--opacity-black-68"))
            .cursor_pointer()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    this.call_volume.dragging = true;
                    this.call_volume.volume_open = true;
                    this.call_volume_drag_to(event.position.y, cx);
                    cx.stop_propagation();
                }),
            )
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(
                canvas(
                    |_, _, _| {},
                    move |bounds, (), window, _| {
                        let rail = Bounds::new(
                            point(bounds.origin.x + px(4.), bounds.origin.y + px(8.)),
                            size(px(6.), bounds.size.height - px(16.)),
                        );
                        track.set(rail);
                        if dragging {
                            let moved = weak.clone();
                            window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                                if phase != DispatchPhase::Capture {
                                    return;
                                }
                                let _ = moved.update(cx, |this, cx| {
                                    this.call_volume_drag_to(event.position.y, cx);
                                });
                            });
                            let released = weak.clone();
                            window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                                if phase != DispatchPhase::Capture {
                                    return;
                                }
                                let _ = released.update(cx, |this, cx| {
                                    this.call_volume_drag_end();
                                    if let Some(epoch) = this.call_volume.request_hide_after_drag()
                                    {
                                        this.schedule_call_volume_hide(epoch, cx);
                                    }
                                    if !this.call_volume.holds_idle() {
                                        this.watch_call_idle(cx);
                                    }
                                    cx.notify();
                                });
                            });
                        }
                        // `mediaBarWrapperVolume_s1cr3c`: `--primary-300` at 30%; the progress is `--brand-500`.
                        let mut back = color("--primary-300");
                        back.a *= 0.3;
                        window.paint_quad(fill(rail, back).corner_radii(px(3.)));
                        let filled = rail.size.height * position;
                        let top = rail.origin.y + rail.size.height - filled;
                        window.paint_quad(
                            fill(
                                Bounds::new(
                                    point(rail.origin.x, top),
                                    size(rail.size.width, filled),
                                ),
                                color("--brand-500"),
                            )
                            .corner_radii(px(3.)),
                        );
                        if dragging {
                            window.paint_quad(
                                fill(
                                    Bounds::new(
                                        point(rail.origin.x - px(2.), top - px(5.)),
                                        size(px(10.), px(10.)),
                                    ),
                                    color("--brand-500"),
                                )
                                .corner_radii(px(5.)),
                            );
                        }
                    },
                )
                .size_full(),
            );
        Some(
            div()
                .id("call-volume-holder")
                .relative()
                .flex_none()
                .child(button)
                .when(open, |this| {
                    this.child(
                        div()
                            .id("call-volume-pop")
                            .absolute()
                            .bottom(px(24.))
                            .left(px(-6.))
                            .w(px(36.))
                            .pb(px(32.))
                            .occlude()
                            .flex()
                            .justify_center()
                            .on_hover(cx.listener(|this, inside: &bool, _, cx| {
                                if let Some(epoch) = this.call_volume.set_pop_hover(*inside) {
                                    this.schedule_call_volume_hide(epoch, cx);
                                }
                                if !this.call_volume.holds_idle() {
                                    this.watch_call_idle(cx);
                                }
                                cx.notify();
                            }))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(|_, _, cx| cx.stop_propagation())
                            .child(bar),
                    )
                })
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_speaker_follows_the_level() {
        assert_eq!(glyph(0.8, false), "sound_speaker");
        assert_eq!(glyph(0.3, false), "vm_voice_low");
        assert_eq!(glyph(0., false), "vm_voice_x");
        assert_eq!(glyph(0.8, true), "vm_voice_x");
    }

    #[test]
    fn unity_sits_at_half_of_a_bar_that_runs_to_200_percent() {
        assert!((volume_to_slider(100.) / max() - 0.5).abs() < 1e-4);
        assert!((slider_to_volume(0.5 * max()) - 100.).abs() < 1e-2);
    }

    #[test]
    fn dm_voice_only_and_ended_streams_have_no_volume_target() {
        // DM voice-only mode (`guild == 0 && !dm_video`) must never show a call volume speaker.
        assert_eq!(
            resolve_target(0, false, Some((42, TileKind::Stream)), None, Some(1)),
            None
        );
        assert_eq!(
            resolve_target(0, false, Some((42, TileKind::User)), None, Some(1)),
            None
        );
        // Active DM video/stream mode shows it for another participant, never for self or an ended stream.
        assert_eq!(
            resolve_target(0, true, Some((42, TileKind::Stream)), None, Some(1)),
            Some((42, true))
        );
        assert_eq!(
            resolve_target(0, true, Some((42, TileKind::Stream)), Some(42), Some(1)),
            None
        );
        assert_eq!(
            resolve_target(0, true, Some((1, TileKind::Stream)), None, Some(1)),
            None
        );
        // Guild voice channel with a focused non-local tile still shows it.
        assert_eq!(
            resolve_target(99, false, Some((42, TileKind::User)), None, Some(1)),
            Some((42, false))
        );
    }

    #[test]
    fn hover_bridge_keeps_call_volume_open_between_button_and_slider() {
        let mut state = State::default();
        assert!(!state.volume_open && !state.over() && !state.holds_idle());

        // Hover speaker button: opens popout and holds call controls idle off.
        assert_eq!(state.set_btn_hover(true), None);
        assert!(state.volume_open && state.over_btn && state.holds_idle());

        // Move off button briefly before entering the bridge/slider popout: schedules a hide timer, stays open.
        let epoch_gap = state.set_btn_hover(false).expect("schedules grace hide");
        assert!(state.volume_open && !state.over());

        // Enter the bridge/slider popout within 150 ms: cancels the pending hide epoch.
        assert_eq!(state.set_pop_hover(true), None);
        assert!(!state.finish_hide_if_idle(epoch_gap));
        assert!(state.volume_open && state.over_pop && state.holds_idle());

        // Dragging outside both hitboxes keeps popout open until release.
        state.dragging = true;
        assert_eq!(state.set_pop_hover(false), None);
        assert!(state.volume_open && state.holds_idle());
        state.dragging = false;
        let epoch_done = state.request_hide_after_drag().expect("schedules hide");
        assert!(state.finish_hide_if_idle(epoch_done));
        assert!(!state.volume_open && !state.holds_idle());

        // Unmounting the button clears stuck hover state immediately.
        state.set_pop_hover(true);
        state.clear_hover();
        assert!(!state.volume_open && !state.over() && !state.holds_idle());
    }
}
