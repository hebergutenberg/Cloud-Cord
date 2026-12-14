//! Animated `STANDARD_BOX` Wumpus-out-of-gift Lottie player (module 446263) for the `Send a gift` modals.
//!
//! Fetches raw `.lottiejson` bytes from Discord's CDN (disk-cached via `net.rs` under the `giftboxanim:` key prefix),
//! strips unsupported `ty == "mm"` merge paths off the UI thread, plays `ACTION` once on modal open, then loops `LOOP`
//! at its native 24 fps (`ip..op`, 72 frames). Static frame 0 is shown during capture runs and under reduced motion;
//! playback pauses when the window is unfocused or occluded, and all decoded frames and prepared animations are
//! released immediately when the modal closes.

use super::{Root, memory_release, motion, profile_effects};
use crate::lottie;
use crate::net::Request;
use gpui::{AnyElement, Context, ObjectFit, RenderImage, Window, div, img, prelude::*, px};
use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Raw `.lottiejson` fetch key prefix (`giftboxanim:action`, `giftboxanim:loop`).
pub(super) const PREFIX: &str = "giftboxanim:";
const ACTION_KEY: &str = "giftboxanim:action";
const LOOP_KEY: &str = "giftboxanim:loop";

/// `STANDARD_BOX` `ACTION` animation (plays once when `Send a gift` opens).
pub(super) const STANDARD_BOX_ACTION: &str = "https://cdn.discordapp.com/assets/content/556e525d68b4e85f1105c4a01e8f112cf2f3ad4272e51c78a28e22b26f120820.lottiejson";
/// `STANDARD_BOX` `LOOP` animation (loops seamlessly at 24 fps after `ACTION` ends).
pub(super) const STANDARD_BOX_LOOP: &str = super::nitro_purchase::GIFT_BOX_ART;

/// Maximum raster width in device pixels (matches `net.rs` `gift_box_png`'s 870px cap for the 435px card at 2x DPR).
const MAX_PIXEL_WIDTH: u32 = 870;
/// Frames decoded ahead of the playhead.
const LOOKAHEAD: usize = 8;
/// Frames rendered per background batch so `PreparedAnimation` work is amortized cleanly.
const BATCH_SIZE: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ClipKind {
    Action,
    Loop,
}

#[derive(Default)]
struct Track {
    asked: bool,
    parsing: bool,
    failed: bool,
    source: Option<Arc<lottie::Source>>,
    frames: BTreeMap<usize, Arc<RenderImage>>,
    pending: HashSet<usize>,
    target_px: u32,
}

impl Track {
    fn clear_frames(&mut self, retired: &mut Vec<Arc<RenderImage>>) {
        retired.extend(std::mem::take(&mut self.frames).into_values());
        self.pending.clear();
    }

    fn reset_all(&mut self, retired: &mut Vec<Arc<RenderImage>>) {
        self.clear_frames(retired);
        self.source = None;
        self.asked = false;
        self.parsing = false;
        self.failed = false;
        self.target_px = 0;
    }

    fn frame_ms(&self) -> f64 {
        let fps = self
            .source
            .as_ref()
            .map_or(24., |src| f64::from(src.frame_rate()).max(1.));
        1000. / fps
    }

    fn frame_count(&self) -> usize {
        self.source.as_ref().map_or(0, |src| src.frame_count())
    }

    fn duration_ms(&self) -> f64 {
        self.frame_count() as f64 * self.frame_ms()
    }

    /// Best already-decoded frame at or just before `playhead`, avoiding blank flickers while a batch renders.
    fn pick_frame(&self, playhead: usize, looping: bool) -> Option<Arc<RenderImage>> {
        if let Some(frame) = self.frames.get(&playhead) {
            return Some(frame.clone());
        }
        if let Some((_, frame)) = self.frames.range(..=playhead).next_back() {
            return Some(frame.clone());
        }
        if looping
            && let Some((_, frame)) = self.frames.iter().next_back()
        {
            return Some(frame.clone());
        }
        self.frames.values().next().cloned()
    }

    /// Drops frames outside `[playhead - 1 .. playhead + LOOKAHEAD]` to bound decoded GPU/RAM usage.
    fn trim_window(&mut self, playhead: usize, looping: bool, retired: &mut Vec<Arc<RenderImage>>) {
        let count = self.frame_count();
        if count <= LOOKAHEAD + 2 {
            return;
        }
        let mut drop_keys = Vec::new();
        for &idx in self.frames.keys() {
            let keep = if looping {
                let ahead = (idx + count - playhead % count) % count;
                let behind = (playhead % count + count - idx) % count;
                ahead <= LOOKAHEAD || behind <= 1
            } else {
                idx + 1 >= playhead && idx <= playhead + LOOKAHEAD
            };
            if !keep {
                drop_keys.push(idx);
            }
        }
        for idx in drop_keys {
            if let Some(image) = self.frames.remove(&idx) {
                retired.push(image);
            }
        }
    }

    /// Returns up to `BATCH_SIZE` missing, non-pending frame indices starting from `playhead`.
    fn next_batch(&mut self, playhead: usize, looping: bool) -> Vec<usize> {
        let count = self.frame_count();
        if count == 0 || !self.pending.is_empty() {
            return Vec::new();
        }
        let mut batch = Vec::with_capacity(BATCH_SIZE);
        for offset in 0..LOOKAHEAD {
            let idx = if looping {
                (playhead + offset) % count
            } else if playhead + offset < count {
                playhead + offset
            } else {
                break;
            };
            if !self.frames.contains_key(&idx) && !self.pending.contains(&idx) {
                self.pending.insert(idx);
                batch.push(idx);
                if batch.len() >= BATCH_SIZE {
                    break;
                }
            }
        }
        batch
    }
}

/// Playback state for the `STANDARD_BOX` gift modal animation.
#[derive(Default)]
pub(in crate::ui) struct Player {
    /// Incremented on each modal open or release so stale background parse/render/timer tasks discard themselves.
    generation: u64,
    active_clip: Option<ClipKind>,
    /// True once `ACTION` has finished (or failed) during the current modal session.
    action_done: bool,
    started: Option<Instant>,
    held_ms: f64,
    timer_scheduled: bool,
    action: Track,
    looping: Track,
}

struct AdvanceResult {
    generation: u64,
    frame: Option<Arc<RenderImage>>,
    fetch_action: bool,
    fetch_loop: bool,
    render_job: Option<(ClipKind, Arc<lottie::Source>, Vec<usize>, u32)>,
    wake_after: Option<Duration>,
    retired: Vec<Arc<RenderImage>>,
}

impl Player {
    fn track_mut(&mut self, kind: ClipKind) -> &mut Track {
        match kind {
            ClipKind::Action => &mut self.action,
            ClipKind::Loop => &mut self.looping,
        }
    }

    fn elapsed_ms(&self, now: Instant) -> f64 {
        match self.started {
            Some(started) => now.saturating_duration_since(started).as_secs_f64() * 1000.,
            None => self.held_ms,
        }
    }

    fn set_running(&mut self, running: bool, now: Instant) {
        if running {
            if self.started.is_none() {
                let held = Duration::from_secs_f64(self.held_ms.max(0.) / 1000.);
                self.started = Some(now.checked_sub(held).unwrap_or(now));
            }
        } else if self.started.is_some() {
            self.held_ms = self.elapsed_ms(now);
            self.started = None;
        }
    }

    /// Starts a fresh modal session: plays `ACTION` once on open, then transitions to `LOOP`.
    fn begin_open(&mut self) -> Vec<Arc<RenderImage>> {
        let mut retired = Vec::new();
        self.generation = self.generation.wrapping_add(1);
        self.action_done = false;
        self.active_clip = None;
        self.started = None;
        self.held_ms = 0.;
        self.timer_scheduled = false;
        self.action.reset_all(&mut retired);
        self.looping.reset_all(&mut retired);
        retired
    }

    /// Releases every decoded frame and parsed source when the modal closes.
    fn release(&mut self) -> Vec<Arc<RenderImage>> {
        let mut retired = Vec::new();
        let had_data = self.action.source.is_some()
            || self.looping.source.is_some()
            || !self.action.frames.is_empty()
            || !self.looping.frames.is_empty()
            || self.action.asked
            || self.looping.asked;
        if had_data {
            self.generation = self.generation.wrapping_add(1);
            self.active_clip = None;
            self.action_done = false;
            self.started = None;
            self.held_ms = 0.;
            self.timer_scheduled = false;
            self.action.reset_all(&mut retired);
            self.looping.reset_all(&mut retired);
        }
        retired
    }

    fn install_source(
        &mut self,
        generation: u64,
        kind: ClipKind,
        source: Option<lottie::Source>,
        now: Instant,
    ) -> bool {
        if generation != self.generation {
            return false;
        }
        let track = self.track_mut(kind);
        track.parsing = false;
        match source {
            Some(source) => {
                track.source = Some(Arc::new(source));
                track.failed = false;
                // If `ACTION` finishes downloading shortly after `LOOP` started acting as fallback, play `ACTION`
                // once from frame 0 as intended on modal open.
                if kind == ClipKind::Action && !self.action_done && self.active_clip != Some(ClipKind::Action) {
                    self.active_clip = Some(ClipKind::Action);
                    self.held_ms = 0.;
                    if self.started.is_some() {
                        self.started = Some(now);
                    }
                }
            }
            None => {
                track.failed = true;
                if kind == ClipKind::Action {
                    self.action_done = true;
                    if self.active_clip == Some(ClipKind::Action) {
                        self.active_clip = None;
                        self.held_ms = 0.;
                        self.started = None;
                    }
                }
            }
        }
        true
    }

    fn mark_failed(&mut self, kind: ClipKind) {
        let track = self.track_mut(kind);
        track.parsing = false;
        track.failed = true;
        if kind == ClipKind::Action {
            self.action_done = true;
            if self.active_clip == Some(ClipKind::Action) {
                self.active_clip = None;
                self.held_ms = 0.;
                self.started = None;
            }
        }
    }

    fn accept_frames(
        &mut self,
        generation: u64,
        kind: ClipKind,
        target_px: u32,
        rendered: Vec<(usize, Option<Arc<RenderImage>>)>,
    ) -> Vec<Arc<RenderImage>> {
        let mut retired = Vec::new();
        if generation != self.generation {
            retired.extend(rendered.into_iter().filter_map(|(_, img)| img));
            return retired;
        }
        let track = self.track_mut(kind);
        if track.target_px != target_px {
            retired.extend(rendered.into_iter().filter_map(|(_, img)| img));
            return retired;
        }
        let mut any_ok = false;
        let mut any_attempted = false;
        for (idx, frame) in rendered {
            any_attempted = true;
            track.pending.remove(&idx);
            if let Some(image) = frame {
                any_ok = true;
                if let Some(old) = track.frames.insert(idx, image) {
                    retired.push(old);
                }
            }
        }
        if any_attempted && !any_ok && track.frames.is_empty() {
            track.failed = true;
            if kind == ClipKind::Action {
                self.action_done = true;
                self.active_clip = None;
                self.held_ms = 0.;
                self.started = None;
            }
        }
        retired
    }

    fn advance(&mut self, target_px: u32, running: bool, now: Instant) -> AdvanceResult {
        let mut retired = Vec::new();
        let mut fetch_action = false;
        let mut fetch_loop = false;

        if !self.action_done && !self.action.asked && !self.action.failed {
            self.action.asked = true;
            fetch_action = true;
        }
        if !self.looping.asked && !self.looping.failed {
            self.looping.asked = true;
            fetch_loop = true;
        }

        // Pick which clip is currently active: `ACTION` plays once when ready; otherwise `LOOP` runs.
        if self.active_clip.is_none() {
            if !self.action_done && self.action.source.is_some() {
                self.active_clip = Some(ClipKind::Action);
                self.held_ms = 0.;
                self.started = None;
            } else if self.looping.source.is_some() {
                self.active_clip = Some(ClipKind::Loop);
                self.held_ms = 0.;
                self.started = None;
            }
        }

        if self.active_clip == Some(ClipKind::Action) && self.action.source.is_some() {
            self.set_running(running, now);
            let elapsed = self.elapsed_ms(now);
            let duration = self.action.duration_ms();
            if duration > 0. && elapsed >= duration {
                self.action_done = true;
                // Release `ACTION` source and frames immediately once its one-shot playback completes.
                self.action.clear_frames(&mut retired);
                self.action.source = None;
                self.active_clip = self.looping.source.is_some().then_some(ClipKind::Loop);
                self.held_ms = 0.;
                self.started = running.then_some(now);
            }
        }

        let Some(kind) = self.active_clip else {
            return AdvanceResult {
                generation: self.generation,
                frame: None,
                fetch_action,
                fetch_loop,
                render_job: None,
                wake_after: None,
                retired,
            };
        };

        self.set_running(running, now);
        let elapsed = self.elapsed_ms(now);
        let is_loop = kind == ClipKind::Loop;
        let track = self.track_mut(kind);
        if track.target_px != target_px {
            track.clear_frames(&mut retired);
            track.target_px = target_px;
        }

        let count = track.frame_count();
        let frame_ms = track.frame_ms();
        let playhead = if count == 0 {
            0
        } else if is_loop {
            ((elapsed / frame_ms).floor().max(0.) as usize) % count
        } else {
            ((elapsed / frame_ms).floor().max(0.) as usize).min(count - 1)
        };

        track.trim_window(playhead, is_loop, &mut retired);
        let frame = track.pick_frame(playhead, is_loop);
        let batch = track.next_batch(playhead, is_loop);
        let render_job = if !batch.is_empty() {
            track
                .source
                .clone()
                .map(|source| (kind, source, batch, target_px))
        } else if kind == ClipKind::Action
            && self.looping.source.is_some()
            && self.looping.frames.is_empty()
            && self.looping.pending.is_empty()
        {
            // Pre-warm `LOOP` frame 0 while `ACTION` finishes so the handoff is seamless.
            self.looping.target_px = target_px;
            let warm = self.looping.next_batch(0, true);
            self.looping
                .source
                .clone()
                .filter(|_| !warm.is_empty())
                .map(|source| (ClipKind::Loop, source, warm, target_px))
        } else {
            None
        };

        let wake_after = if running && !self.timer_scheduled && count > 1 {
            let until_next = (frame_ms - (elapsed % frame_ms)).max(8.);
            self.timer_scheduled = true;
            Some(Duration::from_secs_f64(until_next / 1000.))
        } else {
            None
        };

        AdvanceResult {
            generation: self.generation,
            frame,
            fetch_action,
            fetch_loop,
            render_job,
            wake_after,
            retired,
        }
    }
}

fn target_pixel_width(logical_width: f32, scale_factor: f32) -> u32 {
    let scaled = (logical_width * scale_factor.clamp(1., 2.)).round() as u32;
    scaled.clamp(64, MAX_PIXEL_WIDTH)
}

impl Root {
    /// Starts a fresh animated Wumpus gift box playback session and ensures the static frame-0 fallback is fetched.
    pub(super) fn gift_box_begin_open(&mut self, cx: &mut Context<Self>) {
        self.request_image(
            super::nitro::art_key("gift-box-lottie"),
            STANDARD_BOX_LOOP.to_owned(),
        );
        let retired = self.shop.gift_box.borrow_mut().begin_open();
        drop_retired_images(retired, None, cx);
        if crate::storage::is_capture_run() || motion::reduced() {
            return;
        }
        let mut player = self.shop.gift_box.borrow_mut();
        player.action.asked = true;
        player.looping.asked = true;
        drop(player);
        let _ = self.requests.send(Request::Image {
            key: ACTION_KEY.to_owned(),
            url: STANDARD_BOX_ACTION.to_owned(),
        });
        let _ = self.requests.send(Request::Image {
            key: LOOP_KEY.to_owned(),
            url: STANDARD_BOX_LOOP.to_owned(),
        });
    }

    /// Drops all decoded Wumpus animation frames and prepared Lottie state when no gift modal needs it.
    pub(super) fn release_gift_box_if_unused(&mut self, cx: &mut Context<Self>) {
        let shop_gift_open = self.shop.fiat_checkout.as_ref().is_some_and(|c| {
            c.gift && c.step == super::shop::checkout::FiatStep::GiftCustomization
        });
        let nitro_gift_open = self.nitro.purchase.as_ref().is_some_and(|p| p.gift);
        if shop_gift_open || nitro_gift_open {
            return;
        }
        let retired = self.shop.gift_box.borrow_mut().release();
        let released_any = !retired.is_empty();
        drop_retired_images(retired, None, cx);
        if released_any {
            lottie::release_prepared();
            crate::heap_trim::wake();
        }
    }

    /// Drops decoded Wumpus animation state without a `Context` (for helpers such as `close_purchase`).
    pub(super) fn release_gift_box_now(&mut self) {
        let shop_gift_open = self.shop.fiat_checkout.as_ref().is_some_and(|c| {
            c.gift && c.step == super::shop::checkout::FiatStep::GiftCustomization
        });
        let nitro_gift_open = self.nitro.purchase.as_ref().is_some_and(|p| p.gift);
        if shop_gift_open || nitro_gift_open {
            return;
        }
        let retired = self.shop.gift_box.borrow_mut().release();
        if !retired.is_empty() {
            drop(retired);
            lottie::release_prepared();
            crate::heap_trim::wake();
        }
    }

    /// Handles raw `.lottiejson` bytes returned by `net.rs` for `giftboxanim:*`, parsing off the UI thread.
    pub(super) fn gift_box_art_fetched(
        &mut self,
        key: &str,
        bytes: Vec<u8>,
        cx: &mut Context<Self>,
    ) {
        let kind = match key {
            ACTION_KEY => ClipKind::Action,
            LOOP_KEY => ClipKind::Loop,
            _ => return,
        };
        let generation = {
            let mut player = self.shop.gift_box.borrow_mut();
            let track = player.track_mut(kind);
            if track.parsing || track.source.is_some() {
                return;
            }
            track.parsing = true;
            player.generation
        };
        cx.spawn(async move |this, cx| {
            let parsed = cx
                .background_executor()
                .spawn(async move {
                    let cleaned = lottie::strip_merge_paths(&bytes)?;
                    lottie::Source::parse(&cleaned)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                let changed = this.shop.gift_box.borrow_mut().install_source(
                    generation,
                    kind,
                    parsed,
                    Instant::now(),
                );
                if changed {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn gift_box_art_failed(&mut self, key: &str, cx: &mut Context<Self>) {
        let kind = match key {
            ACTION_KEY => ClipKind::Action,
            LOOP_KEY => ClipKind::Loop,
            _ => return,
        };
        self.shop.gift_box.borrow_mut().mark_failed(kind);
        cx.notify();
    }

    /// Renders the `STANDARD_BOX` Wumpus card (`width × height`). Shows static frame 0 during capture runs and under
    /// reduced motion; otherwise animates `ACTION` once -> `LOOP` at 24 fps, pausing when unfocused or occluded.
    pub(super) fn gift_box_animation(
        &self,
        width: f32,
        height: f32,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let still_key = super::nitro::art_key("gift-box-lottie");
        let still = self.images.get(&still_key).cloned();
        if still.is_none() {
            self.images.want(still_key, STANDARD_BOX_LOOP.to_owned());
        }
        let still_el = |still: Option<Arc<gpui::Image>>| -> AnyElement {
            div()
                .w(px(width))
                .h(px(height))
                .flex_none()
                .children(still.map(|pic| {
                    img(pic)
                        .w(px(width))
                        .h(px(height))
                        .object_fit(ObjectFit::Contain)
                }))
                .into_any_element()
        };

        if crate::storage::is_capture_run() || motion::reduced() {
            return still_el(still);
        }

        let running = motion::effective_focus(
            window.is_window_active(),
            memory_release::window_effectively_visible(window),
            false,
        );
        let target_px = target_pixel_width(width, window.scale_factor());
        let advance = self
            .shop
            .gift_box
            .borrow_mut()
            .advance(target_px, running, Instant::now());

        drop_retired_images(advance.retired, None, cx);

        if advance.fetch_action {
            let _ = self.requests.send(Request::Image {
                key: ACTION_KEY.to_owned(),
                url: STANDARD_BOX_ACTION.to_owned(),
            });
        }
        if advance.fetch_loop {
            let _ = self.requests.send(Request::Image {
                key: LOOP_KEY.to_owned(),
                url: STANDARD_BOX_LOOP.to_owned(),
            });
        }

        if let Some((kind, source, frames, px_width)) = advance.render_job {
            let generation = advance.generation;
            cx.spawn(async move |this, cx| {
                let rendered = cx
                    .background_executor()
                    .spawn(async move {
                        source
                            .render_many(&frames, px_width)
                            .into_iter()
                            .map(|(idx, rgba)| (idx, rgba.map(profile_effects::render_image)))
                            .collect::<Vec<_>>()
                    })
                    .await;
                let _ = this.update(cx, |this, cx| {
                    let retired = this.shop.gift_box.borrow_mut().accept_frames(
                        generation,
                        kind,
                        px_width,
                        rendered,
                    );
                    drop_retired_images(retired, None, cx);
                    cx.notify();
                });
            })
            .detach();
        }

        if let Some(delay) = advance.wake_after {
            let generation = advance.generation;
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(delay).await;
                let _ = this.update(cx, |this, cx| {
                    let mut player = this.shop.gift_box.borrow_mut();
                    if player.generation == generation {
                        player.timer_scheduled = false;
                        drop(player);
                        cx.notify();
                    }
                });
            })
            .detach();
        }

        match advance.frame {
            Some(frame) => div()
                .w(px(width))
                .h(px(height))
                .flex_none()
                .child(
                    img(frame)
                        .w(px(width))
                        .h(px(height))
                        .object_fit(ObjectFit::Contain),
                )
                .into_any_element(),
            None => still_el(still),
        }
    }
}

fn drop_retired_images(
    retired: Vec<Arc<RenderImage>>,
    window: Option<&mut Window>,
    cx: &mut Context<Root>,
) {
    if retired.is_empty() {
        return;
    }
    if let Some(window) = window {
        for image in retired {
            cx.drop_image(image, Some(window));
        }
    } else {
        cx.defer(move |cx| {
            for image in retired {
                cx.drop_image(image, None);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn target_width_clamps_to_safe_dpr_range() {
        assert_eq!(target_pixel_width(435., 1.0), 435);
        assert_eq!(target_pixel_width(435., 1.5), 653);
        assert_eq!(target_pixel_width(435., 2.0), 870);
        assert_eq!(target_pixel_width(435., 3.0), 870);
    }

    #[test]
    fn action_failure_falls_back_to_loop_and_release_resets() {
        let mut player = Player::default();
        let now = Instant::now();
        let _ = player.begin_open();
        let g = player.generation;
        let square = br#"{"fr":24,"ip":0,"op":48,"w":100,"h":100,"layers":[]}"#;
        let loop_src = lottie::Source::parse(square).expect("loop header");
        assert!(player.install_source(g, ClipKind::Loop, Some(loop_src), now));
        player.mark_failed(ClipKind::Action);
        assert!(player.action_done);
        let step = player.advance(435, true, now);
        assert_eq!(player.active_clip, Some(ClipKind::Loop));
        assert!(step.render_job.is_some());
        let _ = player.release();
        assert!(player.active_clip.is_none());
        assert!(player.looping.source.is_none());
        assert_ne!(player.generation, g);
    }

    #[test]
    fn action_transitions_to_loop_after_one_shot_duration() {
        let mut player = Player::default();
        let t0 = Instant::now();
        let _ = player.begin_open();
        let g = player.generation;
        let action_json = br#"{"fr":24,"ip":0,"op":24,"w":100,"h":100,"layers":[]}"#;
        let loop_json = br#"{"fr":24,"ip":0,"op":72,"w":100,"h":100,"layers":[]}"#;
        player.install_source(g, ClipKind::Action, lottie::Source::parse(action_json), t0);
        player.install_source(g, ClipKind::Loop, lottie::Source::parse(loop_json), t0);

        let _ = player.advance(435, true, t0);
        assert_eq!(player.active_clip, Some(ClipKind::Action));
        assert!(!player.action_done);

        // Pausing holds elapsed time instead of completing `ACTION`.
        let _ = player.advance(435, false, t0 + Duration::from_millis(500));
        assert_eq!(player.active_clip, Some(ClipKind::Action));
        let _ = player.advance(435, false, t0 + Duration::from_millis(2500));
        assert_eq!(player.active_clip, Some(ClipKind::Action));

        // Resuming for >500 ms completes the 1000 ms one-shot and drops `ACTION` immediately.
        let t_resume = t0 + Duration::from_millis(2500);
        let _ = player.advance(435, true, t_resume);
        let _ = player.advance(435, true, t_resume + Duration::from_millis(600));
        assert!(player.action_done);
        assert!(player.action.source.is_none());
        assert_eq!(player.active_clip, Some(ClipKind::Loop));
    }

    #[test]
    fn standard_box_loop_lottie_renders_non_empty_rgba_frames() {
        let path = std::path::Path::new(
            r"C:\Projects\cloudcord\design\snapshot\TRAFFIC\gift-embed\standard-box-loop.lottiejson",
        );
        if !path.exists() {
            return;
        }
        let raw = std::fs::read(path).expect("read standard-box-loop.lottiejson");
        let cleaned = lottie::strip_merge_paths(&raw).expect("strip merge paths");
        let source = lottie::Source::parse(&cleaned).expect("parse standard-box-loop header");
        assert_eq!(source.frame_count(), 72);
        assert!((source.frame_rate() - 24.).abs() < 0.01);
        let rendered = source.render_many(&[0, 36], 435);
        assert_eq!(rendered.len(), 2);
        for (idx, frame) in rendered {
            let rgba = frame.unwrap_or_else(|| panic!("frame {idx} failed to render"));
            assert_eq!(rgba.width(), 435);
            assert!(rgba.height() > 300);
            let opaque_pixels = rgba.pixels().filter(|p| p[3] > 0).count();
            assert!(
                opaque_pixels > 1_000,
                "frame {idx} expected non-empty alpha, got {opaque_pixels}"
            );
        }
    }
}
