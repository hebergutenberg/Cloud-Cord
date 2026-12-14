//! Jumping to a message that may not be loaded, and the window that follows it.
//!
//! The store keeps a window of a channel's messages that may stop short of the newest one (`ChannelMessages`,
//! `dc_state::message_window`). A jump (`MessageActions.jumpToMessage`, module 138399) loads a page `around` the
//! message when the window does not cover it, then the view scrolls the message to the middle and flashes it
//! (module 891522: `scrollToMessage`, `getOffsetOrientationFromNode`, the `flash` wrapper `ts`). Scrolling a window
//! that is not at the newest message loads `before` and `after` pages (`ScrollManager.loadMore`).

use super::{Root, Row, color, motion};
use crate::net::Request;
use dc_state::Id;
use dc_state::message_window::{self, FetchSpec, Jump};
use gpui::{AnyElement, Context, ListOffset, Window, div, prelude::*, px};

/// `ts`: the flash wrapper keeps `data-flash` for this long.
const FLASH_MS: f64 = 2000.;
/// `.full-motion .flash_EajVQV`: the background and the overlay fade out over this.
const FADE_OUT: motion::Css = motion::Css::new(600., motion::Ease::Ease).full_motion();
/// `.full-motion .flash_EajVQV[data-flash=true]`: they fade in over this.
const FADE_IN: motion::Css = motion::Css::new(200., motion::Ease::Ease).full_motion();
/// `flashPulse_EajVQV`: `.6s ease-in-out`, opacity 1 at 0, 40, 80 and 100 percent and 0 at 20 and 60.
const PULSE_MS: f64 = 600.;
const PULSE: [(f32, f32); 6] = [
    (0., 1.),
    (0.2, 0.),
    (0.4, 1.),
    (0.6, 0.),
    (0.8, 1.),
    (1., 1.),
];
/// The pulse starts when the flashed row has not moved for three animation frames (`ts`).
const PULSE_DELAY_MS: f64 = 50.;
/// `scrollManager.loadMore` and `getOffsetToTriggerLoading`: a load starts this close to the edge of the content.
const TRIGGER: f32 = 500.;
/// `getOffsetOrientationFromNode`: the gap above the target and the nudge of the middle (`-8`).
const TOP_PADDING: f32 = 16.;
const TOP_PADDING_UNREAD: f32 = 32.;
/// `newMessageBarBuffer`: forum posts leave room for their taller header bar above the message.
const TOP_PADDING_UNREAD_FORUM: f32 = 64.;
const MIDDLE_NUDGE: f32 = 8.;
/// Minimum rows above the viewport top before a `before` load starts when skeleton rows precede the window.
const BEFORE_TRIGGER_ROWS: usize = 5;
/// Frames a jump waits for its row to be measured before it gives up.
const MAX_FRAMES: u32 = 40;

/// Which side of the loaded window is close enough to the viewport to fetch another page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum EdgeLoad {
    Before,
    After,
}

/// What `load_when_near_the_edge` checks against the viewport and row layout.
#[derive(Clone, Copy, Debug)]
pub(super) struct EdgeQuery {
    pub has_more_before: bool,
    pub has_more_after: bool,
    pub history_blocked: bool,
    pub viewport_height: f32,
    pub top_ix: usize,
    pub top_offset_in_item: f32,
    pub scroll_into: f32,
    /// Index of the first non-`SkeletonBefore` row (`0` when no leading skeleton is present).
    pub first_real_row: usize,
    /// Pixels from `first_real_row`'s top edge to the viewport top (`viewport.top() - bounds.top()`), when measured.
    /// Negative when `first_real_row` sits visibly inside the viewport (meaning leading skeletons are on screen).
    /// `None` when unmeasured or beyond the list's leading overdraw (more than 1000 px above).
    pub first_real_distance_above_top: Option<f32>,
    /// Index of the last row before any trailing `SkeletonAfter` / `Spacer` rows.
    pub last_real_row: Option<usize>,
    /// Pixels from the viewport bottom to the bottom of `last_real_row`, when measured.
    /// `None` when that row lies beyond the list's trailing overdraw (more than 1000 px below).
    pub last_real_distance_from_viewport_bottom: Option<f32>,
}

/// Whether an edge fetch should run, and whether it may truncate the far end of the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum EdgeLoadPlan {
    Load { truncate: bool },
    Skip,
}

/// Whether enough of the list has been measured to run an edge fetch.
///
/// Unmeasured rows report zero height right after a rebuild, so normally we wait for `max_offset > viewport_height`.
/// When the first real row *has* already been measured and lies within `trigger` px above (or visibly inside,
/// negative distance) the viewport top, allow loading immediately so visible `SkeletonBefore` placeholders auto-fill
/// without requiring a manual scroll nudge.
pub(super) fn can_edge_load(
    max_offset: f32,
    viewport_height: f32,
    first_real_distance_above_top: Option<f32>,
    trigger: f32,
) -> bool {
    max_offset > viewport_height
        || first_real_distance_above_top.is_some_and(|above| above <= trigger)
}

/// Decides whether the current scroll position is within `TRIGGER` of a loadable window edge
/// (`ScrollManager.isInScrollTriggerLoadingRegion`, module 891522).
///
/// The list only measures items inside the viewport plus overdraw, so unmeasured skeleton rows
/// contribute zero height to the scrollbar metrics. Checking the last real row's measured distance
/// from the viewport bottom avoids falsely treating unmeasured trailing content as within `TRIGGER`.
#[cfg(test)]
pub(super) fn edge_to_load(query: EdgeQuery) -> Option<EdgeLoad> {
    edge_to_load_with(query, TRIGGER)
}

pub(super) fn edge_to_load_with(query: EdgeQuery, trigger: f32) -> Option<EdgeLoad> {
    if query.viewport_height <= 0. {
        return None;
    }
    let first_real = query.first_real_row;
    let last_real = query.last_real_row?;
    if last_real < first_real {
        return None;
    }
    let near_before = if !query.has_more_before || query.history_blocked {
        false
    } else if query
        .first_real_distance_above_top
        .is_some_and(|above| above <= trigger)
    {
        // Covers bottom-aligned lists pinned to the end (`top_ix == rows.len()`) where
        // `logical_scroll_top` sits past the last row even when leading skeletons are on screen.
        true
    } else if first_real > 0 {
        query.top_ix < first_real
            || (query.top_ix == first_real && query.top_offset_in_item <= trigger)
            || query.top_ix <= first_real + BEFORE_TRIGGER_ROWS
    } else {
        query.scroll_into <= trigger
    };
    let near_after = if !query.has_more_after {
        false
    } else if query.top_ix > last_real {
        true
    } else {
        query
            .last_real_distance_from_viewport_bottom
            .is_some_and(|distance| distance <= trigger)
    };
    if near_before {
        Some(EdgeLoad::Before)
    } else if near_after {
        Some(EdgeLoad::After)
    } else {
        None
    }
}

/// Guards an edge load from truncating away the message currently anchored at the top of the view.
#[cfg(test)]
pub(super) fn edge_load_plan(
    direction: EdgeLoad,
    loaded_len: usize,
    limit: usize,
    anchor_msg_index: Option<usize>,
) -> EdgeLoadPlan {
    edge_load_plan_with(
        direction,
        loaded_len,
        limit,
        anchor_msg_index,
        message_window::TRUNCATE_LIMIT,
        message_window::TRUNCATE_KEEP,
    )
}

pub(super) fn edge_load_plan_with(
    direction: EdgeLoad,
    loaded_len: usize,
    limit: usize,
    anchor_msg_index: Option<usize>,
    truncate_limit: usize,
    truncate_keep: usize,
) -> EdgeLoadPlan {
    let projected = loaded_len.saturating_add(limit);
    if projected <= truncate_limit {
        return EdgeLoadPlan::Load { truncate: true };
    }
    let anchor_survives = match (direction, anchor_msg_index) {
        (_, None) => true,
        (EdgeLoad::Before, Some(index)) => index.saturating_add(limit) < truncate_keep,
        (EdgeLoad::After, Some(index)) => index >= projected.saturating_sub(truncate_keep),
    };
    if anchor_survives {
        EdgeLoadPlan::Load { truncate: true }
    } else {
        EdgeLoadPlan::Skip
    }
}

/// Whether the view should hold a scroll anchor across a row rebuild instead of following the end.
/// A detached window (`has_more_after`) never follows the end (`isPinned`, module 891522).
pub(super) fn should_preserve_scroll_anchor(
    window_detached: bool,
    is_scrolled_to_end: Option<bool>,
    logical_top_ix: usize,
    item_count: usize,
) -> bool {
    if window_detached {
        return true;
    }
    is_scrolled_to_end != Some(true) && logical_top_ix < item_count
}

/// Picks the message to land on when `target` is absent from `ids` (oldest first): the next newer
/// message, or the newest one when `target` is past the end (`it` of module 891522).
pub(super) fn resolve_anchor_message(ids: &[Id], target: Id) -> Option<Id> {
    if ids.is_empty() {
        return None;
    }
    if ids.contains(&target) {
        return Some(target);
    }
    ids.iter()
        .copied()
        .find(|id| *id > target)
        .or_else(|| ids.last().copied())
}

/// Whether an initial latest-page load (`Update::Messages`) must be ignored because the channel
/// already holds or is loading a jumped window.
pub(super) fn should_ignore_initial_load(
    window: &message_window::ChannelWindow,
    pending_jump_for_channel: bool,
) -> bool {
    pending_jump_for_channel || window.has_more_after || window.jump_target_id.is_some()
}

#[derive(Default)]
pub(super) struct JumpUi {
    pending: Option<Pending>,
    flash: Option<Flash>,
    /// The channel a route with a message opens: its first page is the jump's, not the newest.
    route: Option<(Id, Id)>,
    /// Post-rebuild animation frames reserved to re-check edge loading once visible rows are measured.
    edge_recheck_frames: u8,
}

struct Pending {
    channel: Id,
    message: Id,
    flash: bool,
    sequence: u64,
    anchored: bool,
    frames: u32,
    last_at: Option<f32>,
}

#[derive(Clone, Copy)]
struct Flash {
    channel: Id,
    message: Id,
    sequence: u64,
    started: f64,
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or_default()
}

/// Where the target's top sits in the scroller after a jump (`getOffsetOrientationFromNode(node, "middle", pad)`):
/// `scrollTop = min(top - H / 2 + h / 2 - 8, top - pad)`, so the node's top is `max(H / 2 - h / 2 + 8, pad)` below
/// the top of the viewport.
pub(super) fn middle_offset(viewport: f32, row: f32, padding: f32) -> f32 {
    (viewport / 2. - row / 2. + MIDDLE_NUDGE).max(padding)
}

/// The flash of a message at `elapsed` ms: how opaque the background is and the overlay, and where the pulse is.
/// `None` once it has faded out.
pub(super) fn flash_at(elapsed: f64) -> Option<(bool, f64)> {
    if elapsed < 0. {
        return Some((true, 0.));
    }
    if elapsed >= FLASH_MS + FADE_OUT.duration_ms {
        return None;
    }
    Some((elapsed < FLASH_MS, elapsed))
}

/// The overlay's opacity from the pulse animation, `None` outside it.
pub(super) fn pulse_opacity(elapsed: f64) -> Option<f32> {
    let into = elapsed - PULSE_DELAY_MS;
    (0. ..PULSE_MS)
        .contains(&into)
        .then(|| motion::keyframes(&PULSE, motion::Ease::EaseInOut, (into / PULSE_MS) as f32))
}

impl Root {
    /// The guild a channel belongs to, or `None` for a direct message.
    fn guild_containing(&self, channel: Id) -> Option<Id> {
        self.stores
            .guilds
            .iter()
            .find(|guild| {
                guild.channels.iter().any(|known| known.id == channel)
                    || guild.threads.iter().any(|known| known.id == channel)
            })
            .map(|guild| guild.id)
    }

    /// Whether the open channel's window stops short of its newest message (`messages.hasMoreAfter`).
    pub(super) fn window_detached(&self) -> bool {
        self.channel.is_some_and(|channel| {
            self.stores
                .windows
                .get(&channel)
                .is_some_and(|window| window.has_more_after)
        })
    }

    /// The page size of the window now (module 326337).
    pub(super) fn page(&self) -> u32 {
        message_window::page_size(self.viewport.1, false, 16.)
    }

    /// `MessageManager` on a channel select (module 123363): the jump state is cleared, and the channel's newest
    /// page is fetched unless the route carries a message, which is fetched instead.
    pub(super) fn open_channel_messages(&mut self, channel: Id) {
        self.open_channel_messages_reselecting(channel, false);
    }

    pub(super) fn open_channel_messages_reselecting(&mut self, channel: Id, same_channel: bool) {
        super::motion::arrival::clear();
        super::motion::reactions::clear();
        self.jump.pending = None;
        self.jump.flash = None;
        self.jump.edge_recheck_frames = 0;
        // Mark Unread holds a channel only while it stays open: coming back to it reads it again (module 218461,
        // `eZ` takes the channel out of the held set when another one is selected).
        if let Some(state) = self.stores.read_states.states.get_mut(&channel) {
            state.manual = false;
        }
        if let Some(window) = self.stores.windows.get_mut(&channel) {
            window.jump_target_id = None;
            window.jumped = false;
        }
        // 123363 on `CHANNEL_SELECT`: kept messages holding a link that has expired or expires within the hour are
        // cleared ("Found expired attachment link, clearing messages"), so the page fetched next brings fresh links
        // and their pictures load instead of answering 404.
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_millis() as u64);
        if self.stores.messages.get(&channel).is_some_and(|messages| {
            messages
                .iter()
                .any(|message| super::cdn::message_links_expiring(message, now))
        }) {
            tracing::debug!("found expired attachment link, clearing messages");
            self.stores.clear_messages(channel);
        }
        if self.jump.route.is_some_and(|(routed, _)| routed == channel) {
            return;
        }
        if !(same_channel && self.stores.window(channel).ready)
            && self.better_backreading_open_channel(channel)
        {
            return;
        }
        // A channel with nothing loaded draws the page kept of it (`page_shelf`) while its page is asked for: the
        // window stays stale, so the request below still goes out.
        self.paint_kept_page(channel);
        // 123363 `P` on `CHANNEL_SELECT`: a channel whose messages are loading, or loaded and kept current by the
        // gateway since this session opened (`ready`; READY makes every window stale), is not fetched again.
        if !self
            .stores
            .windows
            .get(&channel)
            .is_some_and(|window| window.loading_more || window.ready)
        {
            if let Some(window) = self.stores.windows.get_mut(&channel) {
                window.error = false;
            }
            super::plugin_hooks::message_fetch_timer::begin_fetch(channel);
            let _ = self.requests.send(Request::LoadMessages { channel });
        } else if self.channel == Some(channel) {
            // What the arriving page would have done: the newest messages are on screen, so they are read.
            self.read_current_channel();
        }
    }

    /// Whether any jump scroll is currently waiting to land.
    pub(super) fn jump_pending(&self) -> bool {
        self.jump.pending.is_some()
    }

    /// Whether a jump scroll is pending for `channel`.
    pub(super) fn jump_pending_for(&self, channel: Id) -> bool {
        self.jump
            .pending
            .as_ref()
            .is_some_and(|pending| pending.channel == channel)
    }

    /// Called after `self.list.reset(...)` in `rebuild_rows`: if a jump is mid-flight, re-anchor it
    /// on the next frame instead of letting the reset leave `bounds_for_item` unmeasured.
    pub(super) fn on_rows_rebuilt(&mut self) {
        if let Some(pending) = self.jump.pending.as_mut() {
            pending.anchored = false;
            pending.frames = 0;
            pending.last_at = None;
        }
    }

    /// The one way to go to a message (`jumpToMessage`): opens its channel when another one is open, loads the page
    /// around it when the window does not cover it, then scrolls to it and flashes it.
    pub(super) fn jump_to_message_id(
        &mut self,
        channel: Id,
        message: Id,
        flash: bool,
        return_to: Option<Id>,
    ) {
        self.jump_to_message_in(None, channel, message, flash, return_to);
    }

    /// [`Self::jump_to_message_id`] with an optional guild hint for threads not yet in `guild.threads`
    /// (such as archived threads returned in search results).
    pub(super) fn jump_to_message_in(
        &mut self,
        guild_hint: Option<Id>,
        channel: Id,
        message: Id,
        flash: bool,
        return_to: Option<Id>,
    ) {
        if self.channel != Some(channel) {
            self.jump.route = Some((channel, message));
            match self.guild_containing(channel).or(guild_hint) {
                Some(guild) => self.select(guild, Some(channel)),
                None => self.select_home(Some(channel)),
            }
            self.jump.route = None;
        }
        if flash {
            super::plugin_hooks::better_backreading::clear_opening_offset(channel);
        }
        let spec = FetchSpec {
            channel,
            limit: super::plugin_hooks::better_backreading::message_count(
                message_window::JUMP_PAGE,
            ),
            jump: Some(Jump::to_message(message, flash, return_to)),
            last_message_id: self.stores.read_states.latest.get(&channel).copied(),
            started_ms: now_ms(),
            ..FetchSpec::default()
        };
        self.fetch(spec);
    }

    /// Brings a message of the open channel into view without a flash (`jumpToMessage` with `flash: false`): the
    /// new-messages bar and the keyboard's jump to the oldest unread message.
    pub(super) fn scroll_to_message(&mut self, message: Id) {
        if let Some(channel) = self.channel {
            self.jump_to_message_id(channel, message, false, None);
        }
    }

    /// Scrolls to the earliest message of `channel`, fetching the oldest page when `has_more_before`.
    pub(super) fn jump_to_top(&mut self, channel: Id) {
        if let Some(first) = self
            .stores
            .messages
            .get(&channel)
            .and_then(|list| list.first())
            .filter(|_| !self.stores.window(channel).has_more_before)
            .map(|msg| msg.id)
        {
            self.jump_to_message_id(channel, first, false, None);
        } else {
            self.jump_to_message_id(channel, channel, false, None);
        }
    }

    /// `jumpToPresent(channel, limit)`: drops the window and shows the newest page.
    pub(super) fn jump_to_present_with(&mut self, limit: u32) {
        let Some(channel) = self.channel else {
            return;
        };
        super::unread::set_window_detached(channel, false);
        self.better_backreading_clear_channel(channel);
        let spec = FetchSpec {
            channel,
            limit,
            jump: Some(Jump::to_present()),
            started_ms: now_ms(),
            ..FetchSpec::default()
        };
        self.fetch(spec);
    }

    /// `fetchMessages`: the store decides whether the window can answer, else the request goes out.
    pub(super) fn fetch_window_spec(&mut self, spec: FetchSpec) {
        self.fetch(spec);
    }

    fn fetch(&mut self, spec: FetchSpec) {
        let channel = spec.channel;
        if self.stores.fetch_messages(&spec) {
            let _ = self.requests.send(Request::FetchMessages { spec });
        } else {
            self.after_window_change(channel, None);
        }
    }

    /// `LOAD_MESSAGES_SUCCESS` for a page the window asked for.
    pub(super) fn window_loaded(
        &mut self,
        spec: FetchSpec,
        page: serde_json::Value,
        cx: &mut Context<Self>,
    ) {
        let channel = spec.channel;
        // Not in the pinned client: the plugins' look at a loaded page (`plugin_hooks.rs`).
        let newest = spec.before.is_none() && spec.after.is_none() && spec.jump.is_none();
        let first = spec.before.is_some()
            && page
                .as_array()
                .is_some_and(|list| list.len() < spec.limit as usize);
        let page = self
            .plugins_loaded_page(channel, newest, first, &page)
            .unwrap_or(page);
        let anchor = self.scroll_anchor();
        if Some(channel) == self.channel {
            self.sync_window_scroll_state(channel);
        }
        self.stores.messages_loaded(&spec, &page);
        self.message_peek_on_messages_loaded(channel);
        self.reinsert_local_sends(channel);
        self.after_window_change(channel, Some(anchor));
        cx.notify();
    }

    /// Rebuilds what the window shows and starts the scroll it asks for: the jump target, the end for a jump to
    /// the present, or the place the view was at (`anchor`) after a page was added above or below it.
    fn after_window_change(&mut self, channel: Id, anchor: Option<Option<(Id, f32)>>) {
        if Some(channel) != self.channel {
            self.request_images();
            return;
        }
        let anchor = anchor.unwrap_or_else(|| self.scroll_anchor());
        let window = self.stores.window(channel);
        // Reading a channel acks its newest message: not while the window is somewhere else.
        if !window.has_more_after {
            self.read_current_channel();
        }
        self.rebuild_rows();
        let needs_recheck = window.has_more_before || window.has_more_after;
        if window.jumped_to_present && !window.has_more_after {
            self.list.scroll_to_end();
            self.jump.pending = None;
            if let Some(w) = self.stores.windows.get_mut(&channel) {
                w.clear_jump();
            }
        } else if let (true, Some(target)) = (window.jumped, window.jump_target_id) {
            self.jump.flash = None;
            self.jump.pending = Some(Pending {
                channel,
                message: target,
                flash: window.jump_flash,
                sequence: window.jump_sequence_id,
                anchored: false,
                frames: 0,
                last_at: None,
            });
        } else if self.jump.pending.is_none() {
            self.restore_scroll_anchor(anchor);
        }
        self.jump.edge_recheck_frames = if needs_recheck { 2 } else { 0 };
        self.request_images();
        self.ready = true;
    }

    /// The message at the top of the view and how far into it the view starts, to hold the place while rows are
    /// added around it. `None` when the view follows the end.
    pub(super) fn scroll_anchor(&self) -> Option<(Id, f32)> {
        let top = self.list.logical_scroll_top();
        if !should_preserve_scroll_anchor(
            self.window_detached(),
            self.list.is_scrolled_to_end(),
            top.item_ix,
            self.list.item_count(),
        ) {
            return None;
        }
        let channel = self.channel?;
        let messages = self.stores.messages.get(&channel)?;
        if let Some((at, row)) =
            self.rows
                .iter()
                .enumerate()
                .skip(top.item_ix)
                .find_map(|(at, row)| match row {
                    Row::Message { index, .. } => Some((at, messages.get(*index)?.id)),
                    _ => None,
                })
        {
            let offset = if at == top.item_ix {
                f32::from(top.offset_in_item)
            } else {
                let above: f32 = (top.item_ix..at)
                    .map(|ix| self.row_height_for_anchor(ix))
                    .sum();
                negative_anchor_offset(f32::from(top.offset_in_item), above)
            };
            return Some((row, offset));
        }
        // Scrolled past the last message into trailing skeleton rows in a detached window: anchor on the last
        // real message so an `after` fetch does not snap the list to the end of the new page.
        self.rows[..top.item_ix.min(self.rows.len())]
            .iter()
            .rev()
            .find_map(|row| match row {
                Row::Message { index, .. } => Some((messages.get(*index)?.id, 0.)),
                _ => None,
            })
    }

    /// Scrolls the rows back to `anchor` after a rebuild.
    pub(super) fn restore_scroll_anchor(&mut self, anchor: Option<(Id, f32)>) {
        if self.jump.pending.is_some() {
            return;
        }
        let Some((message, offset)) = anchor else {
            return;
        };
        if let Some(row) = self.row_of(message) {
            if offset < 0. {
                self.list.scroll_to(ListOffset {
                    item_ix: row,
                    offset_in_item: px(0.),
                });
                self.list.scroll_by(px(offset));
            } else {
                self.list.scroll_to(ListOffset {
                    item_ix: row,
                    offset_in_item: px(offset),
                });
            }
            return;
        }
        // The anchored message left the window (e.g. deleted): land on the nearest surviving message instead
        // of leaving the reset bottom-aligned list snapped to the bottom.
        let fallback = self.channel.and_then(|channel| {
            let messages = self.stores.messages.get(&channel)?;
            let ids = visible_row_message_ids(&self.rows, messages);
            resolve_anchor_message(&ids, message)
        });
        if let Some(row) = fallback.and_then(|id| self.row_of(id)) {
            self.list.scroll_to(ListOffset {
                item_ix: row,
                offset_in_item: px(0.),
            });
        }
    }

    /// The row that draws `message` in the open channel.
    fn row_of(&self, message: Id) -> Option<usize> {
        let messages = self.stores.messages.get(&self.channel?)?;
        let index = messages.iter().position(|known| known.id == message)?;
        self.rows
            .iter()
            .position(|row| matches!(row, Row::Message { index: at, .. } if *at == index))
    }

    /// The row of the earliest loaded message in the open channel (fallback when jumping to a channel ID).
    fn first_message_row(&self) -> Option<usize> {
        self.rows
            .iter()
            .position(|row| matches!(row, Row::Message { .. }))
    }

    /// Whether the open channel list is following the bottom rather than detached or scrolled up.
    pub(super) fn is_at_bottom(&self) -> bool {
        !self.window_detached()
            && (self.list.logical_scroll_top().item_ix >= self.list.item_count()
                || self.list.is_scrolled_to_end() == Some(true))
    }

    /// Synchronizes the open channel's `at_bottom` and `anchor_message_id` fields before a window transition.
    pub(super) fn sync_window_scroll_state(&mut self, channel: Id) {
        let at_bottom = self.is_at_bottom();
        let anchor = if at_bottom {
            None
        } else {
            self.scroll_anchor().map(|(id, _)| id)
        };
        if let Some(state) = self.stores.windows.get_mut(&channel) {
            state.at_bottom = at_bottom;
            state.anchor_message_id = anchor;
        }
    }

    /// Called every frame, before the rows are built: moves a jump along, starts the loads the scroll position
    /// asks for, and tells the store whether the view is at the bottom.
    pub(super) fn pump_window(&mut self, window: &mut Window) {
        let Some(channel) = self.channel else {
            return;
        };
        self.sync_window_scroll_state(channel);
        if self
            .jump
            .flash
            .is_some_and(|flash| flash_at(motion::now() - flash.started).is_none())
        {
            self.jump.flash = None;
        }
        if self.jump.pending.is_some() {
            self.advance_jump(window);
            return;
        }
        if self.load_when_near_the_edge(channel) {
            self.jump.edge_recheck_frames = 0;
        } else if self.jump.edge_recheck_frames > 0 {
            self.jump.edge_recheck_frames -= 1;
            window.request_animation_frame();
        }
        self.better_backreading_on_pump(channel);
    }

    /// The scroll of a jump: first the target's row goes to the top of the list, which makes the list measure it,
    /// then the list is moved so the row sits where `getOffsetOrientationFromNode` puts it.
    fn advance_jump(&mut self, window: &mut Window) {
        let Some(mut pending) = self.jump.pending.take() else {
            return;
        };
        if Some(pending.channel) != self.channel {
            return;
        }
        if self.stores.window(pending.channel).loading_more {
            self.jump.pending = Some(pending);
            return;
        }
        let resolved = self
            .row_of(pending.message)
            .map(|row| (row, pending.message))
            .or_else(|| {
                (pending.message == pending.channel).then(|| {
                    let row = self.first_message_row()?;
                    let target_id = match self.rows.get(row) {
                        Some(Row::Message { index, .. }) => self
                            .stores
                            .messages
                            .get(&pending.channel)?
                            .get(*index)
                            .map_or(pending.message, |m| m.id),
                        _ => pending.message,
                    };
                    Some((row, target_id))
                })?
            })
            .or_else(|| {
                let messages = self.stores.messages.get(&pending.channel)?;
                let ids: Vec<Id> = messages.iter().map(|known| known.id).collect();
                let nearest = resolve_anchor_message(&ids, pending.message)?;
                Some((self.row_of(nearest)?, nearest))
            });
        let Some((row, target_id)) = resolved else {
            return;
        };
        pending.message = target_id;
        if !pending.anchored {
            if let Some(saved_offset) = super::plugin_hooks::better_backreading::take_opening_offset(
                pending.channel,
                pending.message,
            ) {
                self.list.scroll_to(ListOffset {
                    item_ix: row,
                    offset_in_item: px(saved_offset),
                });
                self.finish_jump(&pending);
                return;
            }
            self.list.scroll_to(ListOffset {
                item_ix: row,
                offset_in_item: px(0.),
            });
            pending.anchored = true;
            pending.last_at = None;
            self.jump.pending = Some(pending);
            window.request_animation_frame();
            return;
        }
        pending.frames += 1;
        match self.list.bounds_for_item(row) {
            Some(bounds) => {
                let viewport = self.list.viewport_bounds();
                let padding = if self.divider_after().is_some() {
                    if self.open_post_forum().is_some() {
                        TOP_PADDING_UNREAD_FORUM
                    } else {
                        TOP_PADDING_UNREAD
                    }
                } else {
                    TOP_PADDING
                };
                let wanted = middle_offset(
                    f32::from(viewport.size.height),
                    f32::from(bounds.size.height),
                    padding,
                );
                let at = f32::from(bounds.top() - viewport.top());
                let delta = at - wanted;
                let clamped = pending.last_at.is_some_and(|prev| (prev - at).abs() < 0.5);
                if delta.abs() > 0.5 && !clamped && pending.frames < MAX_FRAMES {
                    self.list.scroll_by(px(delta));
                    pending.last_at = Some(at);
                    self.jump.pending = Some(pending);
                    window.request_animation_frame();
                    return;
                }
                self.finish_jump(&pending);
            }
            None if pending.frames < MAX_FRAMES => {
                self.jump.pending = Some(pending);
                window.request_animation_frame();
            }
            None => self.finish_jump(&pending),
        }
    }

    fn finish_jump(&mut self, pending: &Pending) {
        if let Some(w) = self.stores.windows.get_mut(&pending.channel) {
            w.clear_jump();
        }
        if pending.flash {
            self.jump.flash = Some(Flash {
                channel: pending.channel,
                message: pending.message,
                sequence: pending.sequence,
                started: motion::now(),
            });
        }
    }

    /// `handleScroll` of the scroll manager: near the top of the content `before` loads, near the bottom of a
    /// window that stops short of the newest message `after` loads (limit `min(30, 2 * page)`).
    /// Returns `true` when the list was either settled/ineligible or measured enough to decide without waiting
    /// for another frame; returns `false` only while waiting for freshly rebuilt rows to be measured.
    fn load_when_near_the_edge(&mut self, channel: Id) -> bool {
        let state = self.stores.window(channel);
        if !state.ready || state.loading_more || state.error || self.list.is_scrollbar_dragging() {
            return true;
        }
        let Some(messages) = self.stores.messages.get(&channel) else {
            return true;
        };
        let (Some(first), Some(last)) = (messages.first(), messages.last()) else {
            return true;
        };
        let viewport = self.list.viewport_bounds();
        let viewport_height = f32::from(viewport.size.height);
        if viewport_height <= 0. {
            return false;
        }
        // `is_scrolled_to_end` is `None` while rows are still unmeasured, so the offsets (which estimate) decide.
        let into = -f32::from(self.list.scroll_px_offset_for_scrollbar().y);
        let max = f32::from(self.list.max_offset_for_scrollbar().y);
        let first_real_row = self
            .rows
            .iter()
            .take_while(|row| matches!(row, Row::SkeletonBefore(_)))
            .count();
        let history_blocked = self.impersonate_history_cutoff(channel).is_some();
        let trigger = super::plugin_hooks::better_backreading::load_buffer().unwrap_or(TRIGGER);
        let first_real_distance_above_top = (state.has_more_before && !history_blocked)
            .then(|| self.list.bounds_for_item(first_real_row))
            .flatten()
            .map(|bounds| f32::from(viewport.top() - bounds.top()));
        // Wait until the list measures > 1 viewport of content, UNLESS `first_real_row` is already measured
        // inside or within `trigger` px of the viewport top (so visible `SkeletonBefore` rows auto-load!).
        if !can_edge_load(max, viewport_height, first_real_distance_above_top, trigger) {
            return !(state.has_more_before
                && !history_blocked
                && first_real_distance_above_top.is_none());
        }
        // `Row::Spacer` always sits at the very end after any `Row::SkeletonAfter` rows, so find
        // the last real content row by skipping both.
        let last_real_row = self
            .rows
            .iter()
            .rposition(|row| !matches!(row, Row::SkeletonAfter(_) | Row::Spacer));
        let top = self.list.logical_scroll_top();
        let last_real_distance_from_viewport_bottom = last_real_row
            .and_then(|row| self.list.bounds_for_item(row))
            .map(|bounds| f32::from(bounds.bottom() - viewport.bottom()));
        let Some(direction) = edge_to_load_with(
            EdgeQuery {
                has_more_before: state.has_more_before,
                has_more_after: state.has_more_after,
                history_blocked,
                viewport_height,
                top_ix: top.item_ix,
                top_offset_in_item: f32::from(top.offset_in_item),
                scroll_into: into,
                first_real_row,
                first_real_distance_above_top,
                last_real_row,
                last_real_distance_from_viewport_bottom,
            },
            trigger,
        ) else {
            // While pinned to the end of a bottom-aligned list, if prepaint hasn't measured even the
            // trailing row yet after a rebuild, ask for the next frame before concluding we're settled.
            let waiting_on_bottom_layout = state.has_more_before
                && !history_blocked
                && top.item_ix >= self.rows.len()
                && first_real_distance_above_top.is_none()
                && last_real_distance_from_viewport_bottom.is_none();
            return !waiting_on_bottom_layout;
        };
        let limit = super::plugin_hooks::better_backreading::message_count(
            message_window::load_more_limit(self.page()),
        );
        let anchor_msg_index = if top.item_ix >= self.rows.len() && !state.has_more_after {
            // Pinned to present: keep the newest message anchored so a `Before` load on a very tall
            // viewport cannot truncate the bottom out of the window.
            messages.len().checked_sub(1)
        } else {
            self.rows
                .iter()
                .skip(top.item_ix)
                .find_map(|row| match row {
                    Row::Message { index, .. } => Some(*index),
                    _ => None,
                })
        };
        let projected = messages.len().saturating_add(limit as usize);
        let custom_bounds = super::plugin_hooks::better_backreading::truncate_bounds(projected);
        let (truncate_limit, truncate_keep) = custom_bounds.unwrap_or((
            message_window::TRUNCATE_LIMIT,
            message_window::TRUNCATE_KEEP,
        ));
        let EdgeLoadPlan::Load { truncate } = edge_load_plan_with(
            direction,
            messages.len(),
            limit as usize,
            anchor_msg_index,
            truncate_limit,
            truncate_keep,
        ) else {
            return true;
        };
        let (before, after) = match direction {
            EdgeLoad::Before => (Some(first.id), None),
            EdgeLoad::After => (None, Some(last.id)),
        };
        let spec = FetchSpec {
            channel,
            before,
            after,
            limit,
            truncate,
            truncate_limit: custom_bounds.map(|(l, _)| l),
            truncate_keep: custom_bounds.map(|(_, k)| k),
            started_ms: now_ms(),
            ..FetchSpec::default()
        };
        // Rows are added above or below the view: it keeps the message it shows.
        let anchor = self.scroll_anchor();
        if self.stores.fetch_messages(&spec) {
            let _ = self.requests.send(Request::FetchMessages { spec });
        } else {
            self.after_window_change(channel, Some(anchor));
        }
        true
    }

    /// The layers `ts` puts in a flashed message: the background, which is also the first child of the row, and the
    /// overlay with the 2px brand edge. Both are `--message-highlight-background-default`.
    pub(super) fn flash_layers(&self, message: Id) -> Vec<AnyElement> {
        let Some(flash) = self.jump.flash else {
            return Vec::new();
        };
        if Some(flash.channel) != self.channel || flash.message != message {
            return Vec::new();
        }
        let elapsed = motion::now() - flash.started;
        let Some((on, _)) = flash_at(elapsed) else {
            return Vec::new();
        };
        motion::keep_animating();
        let key = motion::key(&("flash", flash.channel, flash.message, flash.sequence));
        let css = if on { FADE_IN } else { FADE_OUT };
        let level = motion::value_from(key, 0., if on { 1. } else { 0. }, css);
        let mut tint = color("--message-highlight-background-default");
        let pulse = if motion::reduced() {
            None
        } else {
            pulse_opacity(elapsed)
        };
        let overlay = pulse.unwrap_or(level);
        tint.a *= level;
        let mut edge = color("--message-highlight-background-default");
        edge.a *= overlay;
        let mut brand = color("--text-brand");
        brand.a *= overlay;
        vec![
            div()
                .absolute()
                .inset_0()
                .rounded_r(px(4.))
                .bg(tint)
                .into_any_element(),
            div()
                .absolute()
                .inset_0()
                .rounded_r(px(4.))
                .border_l(px(2.))
                .border_color(brand)
                .bg(edge)
                .into_any_element(),
        ]
    }

    /// Where the jump target is on screen, for the harness.
    #[cfg(feature = "capture")]
    fn jump_target_report(&self, state: &message_window::ChannelWindow) -> String {
        let scroll = format!(
            " into={:.0} max={:.0} at_end={:?} anchor={:?}",
            -f32::from(self.list.scroll_px_offset_for_scrollbar().y),
            f32::from(self.list.max_offset_for_scrollbar().y),
            self.list.is_scrolled_to_end(),
            self.scroll_anchor()
        );
        let Some(target) = state.jump_target_id else {
            return scroll;
        };
        let viewport = self.list.viewport_bounds();
        match self
            .row_of(target)
            .map(|row| (row, self.list.bounds_for_item(row)))
        {
            Some((row, Some(bounds))) => format!(
                "{scroll} target_row={row} top={:.0} height={:.0} viewport_top={:.0} viewport_height={:.0}",
                f32::from(bounds.top()),
                f32::from(bounds.size.height),
                f32::from(viewport.top()),
                f32::from(viewport.size.height)
            ),
            Some((row, None)) => format!("{scroll} target_row={row} not measured"),
            None => format!("{scroll} target not in rows"),
        }
    }

    /// Harness: `jump <message id>`, `jump reply`, `jump present`, `jump state`.
    #[cfg(feature = "capture")]
    pub(crate) fn script_jump(&mut self, rest: &[&str]) -> String {
        let Some(channel) = self.channel else {
            return "jump: no channel".to_owned();
        };
        match rest {
            // A message by id: jumped to as a link to it would (loading the history around it), or looked up.
            ["to", id] => match id.parse::<Id>() {
                Ok(id) => {
                    self.jump_to_message_id(channel, id, true, None);
                    format!("jump: to {id}")
                }
                Err(_) => "jump: to wants a message id".to_owned(),
            },
            ["has", id] => {
                let id = id.parse::<Id>().unwrap_or_default();
                let found = self
                    .stores
                    .messages
                    .get(&channel)
                    .and_then(|list| list.iter().find(|message| message.id == id));
                match found {
                    Some(message) => format!(
                        "jump: has {id}: type {} flags {} attachments {:?}",
                        message.kind,
                        message.flags,
                        message
                            .attachments
                            .iter()
                            .map(|attachment| attachment.filename.as_str())
                            .collect::<Vec<_>>()
                    ),
                    None => format!("jump: {id} is not loaded"),
                }
            }
            ["present"] => {
                let page = self.page().max(message_window::INITIAL_PAGE);
                self.jump_to_present_with(page);
                "jump: present".to_owned()
            }
            // The reply preview of the oldest loaded reply whose original is not loaded, as a click on it does.
            ["reply"] => {
                let target = self.stores.messages.get(&channel).and_then(|list| {
                    list.iter().find_map(|message| {
                        let original = message.referenced.as_ref()?;
                        (!list.iter().any(|known| known.id == original.id)).then_some((
                            original.channel_id,
                            original.id,
                            message.id,
                        ))
                    })
                });
                match target {
                    Some((channel, original, reply)) => {
                        self.jump_to_message_id(channel, original, true, Some(reply));
                        format!("jump: reply {original}")
                    }
                    None => "jump: no reply to an unloaded message".to_owned(),
                }
            }
            // The middle message of the loaded window, flashed.
            ["mid"] => {
                let middle = self
                    .stores
                    .messages
                    .get(&channel)
                    .and_then(|list| list.get(list.len() / 2))
                    .map(|message| message.id);
                match middle {
                    Some(message) => {
                        self.jump_to_message_id(channel, message, true, None);
                        format!("jump: mid {message}")
                    }
                    None => "jump: nothing loaded".to_owned(),
                }
            }
            ["state"] => {
                let state = self.stores.window(channel);
                let messages = self.stores.messages.get(&channel);
                format!(
                    "jump: ready={} before={} after={} loading={} target={:?} seq={} len={} first={:?} last={:?} pending={} flash={}",
                    state.ready,
                    state.has_more_before,
                    state.has_more_after,
                    state.loading_more,
                    state.jump_target_id,
                    state.jump_sequence_id,
                    messages.map_or(0, Vec::len),
                    messages.and_then(|list| list.first()).map(|m| m.id),
                    messages.and_then(|list| list.last()).map(|m| m.id),
                    self.jump.pending.is_some(),
                    self.jump.flash.is_some()
                ) + &self.jump_target_report(&state)
            }
            [message] => match message.parse::<Id>() {
                Ok(message) => {
                    self.jump_to_message_id(channel, message, true, None);
                    format!("jump: {message}")
                }
                Err(_) => "jump: not an id".to_owned(),
            },
            _ => "jump: present | reply | state | <message id>".to_owned(),
        }
    }

    /// The chat's thumb (`scroller_8AE1Qq` with `auto_tqapBM`, stylesheets 524434 and the scroller's): a 16px gutter
    /// whose thumb keeps 4px clear on every side and is at least 40px tall, on a track that stops 36px above the
    /// scroller's bottom (`::-webkit-scrollbar-track { margin-bottom: 36px }`), transparent unless the pointer is over
    /// the scroller (`:not(:hover)::-webkit-scrollbar-thumb { background: transparent }`) or dragging. The track is
    /// not drawn (frames channel/hover-message and channel/hoverbar: the thumb alone, `--scrollbar-auto-thumb`).
    /// Dragging the thumb or clicking the 16px gutter scrolls the list through `ListState::set_offset_from_scrollbar`.
    pub(super) fn chat_thumb(&self) -> impl IntoElement {
        thread_local! {
            /// Pointer offset inside the thumb box while dragging (`None` when idle).
            static DRAG_GRAB_Y: std::cell::Cell<Option<f32>> = const { std::cell::Cell::new(None) };
        }
        let list = self.list.clone();
        gpui::canvas(
            // A hitbox over the list, laid after its rows: the hover bar (which blocks the rows under it) is under
            // it, and a menu, popout or dialog laid over the chat covers it, as they end the scroller's `:hover`.
            |bounds, window, _| window.insert_hitbox(bounds, gpui::HitboxBehavior::Normal),
            move |bounds, hitbox, window, _| {
                // `is_hovered` reads no pointer after a key press; typing keeps `:hover` where the pointer rests.
                let over = |hitbox: &gpui::Hitbox, window: &gpui::Window| {
                    hitbox.is_hovered(window)
                        || (window.last_input_was_keyboard()
                            && hitbox.bounds.contains(&window.mouse_position()))
                };
                let inside = over(&hitbox, window);
                let dragging = DRAG_GRAB_Y.with(std::cell::Cell::get).is_some();
                let viewport = f32::from(bounds.size.height);
                let max = f32::from(list.max_offset_for_scrollbar().y);
                let scrolled = -f32::from(list.scroll_px_offset_for_scrollbar().y);
                let span = thumb_span(viewport, max, scrolled);

                // Left-press in the 16px right gutter: grab the thumb or jump the track and drag.
                {
                    let list = list.clone();
                    let hitbox = hitbox.clone();
                    window.on_mouse_event(
                        move |event: &gpui::MouseDownEvent, phase, window, cx| {
                            if phase != gpui::DispatchPhase::Bubble
                                || event.button != gpui::MouseButton::Left
                                || !over(&hitbox, window)
                            {
                                return;
                            }
                            let track = (viewport - 36.).max(0.);
                            let local_x = f32::from(event.position.x - bounds.left());
                            let local_y = f32::from(event.position.y - bounds.top());
                            let gutter_left = f32::from(bounds.size.width) - 16.;
                            if local_x < gutter_left || local_y < 0. || local_y > track {
                                return;
                            }
                            let Some((top, height)) = span else {
                                return;
                            };
                            super::smooth_scroll::cancel();
                            let thumb_top = top - 4.;
                            let thumb_box = height + 8.;
                            if local_y >= thumb_top && local_y <= thumb_top + thumb_box {
                                DRAG_GRAB_Y.with(|cell| cell.set(Some(local_y - thumb_top)));
                                list.scrollbar_drag_started();
                            } else {
                                let target = track_click_scroll(viewport, max, local_y);
                                list.scrollbar_drag_started();
                                if target <= 0.5 {
                                    list.scroll_to(ListOffset {
                                        item_ix: 0,
                                        offset_in_item: px(0.),
                                    });
                                } else {
                                    list.set_offset_from_scrollbar(gpui::point(
                                        px(0.),
                                        px(-target),
                                    ));
                                }
                                DRAG_GRAB_Y.with(|cell| cell.set(Some(thumb_box / 2.)));
                            }
                            cx.stop_propagation();
                            window.refresh();
                        },
                    );
                }

                // Move: update scroll while dragging; otherwise redraw on hover enter/leave.
                {
                    let list = list.clone();
                    let hitbox = hitbox.clone();
                    window.on_mouse_event(move |event: &gpui::MouseMoveEvent, phase, window, _| {
                        if phase != gpui::DispatchPhase::Bubble {
                            return;
                        }
                        if let Some(grab_y) = DRAG_GRAB_Y.with(std::cell::Cell::get) {
                            if event.pressed_button == Some(gpui::MouseButton::Left) {
                                let local_y = f32::from(event.position.y - bounds.top());
                                let target = thumb_drag_scroll(viewport, max, local_y - grab_y);
                                if target <= 0.5 {
                                    list.scroll_to(ListOffset {
                                        item_ix: 0,
                                        offset_in_item: px(0.),
                                    });
                                } else {
                                    list.set_offset_from_scrollbar(gpui::point(
                                        px(0.),
                                        px(-target),
                                    ));
                                }
                            } else {
                                DRAG_GRAB_Y.with(|cell| cell.set(None));
                                list.scrollbar_drag_ended();
                            }
                            window.refresh();
                        } else if over(&hitbox, window) != inside {
                            window.refresh();
                        }
                    });
                }

                // Release: end drag cleanly.
                {
                    let list = list.clone();
                    window.on_mouse_event(move |event: &gpui::MouseUpEvent, phase, window, _| {
                        if phase == gpui::DispatchPhase::Bubble
                            && event.button == gpui::MouseButton::Left
                            && DRAG_GRAB_Y.with(|cell| cell.take().is_some())
                        {
                            list.scrollbar_drag_ended();
                            window.refresh();
                        }
                    });
                }

                if !inside && !dragging {
                    return;
                }
                let Some((top, height)) = span else {
                    return;
                };
                let area = gpui::Bounds::new(
                    gpui::point(bounds.right() - px(12.), bounds.top() + px(top)),
                    gpui::size(px(8.), px(height)),
                );
                window.paint_quad(
                    gpui::fill(area, color("--scrollbar-auto-thumb")).corner_radii(px(4.)),
                );
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
    }
}

fn thumb_metrics(viewport: f32, max: f32) -> Option<(f32, f32)> {
    if max <= 0.5 || viewport <= 0. {
        return None;
    }
    let track = (viewport - 36.).max(0.);
    let thumb = (track * viewport / (viewport + max)).max(40.).min(track);
    Some((track, thumb))
}

/// Where the chat's thumb is painted, from the scroller's top: (top, height), its 4px border left out; `None` when
/// nothing scrolls. `viewport` is the scroller's height, `max` how far it scrolls, `scrolled` how far it is.
fn thumb_span(viewport: f32, max: f32, scrolled: f32) -> Option<(f32, f32)> {
    let (track, thumb) = thumb_metrics(viewport, max)?;
    let top = (track - thumb) * (scrolled / max).clamp(0., 1.);
    Some((top + 4., (thumb - 8.).max(0.)))
}

/// Scroll offset for a thumb dragged so its outer top sits at `desired_top` along the track.
fn thumb_drag_scroll(viewport: f32, max: f32, desired_top: f32) -> f32 {
    let Some((track, thumb)) = thumb_metrics(viewport, max) else {
        return 0.;
    };
    let travel = track - thumb;
    if travel <= 0.5 {
        return 0.;
    }
    (desired_top / travel).clamp(0., 1.) * max
}

/// Scroll offset for a click at `local_y` on the scrollbar track, centring the thumb on the pointer.
fn track_click_scroll(viewport: f32, max: f32, local_y: f32) -> f32 {
    let Some((_, thumb)) = thumb_metrics(viewport, max) else {
        return 0.;
    };
    thumb_drag_scroll(viewport, max, local_y - thumb / 2.)
}

fn negative_anchor_offset(top_offset: f32, above_height: f32) -> f32 {
    top_offset - above_height
}

fn visible_row_message_ids(rows: &[Row], messages: &[dc_state::Message]) -> Vec<Id> {
    rows.iter()
        .filter_map(|row| match row {
            Row::Message { index, .. } => messages.get(*index).map(|m| m.id),
            _ => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Frame channel/hoverbar: a 588px scroller over 3023.5px of messages, at the bottom, paints the thumb from 532
    /// to 629 (the scroller starts at 82).
    #[test]
    fn the_chat_thumb_sits_on_a_track_36px_short_of_the_bottom() {
        let (top, height) = thumb_span(588., 3023.5 - 588., 3023.5 - 588.).unwrap();
        assert!((82. + top - 531.6).abs() < 1.5, "top {top}");
        assert!(
            (82. + top + height - 630.).abs() < 1.0,
            "bottom {}",
            top + height
        );
        assert_eq!(thumb_span(588., 0., 0.), None);
        // A long history keeps the thumb 40px tall (32 painted).
        assert_eq!(thumb_span(588., 100_000., 0.).unwrap(), (4., 32.));
    }

    #[test]
    fn dragging_or_clicking_the_chat_scrollbar_maps_back_to_the_scroll_offset() {
        let (viewport, max) = (588., 2435.5);
        // Round-trip top, middle, bottom.
        for fraction in [0., 0.25, 0.5, 0.75, 1.] {
            let scrolled = max * fraction;
            let (top, _) = thumb_span(viewport, max, scrolled).unwrap();
            let got = thumb_drag_scroll(viewport, max, top - 4.);
            assert!((got - scrolled).abs() < 0.5, "fraction {fraction}: {got}");
        }
        // Clicking the very top / very bottom of the track clamps cleanly to 0 / max.
        assert_eq!(track_click_scroll(viewport, max, 0.), 0.);
        assert!((track_click_scroll(viewport, max, viewport - 36.) - max).abs() < 0.5);
    }

    #[test]
    fn the_target_is_centred_with_a_gap_of_16() {
        // `min(top - H/2 + h/2 - 8, top - 16)`: a 60px row in a 500px viewport sits 228px down.
        assert_eq!(middle_offset(500., 60., 16.), 500. / 2. - 30. + 8.);
        // A tall row cannot go above the padding.
        assert_eq!(middle_offset(500., 600., 16.), 16.);
        assert_eq!(middle_offset(500., 600., 32.), 32.);
    }

    #[test]
    fn the_flash_lasts_two_seconds_and_fades_out_over_six_tenths() {
        assert_eq!(flash_at(0.), Some((true, 0.)));
        assert_eq!(flash_at(1999.), Some((true, 1999.)));
        assert_eq!(flash_at(2000.), Some((false, 2000.)));
        assert_eq!(flash_at(2599.), Some((false, 2599.)));
        assert_eq!(flash_at(2600.), None);
    }

    #[test]
    fn the_pulse_blinks_the_overlay_twice_in_six_tenths() {
        assert_eq!(pulse_opacity(10.), None);
        let at = |ms: f64| pulse_opacity(PULSE_DELAY_MS + ms).unwrap();
        assert_eq!(at(0.), 1.);
        assert!(at(120.) < 0.01);
        assert!((at(240.) - 1.).abs() < 0.01);
        assert!(at(360.) < 0.01);
        assert!((at(480.) - 1.).abs() < 0.01);
        assert_eq!(pulse_opacity(PULSE_DELAY_MS + PULSE_MS), None);
    }

    fn base_edge_query() -> EdgeQuery {
        EdgeQuery {
            has_more_before: true,
            has_more_after: true,
            history_blocked: false,
            viewport_height: 600.,
            top_ix: 40,
            top_offset_in_item: 0.,
            scroll_into: 1200.,
            first_real_row: 25,
            first_real_distance_above_top: None,
            last_real_row: Some(74),
            last_real_distance_from_viewport_bottom: None,
        }
    }

    #[test]
    fn unmeasured_trailing_rows_do_not_trigger_after_loads() {
        // After a jump, GPUI only measures viewport + 1000px overdraw; when the last real row lies past
        // overdraw (`None`), no `after` load should start even though trailing skeletons exist.
        let query = base_edge_query();
        assert_eq!(edge_to_load(query), None);

        // Once the last real row is measured, it triggers only within 500px of the viewport bottom.
        assert_eq!(
            edge_to_load(EdgeQuery {
                last_real_distance_from_viewport_bottom: Some(501.),
                ..query
            }),
            None
        );
        assert_eq!(
            edge_to_load(EdgeQuery {
                last_real_distance_from_viewport_bottom: Some(500.),
                ..query
            }),
            Some(EdgeLoad::After)
        );
        // Scrolling past the last real row into the trailing skeleton triggers `after`.
        assert_eq!(
            edge_to_load(EdgeQuery {
                top_ix: 75,
                last_real_distance_from_viewport_bottom: None,
                ..query
            }),
            Some(EdgeLoad::After)
        );
    }

    #[test]
    fn before_load_triggers_near_top_and_respects_history_cutoff() {
        let query = base_edge_query();
        assert_eq!(
            edge_to_load(EdgeQuery {
                top_ix: 30,
                ..query
            }),
            Some(EdgeLoad::Before)
        );
        assert_eq!(
            edge_to_load(EdgeQuery {
                top_ix: 31,
                ..query
            }),
            None
        );
        assert_eq!(
            edge_to_load(EdgeQuery {
                top_ix: 30,
                history_blocked: true,
                ..query
            }),
            None
        );
        // Without leading skeletons, pixel scroll distance decides.
        assert_eq!(
            edge_to_load(EdgeQuery {
                first_real_row: 0,
                top_ix: 20,
                scroll_into: 500.,
                ..query
            }),
            Some(EdgeLoad::Before)
        );
        assert_eq!(
            edge_to_load(EdgeQuery {
                first_real_row: 0,
                top_ix: 20,
                scroll_into: 501.,
                ..query
            }),
            None
        );
        // Bottom-aligned list pinned to the end (`top_ix == rows.len()`) still triggers `Before`
        // when the measured first real row sits visibly inside or within `TRIGGER` of the top.
        assert_eq!(
            edge_to_load(EdgeQuery {
                has_more_after: false,
                top_ix: 76,
                first_real_distance_above_top: Some(-240.),
                ..query
            }),
            Some(EdgeLoad::Before)
        );
        assert_eq!(
            edge_to_load(EdgeQuery {
                has_more_after: false,
                top_ix: 76,
                first_real_distance_above_top: Some(500.),
                ..query
            }),
            Some(EdgeLoad::Before)
        );
        assert_eq!(
            edge_to_load(EdgeQuery {
                has_more_after: false,
                top_ix: 76,
                first_real_distance_above_top: Some(501.),
                ..query
            }),
            None
        );
    }

    #[test]
    fn can_edge_load_allows_measured_visible_skeletons_below_viewport_height() {
        // Fresh unmeasured rebuild with short max offset stays guarded.
        assert!(!can_edge_load(0., 1200., None, 500.));
        assert!(!can_edge_load(800., 1200., None, 500.));
        // Measured first real row still far above the viewport top does not trigger early.
        assert!(!can_edge_load(800., 1200., Some(800.), 500.));
        // Measured first real row within trigger above viewport top or visibly inside viewport
        // (negative distance: leading skeletons on screen) loads without requiring a scroll nudge.
        assert!(can_edge_load(800., 1200., Some(200.), 500.));
        assert!(can_edge_load(400., 1200., Some(-300.), 500.));
        // Tall measured list always passes.
        assert!(can_edge_load(1400., 1200., None, 500.));
    }

    #[test]
    fn edge_load_plan_skips_truncation_that_would_evict_the_anchor() {
        // Under the truncation limit, loads proceed normally.
        assert_eq!(
            edge_load_plan(EdgeLoad::After, 90, 30, Some(15)),
            EdgeLoadPlan::Load { truncate: true }
        );
        // Above TRUNCATE_LIMIT (120), `truncate_top(60)` keeps indices >= 80; an anchor at 35 would be dropped.
        assert_eq!(
            edge_load_plan(EdgeLoad::After, 110, 30, Some(35)),
            EdgeLoadPlan::Skip
        );
        // An anchor near the bottom (>= 80) survives `truncate_top(60)`.
        assert_eq!(
            edge_load_plan(EdgeLoad::After, 110, 30, Some(85)),
            EdgeLoadPlan::Load { truncate: true }
        );
        // Above TRUNCATE_LIMIT on a `before` load, `truncate_bottom(60)` keeps old indices < 30.
        assert_eq!(
            edge_load_plan(EdgeLoad::Before, 110, 30, Some(40)),
            EdgeLoadPlan::Skip
        );
        assert_eq!(
            edge_load_plan(EdgeLoad::Before, 110, 30, Some(10)),
            EdgeLoadPlan::Load { truncate: true }
        );
    }

    #[test]
    fn detached_windows_always_preserve_their_scroll_anchor() {
        // Detached from the present (`has_more_after`): even at the bottom of the loaded window, never unpin.
        assert!(should_preserve_scroll_anchor(true, Some(true), 80, 80));
        assert!(should_preserve_scroll_anchor(true, None, 80, 80));
        // Attached to the present: scrolled up preserves anchor; at end follows new messages.
        assert!(should_preserve_scroll_anchor(false, Some(false), 12, 80));
        assert!(should_preserve_scroll_anchor(false, None, 12, 80));
        assert!(!should_preserve_scroll_anchor(false, Some(true), 12, 80));
        assert!(!should_preserve_scroll_anchor(false, None, 80, 80));
    }

    #[test]
    fn missing_anchor_resolves_to_nearest_surviving_message() {
        let ids = [10, 20, 30, 40];
        assert_eq!(resolve_anchor_message(&ids, 20), Some(20));
        assert_eq!(resolve_anchor_message(&ids, 25), Some(30));
        assert_eq!(resolve_anchor_message(&ids, 5), Some(10));
        assert_eq!(resolve_anchor_message(&ids, 50), Some(40));
        assert_eq!(resolve_anchor_message(&[], 20), None);
    }

    #[test]
    fn stale_initial_load_does_not_overwrite_a_jumped_window() {
        let plain = message_window::ChannelWindow::default();
        assert!(!should_ignore_initial_load(&plain, false));
        assert!(should_ignore_initial_load(&plain, true));

        let mut detached = message_window::ChannelWindow::default();
        detached.has_more_after = true;
        assert!(should_ignore_initial_load(&detached, false));

        let mut targeted = message_window::ChannelWindow::default();
        targeted.jump_target_id = Some(42);
        assert!(should_ignore_initial_load(&targeted, false));
    }

    #[test]
    fn negative_anchor_offset_preserves_distance_above_first_message() {
        assert_eq!(negative_anchor_offset(12., 64.), -52.);
        assert_eq!(negative_anchor_offset(0., 28.), -28.);
    }

    #[test]
    fn visible_row_message_ids_skips_collapsed_blocked_rows() {
        let msg = |id: u64| {
            dc_state::Message::from_value(&serde_json::json!({
                "id": id.to_string(),
                "channel_id": "1",
                "author": { "id": "2", "username": "u" },
                "content": "hi",
                "timestamp": "2026-01-01T00:00:00Z"
            }))
            .unwrap()
        };
        let messages = [msg(100), msg(200), msg(300)];
        let rows = vec![
            Row::Message {
                index: 0,
                head: true,
            },
            Row::Blocked {
                first: 200,
                count: 1,
                kind: crate::ui::blocked::Fold::Blocked,
            },
            Row::Message {
                index: 2,
                head: true,
            },
        ];
        let ids = visible_row_message_ids(&rows, &messages);
        assert_eq!(ids, vec![100, 300]);
        // Anchoring near collapsed message 200 resolves to visible message 300 rather than hidden 200.
        assert_eq!(resolve_anchor_message(&ids, 200), Some(300));
    }

    #[test]
    fn message_height_estimate_grows_with_head_wraps_and_accessories() {
        let mut plain = dc_state::Message::from_value(&serde_json::json!({
            "id": "1",
            "channel_id": "1",
            "author": { "id": "2", "username": "u" },
            "content": "hello",
            "timestamp": "2026-01-01T00:00:00Z"
        }))
        .unwrap();
        let cont = super::super::estimate_message_height(&plain, false, false, 16., 16., 600.);
        let head = super::super::estimate_message_height(&plain, true, false, 16., 16., 600.);
        assert!(head > cont);
        plain.content = "line1\nline2\nline3\nline4".into();
        let multiline = super::super::estimate_message_height(&plain, true, false, 16., 16., 600.);
        assert!(multiline > head);
        plain.embeds = dc_state::Embed::list(
            &serde_json::json!([{ "type": "rich", "title": "t" }]),
            Some(1),
        );
        let with_embed = super::super::estimate_message_height(&plain, true, false, 16., 16., 600.);
        assert!(with_embed > multiline);
    }

    #[test]
    fn negative_scroll_anchor_restores_into_row_above_via_scroll_by() {
        let list = gpui::ListState::new(0, gpui::ListAlignment::Bottom, px(1000.));
        list.reset_with_items((0..8).map(|_| gpui::ListItemInit::Estimated(px(20.))));
        let row = 5;
        let offset = -18.0_f32;
        list.scroll_to(ListOffset {
            item_ix: row,
            offset_in_item: px(0.),
        });
        list.scroll_by(px(offset));
        assert_eq!(
            list.logical_scroll_top(),
            ListOffset {
                item_ix: 4,
                offset_in_item: px(2.),
            }
        );
    }
}
