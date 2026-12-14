//! The incoming call card and the ring sound.
//!
//! Sources (official modules, read in `design/snapshot/modules`):
//! - 596339 `IncomingCallStore`: the cards, empty while the status is Do Not Disturb or quiet mode is on; the first card
//!   sits at `{width / 2 - 116, height / 2 - 157.5}`, each later one `10px` further down and right. No timer: a card
//!   goes when the store drops its call (`CALL_UPDATE` without this account among the ringing, `CALL_DELETE`,
//!   `VOICE_CHANNEL_SELECT`, `CHANNEL_DELETE`).
//! - 596339 `UH`: the cards under `useTransition`, entering from `{transform: scale(0.7), opacity: 0}` to
//!   `{scale(1), opacity: 1}` and leaving back, `{mass: 1, tension: 500, friction: 18, clamp: true}`; immediate under
//!   reduced motion (866323). The ring sound loops while any call rings us.
//! - 760571 / CSS 890596: the card (`root_dcNks8`), `min-width: 232px`, padding 16, radius 8,
//!   `--background-surface-high`, `--shadow-border` then `--shadow-high`, a flex column centred on the cross axis;
//!   `min-width` / `min-height` 232 x 267 for a voice call, 232 x 315 when it can join with video, springing to
//!   475 x 267 around the camera preview (`config.stiff`, `clamp`, always animated) with `translateX` of half the
//!   widening. The avatar's ring follows `isFocused()` of the main window.
//! - 693409 / CSS 491899 (`_K9Xq13`): each button is a `centerButton fullRegionButton` (padding 10, radius 12, a 1px
//!   `--border-muted` border) around a 20px icon padded `4px 12px`: 66 x 50. Dismiss is `disconnect`
//!   (`--control-critical-primary-background-default`, `-hover`, `-active`, icon
//!   `--control-critical-primary-text-default`, `background .15s ease-in-out`), Join Call and Join Video Call are
//!   `join` (`--green-360` in every state, white icon). Each has a tooltip on top with its label.
//! - 712960 `Draggable` (`dragAnywhere`): a press turns into a drag 3px away; the card stays inside the window by its
//!   own size; `onDragEnd` stores the place (`INCOMING_CALL_MOVE`, kept for the session).
//! - 85448 / 479464: the avatar and its `ringingIncoming` pulse (5.407s, infinite).
//! - Ring sounds: `call_ringing` while a call rings us, `call_calling` while we ring somebody who has not joined.

use super::dm_call_view::{Person, RingKind};
use super::motion::{self, Css, Ease, Props, Rule, SpringConfig, Transitions as _};
use super::tooltip::{Side, Tip};
use super::{Root, color, icon};
use dc_state::Id;
use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement, Styled, Window, canvas,
    div, point, prelude::*, px,
};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use tracing::info;

/// 596339 `UH`: `{mass: 1, tension: 500, friction: 18, clamp: true}`, both ways.
pub const CARD_SPRING: SpringConfig = SpringConfig::new(500., 18.).clamp(true);

/// `UB`: the card enters from and leaves to `scale(0.7)` at opacity 0.
pub const CARD_HIDDEN_SCALE: f32 = 0.7;

/// 760571 `ed`, `es` and the preview: the card's minimum sizes.
pub const VOICE_CARD: (f32, f32) = (232., 267.);
pub const VIDEO_CARD: (f32, f32) = (232., 315.);
pub const PREVIEW_CARD: (f32, f32) = (475., 267.);

/// 760571 `P`: the preview's widening, `config.stiff` (666764: `{tension: 210, friction: 20}`) with `clamp`.
pub const PREVIEW_SPRING: SpringConfig = motion::presets::STIFF.clamp(true);

/// 712960 `handleMouseMove`: nothing moves while `9 > dx² + dy²`.
pub const DRAG_SLOP_SQUARED: f32 = 9.;

/// CSS 491899 `.colorable.disconnect`: `transition: background .15s ease-in-out`.
const BUTTON_FILL: Css = motion::css(150., Ease::EaseInOut);

/// The laid-out size of each card, as the drag reads it.
pub type Sizes = Rc<RefCell<HashMap<Id, (f32, f32)>>>;

/// What decides the ring sound.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RingInputs {
    /// A call rings us and its card is not gated away.
    pub incoming: bool,
    /// We are in a DM call and somebody is being rung while nobody else has joined.
    pub outgoing: bool,
    /// Streamer mode switches the sounds off.
    pub streamer_sounds_off: bool,
}

/// The sound to loop, or `None` for silence. An incoming call wins over an outgoing one.
pub fn ring_sound(inputs: RingInputs) -> Option<&'static str> {
    if inputs.streamer_sounds_off {
        return None;
    }
    if inputs.incoming {
        Some("call_ringing")
    } else if inputs.outgoing {
        Some("call_calling")
    } else {
        None
    }
}

/// `{width / 2 - 116, height / 2 - 157.5}` plus `10 * index`, or the last place the card was dragged to while it still
/// fits (596339 `iJ`: the stored position when `x + 232 < width && y + 315 < height`, else the centre).
pub fn card_origin(width: f32, height: f32, offset: f32, stored: Option<(f32, f32)>) -> (f32, f32) {
    let (x, y) = match stored {
        Some((x, y)) if x + 232. < width && y + 315. < height => (x, y),
        _ => (width / 2. - 116., height / 2. - 157.5),
    };
    (x + offset, y + offset)
}

/// The ring of an incoming call: `call_ringing`, except one time in a thousand `call_ringing_beat` or
/// `call_ringing_snow_halation` (596339: a roll of 500 in `random(1, 1000)` picks a variant).
pub fn ring_variant(roll: u32, pick: u32) -> &'static str {
    if roll != 500 {
        "call_ringing"
    } else if pick.is_multiple_of(2) {
        "call_ringing_beat"
    } else {
        "call_ringing_snow_halation"
    }
}

/// The card's `(scale, opacity)` at `progress` of its transition (0 hidden, 1 shown).
pub fn card_pose(progress: f32) -> (f32, f32) {
    let progress = progress.clamp(0., 1.);
    (
        CARD_HIDDEN_SCALE + (1. - CARD_HIDDEN_SCALE) * progress,
        progress,
    )
}

/// The card's `minWidth`, `minHeight` and `translateX` at `t` of the preview's spring, from its own size `base`
/// (`interpolate([0, 1], [base, 475 x 267])` and `[0, -|475 - base.width| / 2]`).
pub fn preview_box(base: (f32, f32), t: f32) -> (f32, f32, f32) {
    let lerp = |from: f32, to: f32| from + (to - from) * t;
    (
        lerp(base.0, PREVIEW_CARD.0),
        lerp(base.1, PREVIEW_CARD.1),
        lerp(0., -(PREVIEW_CARD.0 - base.0).abs() / 2.),
    )
}

/// Whether a press that moved by `(dx, dy)` is a drag.
pub fn drag_started(dx: f32, dy: f32) -> bool {
    dx * dx + dy * dy >= DRAG_SLOP_SQUARED
}

/// When each card's avatar ring started. `ringingIncoming` runs from its first keyframe each time the class is put
/// on: a showing card starts its ring when it mounts or when the window gets the focus back, a leaving one keeps its
/// phase, and no ring runs while the window is unfocused.
pub fn ring_starts(
    starts: &mut HashMap<Id, f64>,
    showing: &[Id],
    leaving: &[Id],
    ringing: bool,
    now: f64,
) {
    starts.retain(|id, _| ringing && (showing.contains(id) || leaving.contains(id)));
    if ringing {
        for id in showing {
            starts.entry(*id).or_insert(now);
        }
    }
}

/// 712960 `p(u(...))`: the place a drag asks for, moved back inside a window of `window` by the card's `size`; a
/// card larger than the window keeps its top left corner in it.
pub fn clamp_drag(x: f32, y: f32, size: (f32, f32), window: (f32, f32)) -> (f32, f32) {
    (
        x.min(window.0 - size.0).max(0.),
        y.min(window.1 - size.1).max(0.),
    )
}

/// A card being dragged (`dragAnywhere`): where the pointer and the card were at the start, and the card now.
#[derive(Clone, Copy, Debug)]
pub struct CardDrag {
    pub channel: Id,
    pub pointer: gpui::Point<gpui::Pixels>,
    pub from: (f32, f32),
    pub now: (f32, f32),
    /// The pointer left the press point: only then is it a drag (a press that stays is a click on a button).
    pub moved: bool,
}

/// One card as drawn: kept after its call stops ringing while the card leaves.
#[derive(Clone, Debug)]
pub struct Card {
    pub channel: Id,
    /// Whose ring the avatar shows.
    caller: Id,
    /// The picture's key and address: the caller's avatar, or the group's icon (760571 `w`).
    picture: (String, String),
    name: String,
    subtitle: &'static str,
    can_video: bool,
    preview: bool,
    origin: (f32, f32),
}

/// The looping ring: the sound that plays now and its handle. It belongs to the account session it was made in: once
/// that session ends ([`RingAudio::end`], or [`crate::sounds::end_session`]) it stops and never rings again.
pub struct RingAudio {
    current: Option<(&'static str, dc_voice::sound::Handle)>,
    session: u64,
    ended: bool,
}

impl Default for RingAudio {
    fn default() -> Self {
        Self::for_session(crate::sounds::session())
    }
}

impl Drop for RingAudio {
    fn drop(&mut self) {
        self.stop();
    }
}

impl RingAudio {
    fn for_session(session: u64) -> Self {
        Self {
            current: None,
            session,
            ended: false,
        }
    }

    /// Move to `want`: stop a different sound, start the wanted one, and start it again when it ran out.
    pub fn reconcile(&mut self, want: Option<&'static str>) {
        let live = crate::sounds::session();
        self.reconcile_with(want, live, |name, session| {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|time| time.subsec_nanos())
                .unwrap_or(0);
            let played = if name == "call_ringing" {
                super::plugin_hooks::secret_ringtone::ringtone_override(nanos / 1000)
                    .unwrap_or_else(|| ring_variant(nanos % 1000 + 1, nanos / 1000))
            } else {
                name
            };
            crate::sounds::play_ring_loop(played, session)
        });
    }

    /// [`Self::reconcile`] with the session running now (`live`) and the player of a loop: nothing plays once this
    /// ring's session is not the running one.
    fn reconcile_with(
        &mut self,
        want: Option<&'static str>,
        live: u64,
        play: impl FnOnce(&'static str, u64) -> Option<dc_voice::sound::Handle>,
    ) {
        let want = if self.ended || self.session != live {
            None
        } else {
            want
        };
        let finished = self
            .current
            .as_ref()
            .is_some_and(|(_, handle)| handle.is_finished());
        let same = self.current.as_ref().map(|(name, _)| *name) == want;
        if same && !finished {
            return;
        }
        self.stop();
        if !same {
            info!(sound = ?want, "ring sound");
        }
        if let Some(name) = want {
            self.current = play(name, self.session).map(|handle| (name, handle));
        }
    }

    /// Stops the sound playing now; the next reconcile may start one again.
    pub fn stop(&mut self) {
        if let Some((_, handle)) = self.current.take() {
            handle.stop();
        }
    }

    /// The account session ended: the ring stops and stays silent.
    pub fn end(&mut self) {
        self.ended = true;
        self.stop();
    }

    /// Whether a ring sound is playing (or loading to play).
    #[cfg(test)]
    pub fn playing(&self) -> Option<&'static str> {
        self.current
            .as_ref()
            .filter(|(_, handle)| !handle.is_stopped())
            .map(|(name, _)| *name)
    }
}

fn card_key(channel: Id) -> u64 {
    motion::key(&("incoming-call-card", channel))
}

fn preview_key(channel: Id) -> u64 {
    motion::key(&("incoming-call-preview", channel))
}

impl Root {
    /// Whether the cards are gated away: Do Not Disturb or quiet mode.
    fn incoming_gated(&self) -> bool {
        let dnd = self
            .stores
            .current_user
            .as_ref()
            .is_some_and(|me| self.stores.status(me.id) == "dnd");
        (dnd && !self.dmc.shown_online) || self.stores.notification_quiet_mode()
    }

    /// The sound the current calls ask for.
    fn ring_inputs(&self) -> RingInputs {
        let gated = self.incoming_gated();
        let user = self.stores.current_user.as_ref().map(|user| user.id);
        let streamer = crate::notifications::switch_value("streaming_enable_streamer_mode", user)
            .unwrap_or(false)
            && crate::notifications::switch_value("streamer_mode_disable_sounds", user)
                .unwrap_or(true);
        let incoming = self
            .stores
            .calls
            .get_incoming_calls(gated)
            .iter()
            .any(|call| {
                !self.dm_call_in(Some(call.channel))
                    && !self.call_ignored(call.channel, call.sender)
            });
        let outgoing = self.call.as_ref().is_some_and(|call| {
            call.guild == 0
                && self
                    .stores
                    .calls
                    .get_call(call.channel)
                    .is_some_and(|ring| ring.ringing.iter().any(|id| Some(*id) != user))
                && self.stores.voice_members(0, call.channel).len() < 2
        });
        RingInputs {
            incoming,
            outgoing,
            streamer_sounds_off: streamer,
        }
    }

    /// Run after every change of the calls and on every tick while something rings.
    pub(super) fn ring_reconcile(&mut self, cx: &mut Context<Self>) {
        crate::sounds::set_current_user(self.stores.current_user.as_ref().map(|user| user.id));
        crate::sounds::prefetch_call_sounds();
        let inputs = self.ring_inputs();
        self.ring_audio.reconcile(ring_sound(inputs));
        if !self.dmc.incoming && inputs.incoming {
            let gated = self.incoming_gated();
            if let Some(call) = self
                .stores
                .calls
                .get_incoming_calls(gated)
                .iter()
                .find(|call| {
                    !self.dm_call_in(Some(call.channel))
                        && !self.call_ignored(call.channel, call.sender)
                })
            {
                let channel = self
                    .stores
                    .private_channels
                    .iter()
                    .find(|dm| dm.id == call.channel);
                let caller = call
                    .sender
                    .and_then(|id| self.stores.users.get(&id))
                    .map(|user| user.display_name().to_owned())
                    .or_else(|| channel.map(|dm| self.private_channel_name(dm)))
                    .unwrap_or_else(|| dc_intl::tr("Incoming Call").to_owned());
                let subtitle = if self.incoming_video_mode(call.channel) {
                    dc_intl::tr("Incoming Video Call...")
                } else {
                    dc_intl::tr("Incoming Call...")
                };
                self.xs_overlay_on_call(&caller, subtitle);
            }
        }
        self.dmc.incoming = inputs.incoming;
        self.dmc.outgoing = inputs.outgoing;
        if inputs.incoming || inputs.outgoing {
            self.start_dm_call_tick(cx);
        }
    }

    /// `getMode(channel) === VIDEO` (628983): someone in the call has a camera or a stream on.
    fn incoming_video_mode(&self, channel: Id) -> bool {
        self.stores
            .voice_members(0, channel)
            .iter()
            .any(|state| state.self_video || state.self_stream)
    }

    /// `stopRinging` for this account: the Dismiss button.
    fn dismiss_incoming(&mut self, channel: Id, cx: &mut Context<Self>) {
        // 710801 and the Escape handler of 760571: `stopRinging(channel.id)`, no recipients.
        self.stop_ringing(channel, None);
        cx.notify();
    }

    /// Starts the camera behind the card's preview: the same worker as Test Video. A capture run shows the synthetic
    /// pattern instead of a real camera.
    fn incoming_preview_start(&mut self, cx: &mut Context<Self>) {
        #[cfg(feature = "capture")]
        {
            self.camera_test_synthetic(cx);
        }
        #[cfg(not(feature = "capture"))]
        {
            self.camera_test_start(cx);
        }
    }

    /// The preview's newest picture, once the camera delivered one.
    fn camera_preview_picture(&self) -> Option<std::sync::Arc<gpui::RenderImage>> {
        self.camera_test_image()
    }

    fn dm_banner_covered(&self) -> bool {
        self.settings.is_some()
            || self.server_settings.is_some()
            || self.channel_settings.is_some()
            || self.profile_editor.is_some()
            || self.boost_page.is_some()
            || self.lightbox.is_some()
            || self.vv.fullscreen
            || self.nitro_open
            || self.discover_active()
            || self.quests_active()
            || self.shop_active()
            || self.message_requests_active()
            || (self.guild.is_some() && (self.guild_guide_open || self.channel_browser_open))
            || self.voice_view_open()
    }

    /// The cards that are up: every call that rings us, hidden only while that DM's call area is uncovered on screen
    /// (`596339` `UH`).
    fn incoming_visible(&self) -> Vec<dc_state::calls::IncomingCall> {
        let gated = self.incoming_gated();
        let viewing_uncovered = self.guild.is_none() && !self.dm_banner_covered();
        self.stores
            .calls
            .get_incoming_calls(gated)
            .iter()
            .filter(|call| {
                !self.dm_call_in(Some(call.channel))
                    && !self.call_ignored(call.channel, call.sender)
                    && !(viewing_uncovered && self.channel == Some(call.channel))
            })
            .cloned()
            .collect()
    }

    /// The channels of the cards that are up, in the order they are drawn.
    pub(in crate::ui) fn incoming_call_channels(&self) -> Vec<Id> {
        self.incoming_visible()
            .iter()
            .map(|call| call.channel)
            .collect()
    }

    /// Escape while a card is up (760571: a window `keydown` listener calls `stopRinging(channel.id)` for each card,
    /// and leaves the key to everything else). Returns whether a card was up.
    pub(super) fn incoming_escape(&mut self, cx: &mut Context<Self>) -> bool {
        let cards = self.incoming_visible();
        for card in &cards {
            self.stop_ringing(card.channel, None);
        }
        if !cards.is_empty() {
            cx.notify();
        }
        !cards.is_empty()
    }

    /// The cards of the calls that ring us now, as they are drawn this frame.
    fn incoming_cards_now(&mut self, width: f32, height: f32, cx: &mut Context<Self>) -> Vec<Card> {
        let mut cards = Vec::new();
        for call in self.incoming_visible() {
            let Some(channel) = self
                .stores
                .private_channels
                .iter()
                .find(|dm| dm.id == call.channel)
                .cloned()
            else {
                continue;
            };
            let Some(sender) = call
                .sender
                .and_then(|id| self.stores.users.get(&id).cloned())
                .or_else(|| self.stores.dm_recipient(&channel).cloned())
            else {
                continue;
            };
            let id = call.channel;
            // 596339 `iJ`: the place is taken when the card first shows, from the last drop or the centre.
            let stored = self.dmc.incoming_origin;
            let mut origin = *self
                .dmc
                .incoming_places
                .entry(id)
                .or_insert_with(|| card_origin(width, height, call.offset, stored));
            if let Some(drag) = self.dmc.incoming_drag.filter(|drag| drag.channel == id) {
                origin = drag.now;
            } else if let Some(size) = self.dmc.incoming_sizes.borrow().get(&id) {
                // `checkBounds` on mount and on every change of the window's size.
                origin = clamp_drag(origin.0, origin.1, *size, (width, height));
            }
            // `getChannelIconURL(channel, 128, true)`: a group's icon, else the person's avatar.
            let picture = if channel.kind == 3 {
                super::unread_dms::group_icon(&channel)
            } else {
                super::avatar_source(&sender)
            };
            if self.images.get(&picture.0).is_none() {
                self.want_image(picture.0.clone(), picture.1.clone(), cx);
            }
            // Js8cK3 "Incoming Call..." for a voice call, KcnWCO "Incoming Video Call..." for a video one.
            let video_mode = self.incoming_video_mode(id);
            let subtitle = if video_mode {
                dc_intl::t!("KcnWCO")
            } else {
                dc_intl::t!("Js8cK3")
            };
            // 760571 `T`: the video card needs video support and at least one camera. A capture run has the
            // synthetic source standing in for one.
            let can_video =
                video_mode && (cfg!(feature = "capture") || !dc_voice::camera_devices().is_empty());
            cards.push(Card {
                channel: id,
                caller: sender.id,
                picture,
                name: self.private_channel_name(&channel),
                subtitle,
                can_video,
                // `u`: "Preview my camera" was pressed.
                preview: can_video && self.dmc.incoming_preview == Some(id),
                origin,
            });
        }
        cards
    }

    /// The cards of every call that rings us, hidden while that DM is the open channel, and the cards still leaving.
    pub(super) fn incoming_call_layer(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let size = window.viewport_size();
        let (width, height) = (f32::from(size.width), f32::from(size.height));
        let cards = self.incoming_cards_now(width, height, cx);
        let reduced = motion::reduced();
        // A card whose call stopped ringing leaves; one that rings again comes back from where its exit is.
        for card in std::mem::take(&mut self.dmc.incoming_cards) {
            let still = cards.iter().any(|now| now.channel == card.channel);
            let leaving = self
                .dmc
                .incoming_leaving
                .iter()
                .any(|gone| gone.channel == card.channel);
            if !still {
                if self.dmc.incoming_preview == Some(card.channel) {
                    self.dmc.incoming_preview = None;
                    self.camera_test_stop(cx);
                }
                if !leaving && !reduced {
                    self.dmc.incoming_leaving.push(card);
                }
            }
        }
        self.dmc
            .incoming_leaving
            .retain(|gone| !cards.iter().any(|now| now.channel == gone.channel));
        // `ringingIncoming` starts its animation from the first keyframe each time the class is put on: when the card
        // mounts and when the window gets the focus back.
        let ringing = cfg!(feature = "capture") || self.notification_focused;
        let now = motion::now();
        let leaving_ids: Vec<Id> = self
            .dmc
            .incoming_leaving
            .iter()
            .map(|card| card.channel)
            .collect();
        let kept =
            |id: &Id| cards.iter().any(|card| card.channel == *id) || leaving_ids.contains(id);
        let showing: Vec<Id> = cards.iter().map(|card| card.channel).collect();
        ring_starts(
            &mut self.dmc.incoming_ring_since,
            &showing,
            &leaving_ids,
            ringing,
            now,
        );
        self.dmc.incoming_places.retain(|id, _| kept(id));
        self.dmc
            .incoming_sizes
            .borrow_mut()
            .retain(|id, _| kept(id));
        let mut out = Vec::new();
        for card in &cards {
            let progress = if reduced {
                1.
            } else {
                motion::spring_from(card_key(card.channel), 0., 1., CARD_SPRING)
            };
            out.push(self.incoming_card(card, progress, true, cx));
        }
        let mut leaving = std::mem::take(&mut self.dmc.incoming_leaving);
        leaving.retain(|card| {
            let key = card_key(card.channel);
            let progress = motion::spring_from(key, 1., 0., CARD_SPRING);
            let gone = reduced || (progress <= 0.0001 && motion::settled(&[key]));
            if !gone {
                out.push(self.incoming_card(card, progress, false, cx));
            }
            !gone
        });
        self.dmc.incoming_leaving = leaving;
        self.dmc.incoming_cards = cards;
        if self.dmc.incoming_drag.is_some_and(|drag| drag.moved) {
            out.push(self.incoming_drag_sheet(cx));
        }
        out
    }

    /// One card at `progress` of its transition. A leaving card (`live` false) takes no input.
    fn incoming_card(
        &self,
        card: &Card,
        progress: f32,
        live: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = card.channel;
        let (scale, opacity) = card_pose(progress);
        let base = if card.can_video {
            VIDEO_CARD
        } else {
            VOICE_CARD
        };
        // "animate-always": the widening runs under reduced motion too.
        let widen = motion::spring_from(
            preview_key(id),
            0.,
            if card.preview { 1. } else { 0. },
            PREVIEW_SPRING,
        );
        let (min_w, min_h, shift) = preview_box(base, widen);
        let preview = card.preview;
        // The preview is drawn in the dark theme (`theme: DARK` while `u`).
        let dark = |name: &str| gpui::rgba(dc_tokens::Theme::Dark.color(name));
        let ring_since = self.dmc.incoming_ring_since.get(&id).copied();
        let person = Person {
            user: card.caller,
            // `ringing: isFocused()`: the pulse runs only while the main window has focus.
            ringing: ring_since.is_some(),
            marks: super::voice_marks::Marks::default(),
            speaking: false,
            video: false,
        };
        let ring_since = ring_since.unwrap_or(0.);
        let header = if preview {
            // `previewChannelHeader_dcNks8`: 16px from the top and the start, a 40px avatar 16px before the text.
            div()
                .absolute()
                .top(px(16.))
                .left_0()
                .right_0()
                .pl(px(16.))
                .flex()
                .flex_row()
                .items_center()
                .child(
                    div()
                        .flex_none()
                        .mr(px(16.))
                        .child(self.call_avatar_picture(
                            &card.picture.0,
                            &person,
                            40.,
                            RingKind::Incoming,
                            "--background-mod-normal",
                            ring_since,
                        )),
                )
                .child(
                    div()
                        .flex_shrink(1.)
                        .min_w(px(0.))
                        .flex()
                        .flex_col()
                        // body-md/semibold and body-sm/normal, both `--text-strong`.
                        .child(
                            div()
                                .truncate()
                                .text_size(px(14.))
                                .line_height(px(18.))
                                .font_weight(gpui::FontWeight(600.))
                                .text_color(dark("--text-strong"))
                                .child(card.name.clone()),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_size(px(12.))
                                .line_height(px(16.))
                                .text_color(dark("--text-strong"))
                                .child(card.subtitle),
                        ),
                )
                .into_any_element()
        } else {
            // `mainChannelInfo_dcNks8`: the 80px avatar with 16px above and below, the title (body-lg/semibold,
            // `--text-strong`, 2px under it, wrapping) and the subtitle (body-md/normal, `--text-default`, 24px under it).
            div()
                .flex()
                .flex_col()
                .items_center()
                .max_w_full()
                .child(div().my(px(16.)).child(self.call_avatar_picture(
                    &card.picture.0,
                    &person,
                    80.,
                    RingKind::Incoming,
                    "--background-surface-high",
                    ring_since,
                )))
                .child(
                    div()
                        .max_w_full()
                        .min_w(px(0.))
                        .mb(px(2.))
                        .text_center()
                        // `title_dcNks8` at the pinned build: 20px at 24px, weight 600.
                        .text_size(px(20.))
                        .line_height(px(24.))
                        .font_weight(gpui::FontWeight(600.))
                        .text_color(color("--text-strong"))
                        .child(card.name.clone()),
                )
                .child(
                    div()
                        .max_w_full()
                        .mb(px(24.))
                        .text_center()
                        // `subtitle_dcNks8` at the pinned build: 16px at 20px.
                        .text_size(px(16.))
                        .line_height(px(20.))
                        .text_color(color("--text-default"))
                        .child(card.subtitle),
                )
                .into_any_element()
        };
        let buttons = self.incoming_buttons(card, live, cx);
        let sizes = self.dmc.incoming_sizes.clone();
        // `root_dcNks8` under the transition's `scale` and `opacity`, moved by the preview's `translateX`.
        let root = div()
            .relative()
            .left(px(shift))
            .min_w(px(min_w))
            .min_h(px(min_h))
            .p(px(16.))
            .rounded(px(8.))
            .bg(if preview {
                dark("--background-surface-high")
            } else {
                color("--background-surface-high")
            })
            .shadow(vec![super::shadow_border(), super::shadow_high()])
            .opacity(opacity)
            .when(scale != 1., |this| this.paint_scale(scale, point(0.5, 0.5)))
            .flex()
            .items_center()
            // `.previewCamera`: `flex-direction: column-reverse; overflow: hidden`.
            .map(|this| {
                if preview {
                    this.flex_col_reverse().overflow_hidden()
                } else {
                    this.flex_col()
                }
            })
            .child(
                canvas(
                    move |bounds, _, _| {
                        sizes.borrow_mut().insert(
                            id,
                            (f32::from(bounds.size.width), f32::from(bounds.size.height)),
                        );
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            .when(preview, |this| {
                this.children(self.incoming_preview_picture())
            })
            .child(header)
            .child(buttons)
            // 760571: "Preview my camera" (8B0UDr), a full-width small secondary button under the row.
            .when(card.can_video && !preview, |this| {
                this.child(self.incoming_preview_button(id, live, cx))
            });
        let wrapper = div()
            .id(gpui::SharedString::from(format!("incoming-call-{id}")))
            // A web view under the card steps aside while it shows (`web_frames.rs`).
            .child(super::web_frames::layer_probe())
            .absolute()
            .left(px(card.origin.0))
            .top(px(card.origin.1))
            .child(root);
        let wrapper = if live {
            let origin = card.origin;
            wrapper
                .on_mouse_down(
                    gpui::MouseButton::Left,
                    cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                        this.dmc.incoming_drag = Some(CardDrag {
                            channel: id,
                            pointer: event.position,
                            from: origin,
                            now: origin,
                            moved: false,
                        });
                        cx.notify();
                    }),
                )
                .on_mouse_move(
                    cx.listener(move |this, event: &gpui::MouseMoveEvent, _, cx| {
                        if let Some(drag) = this.dmc.incoming_drag.as_mut()
                            && drag.channel == id
                            && !drag.moved
                            && event.dragging()
                        {
                            let delta = event.position - drag.pointer;
                            if drag_started(f32::from(delta.x), f32::from(delta.y)) {
                                drag.moved = true;
                                cx.notify();
                            }
                        }
                    }),
                )
                .on_mouse_up(
                    gpui::MouseButton::Left,
                    cx.listener(|this, _: &gpui::MouseUpEvent, _, _| {
                        if this.dmc.incoming_drag.is_some_and(|drag| !drag.moved) {
                            this.dmc.incoming_drag = None;
                        }
                    }),
                )
        } else {
            wrapper
        };
        gpui::deferred(wrapper).with_priority(6).into_any_element()
    }

    /// The camera preview behind the card: the spinner until a picture arrives, the picture, and the two shades
    /// (`.preview_dcNks8:after`: `#18191c` to transparent over the top 84px and back over the bottom 84px).
    fn incoming_preview_picture(&self) -> Vec<AnyElement> {
        let shade = |top: bool| {
            let (from, to) = if top {
                (gpui::rgba(0x18191cff), gpui::rgba(0x18191c00))
            } else {
                (gpui::rgba(0x18191c00), gpui::rgba(0x18191cff))
            };
            div()
                .absolute()
                .left_0()
                .right_0()
                .h(px(84.))
                .map(|this| if top { this.top_0() } else { this.bottom_0() })
                .bg(gpui::linear_gradient(
                    180.,
                    gpui::linear_color_stop(from, 0.),
                    gpui::linear_color_stop(to, 1.),
                ))
                .into_any_element()
        };
        let mut layers = vec![
            div()
                .absolute()
                .inset_0()
                .bg(gpui::rgba(
                    dc_tokens::Theme::Dark.color("--background-mod-normal"),
                ))
                .flex()
                .items_center()
                .justify_center()
                .child(super::voice_view::spinner())
                .into_any_element(),
        ];
        if let Some(image) = self.camera_preview_picture() {
            layers.push(
                div()
                    .absolute()
                    .inset_0()
                    .child(
                        gpui::img(image)
                            .size_full()
                            .object_fit(gpui::ObjectFit::Cover),
                    )
                    .into_any_element(),
            );
        }
        layers.push(shade(true));
        layers.push(shade(false));
        layers
    }

    /// One round button of the card (693409 `l` with `isTrayButton: false` and no caret: `centerButton
    /// fullRegionButton`), coloured `disconnect` or `join`.
    fn incoming_button(
        &self,
        key: String,
        disconnect: bool,
        glyph: &'static str,
        tip: &'static str,
        live: bool,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let (fill, hover, active, tint) = if disconnect {
            (
                "--control-critical-primary-background-default",
                "--control-critical-primary-background-hover",
                "--control-critical-primary-background-active",
                "--control-critical-primary-text-default",
            )
        } else {
            ("--green-360", "--green-360", "--green-360", "--white")
        };
        let button = div()
            .id(gpui::SharedString::from(key.clone()))
            .w(px(66.))
            .h(px(50.))
            .rounded(px(12.))
            .border_1()
            .border_color(color("--border-muted"))
            .bg(color(fill))
            .hover(move |style| style.bg(color(hover)))
            .active(move |style| style.bg(color(active)))
            .transition(Props::BACKGROUND, BUTTON_FILL)
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .child(icon(glyph, 20., tint));
        if live {
            self.with_tip(key, Tip::text(tip, Side::Top), button, cx)
        } else {
            button
        }
    }

    /// `actions_dcNks8`: Dismiss, then Join Video Call when the card can join with video, then Join Call; 8px apart.
    fn incoming_buttons(&self, card: &Card, live: bool, cx: &mut Context<Self>) -> AnyElement {
        let id = card.channel;
        // 404355 with `XSmallIcon` and "Dismiss" (WAI6xu).
        let dismiss = self.incoming_button(
            format!("incoming-dismiss-{id}"),
            true,
            "x_small",
            dc_intl::t!("WAI6xu"),
            live,
            cx,
        );
        // 970636 with `join` (`VideoIcon`, colour `join`): 675991 labels it "Join Video Call" (W68MhH) in a DM.
        let video = card.can_video.then(|| {
            self.incoming_button(
                format!("incoming-join-video-{id}"),
                false,
                "dm_video",
                dc_intl::t!("W68MhH"),
                live,
                cx,
            )
        });
        // 496841 with `PhoneCallIcon` and "Join Call" (0D/6Rz) for a DM or a group DM.
        let join = self.incoming_button(
            format!("incoming-join-{id}"),
            false,
            "dm_call",
            dc_intl::t!("0D/6Rz"),
            live,
            cx,
        );
        let row = div().relative().flex().gap(px(8.));
        if !live {
            return row
                .child(dismiss)
                .children(video)
                .child(join)
                .into_any_element();
        }
        row.child(dismiss.on_click(cx.listener(move |this, _, _, cx| {
            this.tip = None;
            if this.dmc.incoming_preview.take().is_some() {
                this.camera_test_stop(cx);
            }
            this.dismiss_incoming(id, cx)
        })))
        .children(video.map(|button| {
            // `selectVoiceChannel(channel.id, true)`: joins with the camera on.
            button.on_click(cx.listener(move |this, _, _, cx| {
                this.tip = None;
                if this.dmc.incoming_preview.take().is_some() {
                    this.camera_test_stop(cx);
                }
                this.join_dm_call(id, true, cx);
            }))
        }))
        .child(join.on_click(cx.listener(move |this, _, _, cx| {
            this.tip = None;
            if this.dmc.incoming_preview.take().is_some() {
                this.camera_test_stop(cx);
            }
            this.join_dm_call(id, false, cx);
        })))
        .into_any_element()
    }

    /// `previewButton_dcNks8` (16px above): "Preview my camera" (8B0UDr), a full-width small secondary button.
    fn incoming_preview_button(&self, id: Id, live: bool, cx: &mut Context<Self>) -> AnyElement {
        let button = div()
            .id(gpui::SharedString::from(format!("incoming-preview-{id}")))
            .w_full()
            .h(px(32.))
            .mt(px(16.))
            .rounded(px(8.))
            .bg(color("--control-secondary-background-default"))
            .hover(|style| style.bg(color("--control-secondary-background-hover")))
            .active(|style| style.bg(color("--control-secondary-background-active")))
            .rule(Rule::Button)
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .text_size(px(14.))
            .line_height(px(18.))
            .font_weight(gpui::FontWeight(500.))
            .text_color(color("--control-secondary-text-default"))
            .child(dc_intl::t!("8B0UDr"));
        if !live {
            return button.into_any_element();
        }
        button
            .on_click(cx.listener(move |this, _, _, cx| {
                this.dmc.incoming_preview = Some(id);
                this.incoming_preview_start(cx);
            }))
            .into_any_element()
    }

    /// A transparent sheet that follows the pointer while a card is dragged, so a fast drag cannot leave the card
    /// behind (712960 listens on the window).
    fn incoming_drag_sheet(&self, cx: &mut Context<Self>) -> AnyElement {
        gpui::deferred(
            div()
                .id("incoming-drag-sheet")
                .absolute()
                .inset_0()
                // `pointerEvents: none` on the card while it is dragged: the release never lands on its buttons.
                .occlude()
                .on_mouse_move(cx.listener(
                    move |this, event: &gpui::MouseMoveEvent, window, cx| {
                        let size = window.viewport_size();
                        let sizes = this.dmc.incoming_sizes.clone();
                        if let Some(drag) = this.dmc.incoming_drag.as_mut() {
                            let delta = event.position - drag.pointer;
                            let card = sizes
                                .borrow()
                                .get(&drag.channel)
                                .copied()
                                .unwrap_or(VOICE_CARD);
                            // `maxX` / `maxY` of the draggable are the window's size.
                            drag.now = clamp_drag(
                                drag.from.0 + f32::from(delta.x),
                                drag.from.1 + f32::from(delta.y),
                                card,
                                (f32::from(size.width), f32::from(size.height)),
                            );
                            cx.notify();
                        }
                    },
                ))
                .on_mouse_up(
                    gpui::MouseButton::Left,
                    cx.listener(|this, _: &gpui::MouseUpEvent, _, cx| {
                        // `onDragEnd` -> `INCOMING_CALL_MOVE {x: left, y: top}`.
                        if let Some(drag) = this.dmc.incoming_drag.take() {
                            this.dmc.incoming_origin = Some(drag.now);
                            this.dmc.incoming_places.insert(drag.channel, drag.now);
                        }
                        cx.notify();
                    }),
                ),
        )
        .with_priority(6)
        .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dc_voice::sound::Handle;
    use std::cell::RefCell;

    /// The loops a recorder was asked for: the sound, the session and the handle.
    type Started = Rc<RefCell<Vec<(&'static str, u64, Handle)>>>;

    /// A player that only records what it was asked to loop and hands back the handles.
    fn recorder() -> (Started, impl Fn(&'static str, u64) -> Option<Handle>) {
        let started = Rc::new(RefCell::new(Vec::new()));
        let log = started.clone();
        (started, move |name, session| {
            let handle = Handle::new();
            log.borrow_mut().push((name, session, handle.clone()));
            Some(handle)
        })
    }

    #[test]
    fn ending_the_session_stops_the_outgoing_ring_for_good() {
        let (started, play) = recorder();
        let mut ring = RingAudio::for_session(7);
        ring.reconcile_with(Some("call_calling"), 7, &play);
        assert_eq!(ring.playing(), Some("call_calling"));
        let handle = started.borrow()[0].2.clone();
        ring.end();
        assert!(handle.is_stopped(), "the loop stops with the session");
        assert_eq!(ring.playing(), None);
        // The ended view keeps ticking with a stale call: nothing rings.
        ring.reconcile_with(Some("call_calling"), 7, &play);
        ring.reconcile_with(Some("call_ringing"), 7, &play);
        assert_eq!(started.borrow().len(), 1);
        assert_eq!(ring.playing(), None);
    }

    #[test]
    fn a_ring_of_another_session_stops_and_never_restarts() {
        let (started, play) = recorder();
        let mut ring = RingAudio::for_session(3);
        ring.reconcile_with(Some("call_ringing"), 3, &play);
        assert_eq!(
            started.borrow()[0].1,
            3,
            "the loop is started under its session"
        );
        let handle = started.borrow()[0].2.clone();
        // Some path ended session 3 without telling this ring: the next reconcile silences it.
        ring.reconcile_with(Some("call_ringing"), 4, &play);
        assert!(handle.is_stopped());
        assert_eq!(ring.playing(), None);
        assert_eq!(started.borrow().len(), 1);
    }

    #[test]
    fn a_dropped_ring_stops_its_loop() {
        let (started, play) = recorder();
        let mut ring = RingAudio::for_session(1);
        ring.reconcile_with(Some("call_ringing"), 1, &play);
        let handle = started.borrow()[0].2.clone();
        drop(ring);
        assert!(handle.is_stopped());
    }

    #[test]
    fn the_ring_still_follows_the_calls_within_a_session() {
        let (started, play) = recorder();
        let mut ring = RingAudio::for_session(1);
        ring.reconcile_with(Some("call_calling"), 1, &play);
        ring.reconcile_with(Some("call_calling"), 1, &play);
        assert_eq!(started.borrow().len(), 1, "the same ring keeps playing");
        ring.reconcile_with(Some("call_ringing"), 1, &play);
        assert!(started.borrow()[0].2.is_stopped());
        assert_eq!(ring.playing(), Some("call_ringing"));
        ring.reconcile_with(None, 1, &play);
        assert!(started.borrow()[1].2.is_stopped());
        assert_eq!(ring.playing(), None);
    }

    #[test]
    fn an_incoming_call_rings_before_an_outgoing_one() {
        let both = RingInputs {
            incoming: true,
            outgoing: true,
            streamer_sounds_off: false,
        };
        assert_eq!(ring_sound(both), Some("call_ringing"));
        let out = RingInputs {
            incoming: false,
            outgoing: true,
            ..RingInputs::default()
        };
        assert_eq!(ring_sound(out), Some("call_calling"));
        assert_eq!(ring_sound(RingInputs::default()), None);
    }

    #[test]
    fn streamer_mode_silences_both_rings() {
        let inputs = RingInputs {
            incoming: true,
            outgoing: true,
            streamer_sounds_off: true,
        };
        assert_eq!(ring_sound(inputs), None);
    }

    #[test]
    fn the_first_card_is_centred_and_later_cards_step_down_right() {
        assert_eq!(card_origin(1280., 720., 0., None), (524., 202.5));
        assert_eq!(card_origin(1280., 720., 10., None), (534., 212.5));
    }

    #[test]
    fn a_dragged_card_returns_only_while_it_fits() {
        assert_eq!(card_origin(1280., 720., 0., Some((100., 50.))), (100., 50.));
        assert_eq!(
            card_origin(1280., 720., 10., Some((100., 50.))),
            (110., 60.)
        );
        // Off the right edge of a smaller window: back to the centre.
        assert_eq!(card_origin(300., 720., 0., Some((100., 50.))), (34., 202.5));
    }

    #[test]
    fn one_ring_in_a_thousand_is_a_variant() {
        assert_eq!(ring_variant(1, 0), "call_ringing");
        assert_eq!(ring_variant(1000, 7), "call_ringing");
        assert_eq!(ring_variant(500, 0), "call_ringing_beat");
        assert_eq!(ring_variant(500, 1), "call_ringing_snow_halation");
    }

    #[test]
    fn the_card_springs_from_seventy_percent_and_transparent() {
        assert_eq!(
            (CARD_SPRING.tension, CARD_SPRING.friction, CARD_SPRING.mass),
            (500., 18., 1.)
        );
        const { assert!(CARD_SPRING.clamp) };
        assert_eq!(card_pose(0.), (0.7, 0.));
        assert_eq!(card_pose(1.), (1., 1.));
        let (scale, opacity) = card_pose(0.5);
        assert!((scale - 0.85).abs() < 1e-6 && (opacity - 0.5).abs() < 1e-6);
    }

    #[test]
    fn the_card_sizes_follow_its_kind() {
        assert_eq!(VOICE_CARD, (232., 267.));
        assert_eq!(VIDEO_CARD, (232., 315.));
        assert_eq!(PREVIEW_CARD, (475., 267.));
        assert_eq!(
            (PREVIEW_SPRING.tension, PREVIEW_SPRING.friction),
            (210., 20.)
        );
        const { assert!(PREVIEW_SPRING.clamp) };
    }

    #[test]
    fn the_preview_widens_about_the_centre() {
        assert_eq!(preview_box(VIDEO_CARD, 0.), (232., 315., 0.));
        assert_eq!(preview_box(VIDEO_CARD, 1.), (475., 267., -121.5));
        let (w, h, shift) = preview_box(VIDEO_CARD, 0.5);
        assert_eq!((w, h, shift), (353.5, 291., -60.75));
    }

    #[test]
    fn a_press_becomes_a_drag_three_pixels_away() {
        assert!(!drag_started(2., 2.));
        assert!(!drag_started(0., 2.9));
        assert!(drag_started(3., 0.));
        assert!(drag_started(-2.2, 2.2));
    }

    #[test]
    fn a_drag_stays_inside_the_window_by_the_cards_own_size() {
        assert_eq!(clamp_drag(-20., 30., VOICE_CARD, (1280., 720.)), (0., 30.));
        assert_eq!(
            clamp_drag(1200., 600., VIDEO_CARD, (1280., 720.)),
            (1048., 405.)
        );
        // Taller than the window: the top stays in it.
        assert_eq!(clamp_drag(10., 50., VIDEO_CARD, (800., 300.)), (10., 0.));
    }
    #[test]
    fn a_ring_starts_at_its_first_keyframe() {
        let (one, two): (Id, Id) = (1, 2);
        let mut starts = HashMap::new();
        ring_starts(&mut starts, &[one], &[], true, 1000.);
        assert_eq!(starts.get(&one), Some(&1000.));
        // Later frames keep the phase; a second card starts its own.
        ring_starts(&mut starts, &[one, two], &[], true, 3000.);
        assert_eq!(starts.get(&one), Some(&1000.));
        assert_eq!(starts.get(&two), Some(&3000.));
        // No ring while the window is unfocused; the focus coming back starts it again.
        ring_starts(&mut starts, &[one, two], &[], false, 4000.);
        assert!(starts.is_empty());
        ring_starts(&mut starts, &[one], &[two], true, 9000.);
        assert_eq!(starts.get(&one), Some(&9000.));
        assert_eq!(starts.get(&two), None);
        // A leaving card keeps its phase; a gone one is forgotten.
        ring_starts(&mut starts, &[], &[one], true, 9500.);
        assert_eq!(starts.get(&one), Some(&9000.));
        ring_starts(&mut starts, &[], &[], true, 9600.);
        assert!(starts.is_empty());
        // The pulse starts from its first keyframe: the ring is clear and at its rest size.
        assert_eq!(
            super::super::dm_call_view::pulse(RingKind::Incoming, 0.),
            (0., 1.)
        );
    }
}
