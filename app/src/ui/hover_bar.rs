//! The message hover bar (`nA`, `np`, `no` and `nx` of module 891522; `popover_DpHsW6` and `hoverBarButton_DpHsW6`
//! of stylesheet 28636, `wrapper_Z0MHyc` of 319714, `container_V_VY9Q` of 870423): which buttons it holds for a
//! message, where it sits, and its look while the pointer is over it.

use super::{Root, Theme, theme};
use dc_state::permissions::{
    ADD_REACTIONS, MANAGE_MESSAGES, READ_MESSAGE_HISTORY, SEND_MESSAGES, VIEW_CHANNEL,
};
use dc_state::{ChannelKind, Id, Message};
use gpui::{Bounds, BoxShadow, Pixels, Point, hsla, point, px};
use std::cell::Cell;

/// Module 448761 `USER_MESSAGE`: the types a person writes.
pub(super) const USER_MESSAGE: [u64; 9] = [0, 19, 20, 23, 26, 41, 45, 47, 68];
/// Module 448761 `REPLYABLE`.
pub(super) const REPLYABLE: [u64; 21] = [
    0, 7, 19, 20, 23, 24, 25, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 45, 46, 69,
];
/// Module 448761 `FORWARDABLE`.
pub(super) const FORWARDABLE: [u64; 5] = [0, 19, 20, 23, 35];
/// Module 448761 `UNDELETABLE`.
pub(super) const UNDELETABLE: [u64; 11] = [1, 2, 3, 4, 5, 21, 35, 56, 57, 64, 68];
/// `MessageTypes.REPLY`.
const REPLY: u64 = 19;
/// `MessageFlags.HAS_THREAD`.
pub(super) const HAS_THREAD: u64 = 1 << 5;
/// `Permissions.CREATE_PUBLIC_THREADS` and `PIN_MESSAGES` (module 375389: bits 35 and 51).
pub(super) const CREATE_PUBLIC_THREADS: u64 = 1 << 35;
pub(super) const PIN_MESSAGES: u64 = 1 << 51;
/// Module 95701 `wE`: the channel types a thread can start in (text, announcement, forum, media).
pub(super) const THREAD_PARENTS: [u64; 4] = [0, 5, 15, 16];

/// `.container_V_VY9Q` (stylesheet 870423): `padding-inline: 32px 14px`.
pub(super) const PAD_LEFT: f32 = 32.;
pub(super) const PAD_RIGHT: f32 = 14.;
/// `.popover_DpHsW6` (stylesheet 28636): 1px border and 2px padding on each horizontal side.
pub(super) const BAR_CHROME: f32 = 6.;
/// `.hoverBarButton_DpHsW6.button_Z0MHyc` (stylesheets 28636 and 319714): 24px content + 2px padding per side.
pub(super) const BUTTON_WIDTH: f32 = 28.;
/// `.separator_DpHsW6` (stylesheet 28636): 1px width + 4px margin per side.
pub(super) const SEPARATOR_WIDTH: f32 = 9.;
/// `.vc-popover-overflow-arrow` (Equicord `MessagePopover.css`): 24px sticky scroll arrow.
pub(super) const ARROW_WIDTH: f32 = 24.;
/// Official stock hover bar width (`3 * 28 + 9 + 4 * 28 + 6`).
pub(super) const STOCK_BAR_WIDTH: f32 = 211.;
/// Minimum gap kept between a cozy group-start header's right edge and the hover bar's left edge.
pub(super) const HEADER_GAP: f32 = 8.;
/// Vertical offset placing the 34px bar cleanly above a cozy group-start header when horizontal clearance is tight.
pub(super) const LIFTED_HEADER_TOP: f32 = -32.;

thread_local! {
    /// Shift is held (module 311283: the window's `keydown`, `keyup` and `mousemove` read `shiftKey`).
    static SHIFT: Cell<bool> = const { Cell::new(false) };
    /// The message whose bar was drawn last, and where.
    static BAR: Cell<Option<(Id, Bounds<Pixels>)>> = const { Cell::new(None) };
    static ROW: Cell<Option<(Id, Bounds<Pixels>)>> = const { Cell::new(None) };
    /// Measured row width kept across frames while the same message stays hovered, plus the width used during layout.
    static ROW_WIDTH: Cell<Option<(Id, f32)>> = const { Cell::new(None) };
    static USED_ROW_WIDTH: Cell<Option<(Id, f32)>> = const { Cell::new(None) };
    /// Measured right edge of a cozy group-start header inside its row, plus the value used during layout.
    static HEADER_RIGHT: Cell<Option<(Id, f32)>> = const { Cell::new(None) };
    static USED_HEADER_RIGHT: Cell<Option<(Id, Option<f32>)>> = const { Cell::new(None) };
    /// Horizontal scroll offset of an overflowing bar (MessagePopover overflow track).
    static SCROLL: Cell<Option<(Id, f32)>> = const { Cell::new(None) };
}

/// A new frame: the boxes recorded by the last one are forgotten, so a bar whose message scrolled out of view (and
/// is no longer drawn) cannot keep the pointer's hover after a wheel turn moved another message under it.
pub(super) fn begin_frame() {
    BAR.with(|cell| cell.set(None));
    ROW.with(|cell| cell.set(None));
}

/// Records where the bar of `message` was laid out this frame.
pub(super) fn record_bar(message: Id, bounds: Bounds<Pixels>) {
    BAR.with(|cell| cell.set(Some((message, bounds))));
}

/// Records where the message whose bar is drawn was laid out this frame. Returns true when the measured row width
/// differs from the width used to build its bar, so the caller can refresh once with the exact measurement.
pub(super) fn record_row(message: Id, bounds: Bounds<Pixels>) -> bool {
    ROW.with(|cell| cell.set(Some((message, bounds))));
    let width = f32::from(bounds.size.width);
    if width <= 0. {
        return false;
    }
    ROW_WIDTH.with(|cell| cell.set(Some((message, width))));
    USED_ROW_WIDTH.with(|cell| {
        cell.get()
            .is_some_and(|(owner, used)| owner == message && (used - width).abs() > 0.5)
    })
}

/// The row width to lay out `message`'s hover bar against: its measured width once laid out, else `fallback`.
pub(super) fn row_width(message: Id, fallback: f32) -> f32 {
    let width = ROW_WIDTH
        .with(Cell::get)
        .filter(|(owner, _)| *owner == message)
        .map_or(fallback, |(_, w)| w);
    USED_ROW_WIDTH.with(|cell| cell.set(Some((message, width))));
    width
}

/// Records the right edge of `message`'s cozy group-start header relative to its row box, returning `true` when
/// layout needs one refresh to reflect the updated measurement.
pub(super) fn record_header_right(message: Id, sentinel_bounds: Bounds<Pixels>) -> bool {
    let Some((owner, row_bounds)) = ROW.with(Cell::get) else {
        return false;
    };
    if owner != message || row_bounds.size.width <= px(0.) {
        return false;
    }
    // Wrapped multi-line headers consume the row width on line 1, so treat their right edge as the content end.
    let header_right = if sentinel_bounds.origin.y >= row_bounds.origin.y + px(24.) {
        (f32::from(row_bounds.size.width) - 24.).max(0.)
    } else {
        f32::from(sentinel_bounds.origin.x - row_bounds.origin.x).max(0.)
    };
    HEADER_RIGHT.with(|cell| cell.set(Some((message, header_right))));
    USED_HEADER_RIGHT.with(|cell| match cell.get() {
        Some((used_owner, None)) if used_owner == message => true,
        Some((used_owner, Some(used))) if used_owner == message => {
            (used - header_right).abs() > 0.5
        }
        _ => false,
    })
}

/// Last measured right edge of `message`'s cozy group-start header inside its row, if already laid out.
pub(super) fn header_right(message: Id) -> Option<f32> {
    let found = HEADER_RIGHT
        .with(Cell::get)
        .filter(|(owner, _)| *owner == message)
        .map(|(_, right)| right);
    USED_HEADER_RIGHT.with(|cell| cell.set(Some((message, found))));
    found
}

/// The bar's 1px border (`.popover_DpHsW6`), outside the box an overlay inside it covers.
const BAR_BORDER: f32 = 1.;

/// The bar's whole box from the box an overlay inside its border covers. The pointer on the border is on the bar (its
/// hitbox), and its message must not take that for leaving: it did, and the bar went away as the pointer reached it.
fn bar_box(inside: Bounds<Pixels>) -> Bounds<Pixels> {
    inside.dilate(px(BAR_BORDER))
}

/// An empty overlay that records the box of `message` (`record_row`), or of its bar (`record_bar`).
pub(super) fn probe(message: Id, bar: bool) -> gpui::AnyElement {
    use gpui::{IntoElement, Styled};
    gpui::canvas(
        move |bounds, window, _| {
            if bar {
                record_bar(message, bar_box(bounds));
            } else if record_row(message, bounds) {
                window.refresh();
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
    .into_any_element()
}

/// Makes the row the pointer rests on the hovered one. The hover state follows mouse-move events, so a wheel turn or a
/// list shift that slides another row under a still pointer left the bar on the row that moved away (or on none), while
/// the row's own tint, which follows the pointer every frame, showed where it was.
pub(super) fn pointer_probe(message: Id, root: gpui::WeakEntity<Root>) -> gpui::AnyElement {
    use gpui::{IntoElement, Styled};
    gpui::canvas(
        |bounds, window, _| window.insert_hitbox(bounds, gpui::HitboxBehavior::Normal),
        move |_, hitbox, window, cx| {
            if !hitbox.is_hovered(window) {
                return;
            }
            let at = window.mouse_position();
            let root = root.clone();
            window.defer(cx, move |_, cx| {
                let _ = root.update(cx, |this, cx| {
                    if this.hovered == Some(message) || this.message_hover_locked() {
                        return;
                    }
                    let next = hover_after(message, true, this.hovered, at);
                    if next != this.hovered {
                        this.hovered = next;
                        cx.notify();
                    }
                });
            });
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
    .into_any_element()
}

/// Zero-width inline sentinel placed at the end of a hovered cozy group-start header to measure its right edge.
pub(super) fn header_probe(message: Id) -> gpui::AnyElement {
    use gpui::{IntoElement, Styled};
    gpui::canvas(
        move |bounds, window, _| {
            if record_header_right(message, bounds) {
                window.refresh();
            }
        },
        |_, _, _, _| {},
    )
    .w(px(0.))
    .h(px(1.))
    .into_any_element()
}

/// Exact horizontal geometry of the hover bar inside a message row of width `row_width`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct OverflowLayout {
    /// Total natural width of the button track (inside the popover's padding and border).
    pub track_width: f32,
    /// Visible width of the inner track viewport.
    pub viewport_width: f32,
    /// Outer width of `.popover_DpHsW6` (including its 1px border and 2px padding per side).
    pub bar_width: f32,
    /// Maximum horizontal scroll offset (`0.` when all buttons fit without overflowing).
    pub max_scroll: f32,
}

/// Natural width of the button track for `list` and `quick_count` quick-reaction emoji.
pub(super) fn track_width(list: &[Button], quick_count: usize) -> f32 {
    list.iter()
        .map(|button| match button {
            Button::Quick => {
                quick_count as f32 * BUTTON_WIDTH
                    + if quick_count > 0 { SEPARATOR_WIDTH } else { 0. }
            }
            _ => BUTTON_WIDTH,
        })
        .sum()
}

/// Clamps an oversized hover bar to `available_limit`, leaving bars that already fit untouched.
fn overflow_layout_with_limit(track_width: f32, available_limit: f32) -> OverflowLayout {
    let natural_bar = track_width + BAR_CHROME;
    let available_bar = available_limit.max(BAR_CHROME + BUTTON_WIDTH);
    if natural_bar <= available_bar {
        OverflowLayout {
            track_width,
            viewport_width: track_width,
            bar_width: natural_bar,
            max_scroll: 0.,
        }
    } else {
        let viewport_width = (available_bar - BAR_CHROME).max(BUTTON_WIDTH);
        OverflowLayout {
            track_width,
            viewport_width,
            bar_width: available_bar,
            max_scroll: (track_width - viewport_width).max(0.),
        }
    }
}

/// Clamps an oversized hover bar to `row_width - PAD_LEFT - PAD_RIGHT` (`.container_V_VY9Q` `padding-inline: 32px 14px`
/// with `.vc-message-popover { max-width: 100% }`), leaving bars that already fit untouched.
pub(super) fn overflow_layout(track_width: f32, row_width: f32) -> OverflowLayout {
    if row_width <= 0. {
        return OverflowLayout {
            track_width,
            viewport_width: track_width,
            bar_width: track_width + BAR_CHROME,
            max_scroll: 0.,
        };
    }
    overflow_layout_with_limit(track_width, row_width - PAD_LEFT - PAD_RIGHT)
}

/// Resolves vertical offset and horizontal overflow bounds for `message`:
/// keeps the official `-16px` position when the bar fits beside the header, clamps plugin-expanded bars to stay
/// clear of timestamp/pronouns when >= 211px of stock space remains, and lifts to `-32px` otherwise.
pub(super) fn resolve_header_layout(
    track_width: f32,
    row_width: f32,
    default_top: f32,
    cozy_group_header: bool,
    header_right: Option<f32>,
) -> (f32, OverflowLayout) {
    if !cozy_group_header || row_width <= 0. {
        return (default_top, overflow_layout(track_width, row_width));
    }
    let Some(header_right) = header_right else {
        return (default_top, overflow_layout(track_width, row_width));
    };
    let row_limit = (row_width - PAD_LEFT - PAD_RIGHT).max(BAR_CHROME + BUTTON_WIDTH);
    let clearance = row_width - PAD_RIGHT - (header_right + HEADER_GAP);
    let natural_bar = track_width + BAR_CHROME;
    if natural_bar <= clearance {
        (default_top, overflow_layout_with_limit(track_width, row_limit))
    } else if clearance >= STOCK_BAR_WIDTH {
        (
            default_top,
            overflow_layout_with_limit(track_width, clearance.min(row_limit)),
        )
    } else {
        (
            LIFTED_HEADER_TOP,
            overflow_layout_with_limit(track_width, row_limit),
        )
    }
}

/// Clamps a scroll offset after adding `delta`.
pub(super) fn scroll_step(offset: f32, delta: f32, max_scroll: f32) -> f32 {
    (offset + delta).clamp(0., max_scroll.max(0.))
}

/// One overflow-arrow click moves 75% of the visible track (`direction` is `-1.` left or `1.` right).
pub(super) fn arrow_step(offset: f32, direction: f32, viewport_width: f32, max_scroll: f32) -> f32 {
    scroll_step(offset, direction * viewport_width * 0.75, max_scroll)
}

/// `(show_left_arrow, show_right_arrow)` for an overflow track at `offset`.
pub(super) fn show_arrows(offset: f32, max_scroll: f32) -> (bool, bool) {
    if max_scroll <= 0.5 {
        return (false, false);
    }
    (offset > 0.5, offset < max_scroll - 0.5)
}

/// Current horizontal scroll offset for `message`: starts scrolled to the right end (`max_scroll`) so the primary
/// action buttons on the right remain visible, matching `.vc-popover-overflow`.
pub(super) fn scroll_offset(message: Id, max_scroll: f32) -> f32 {
    if max_scroll <= 0.5 {
        SCROLL.with(|cell| {
            if cell.get().is_some_and(|(owner, _)| owner == message) {
                cell.set(None);
            }
        });
        return 0.;
    }
    SCROLL.with(|cell| {
        let next = match cell.get() {
            Some((owner, offset)) if owner == message => offset.clamp(0., max_scroll),
            _ => max_scroll,
        };
        cell.set(Some((message, next)));
        next
    })
}

/// Moves `message`'s overflow track by one arrow click (`direction`: `-1.` left, `1.` right).
pub(super) fn step_scroll(message: Id, direction: f32, viewport_width: f32, max_scroll: f32) {
    let current = scroll_offset(message, max_scroll);
    let next = arrow_step(current, direction, viewport_width, max_scroll);
    SCROLL.with(|cell| cell.set(Some((message, next))));
}

/// Moves `message`'s overflow track by a mouse-wheel delta.
pub(super) fn wheel_scroll(message: Id, delta: f32, max_scroll: f32) {
    let current = scroll_offset(message, max_scroll);
    let next = scroll_step(current, delta, max_scroll);
    SCROLL.with(|cell| cell.set(Some((message, next))));
}

/// Capture only: the message whose bar was drawn last and the bar's box (`x y w h`), for the harness.
#[cfg(feature = "capture")]
pub(crate) fn bar_report() -> Option<(Id, [f32; 4])> {
    BAR.with(Cell::get).map(|(id, bounds)| {
        (
            id,
            [
                f32::from(bounds.origin.x),
                f32::from(bounds.origin.y),
                f32::from(bounds.size.width),
                f32::from(bounds.size.height),
            ],
        )
    })
}

/// The pointer at `at` is inside the box of `message` (as last laid out with its bar).
pub(super) fn row_contains(message: Id, at: Point<Pixels>) -> bool {
    ROW.with(Cell::get)
        .is_some_and(|(owner, bounds)| owner == message && bounds.contains(&at))
}

/// Which message's hover state the pointer at `at` belongs to, for the message `row` whose hover changed: the bar
/// is inside its message (`buttonContainer_2i8Bfm` is a child of `.message`), so where it overlaps the message above,
/// the pointer is still on the message that owns it. `shown` is the message whose bar is drawn now.
pub(super) fn hover_after(
    row: Id,
    inside: bool,
    current: Option<Id>,
    at: Point<Pixels>,
) -> Option<Id> {
    let on_bar = BAR
        .with(Cell::get)
        .filter(|(owner, bounds)| current == Some(*owner) && bounds.contains(&at))
        .map(|(owner, _)| owner);
    hover_rule(row, inside, current, on_bar)
}

/// The rule behind `hover_after`, with `on_bar` the owner of the bar under the pointer.
fn hover_rule(row: Id, inside: bool, current: Option<Id>, on_bar: Option<Id>) -> Option<Id> {
    match on_bar {
        Some(owner) => Some(owner),
        None if inside => Some(row),
        None if current == Some(row) => None,
        None => current,
    }
}

/// Records whether Shift is held; true when that changed.
pub(super) fn set_shift(held: bool) -> bool {
    SHIFT.with(|cell| cell.replace(held) != held)
}

pub(super) fn shift_held() -> bool {
    SHIFT.with(Cell::get)
}

/// `top` of `.container_V_VY9Q` from its message's box: -25px, or -16px for `.isHeader:not(.isReply)`. `isHeader` is
/// a cozy message that starts its group and is a type a person writes; `isReply` a cozy reply that has its reference
/// (`nx` in module 891522).
pub(super) fn bar_top(head: bool, compact: bool, kind: u64, has_reference: bool) -> f32 {
    let header = !compact && head && USER_MESSAGE.contains(&kind);
    let reply = !compact && kind == REPLY && has_reference;
    if header && !reply { -16. } else { -25. }
}

/// What the bar is built from (the hook at the top of `nA`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Caps {
    pub developer: bool,
    pub bookmarked: bool,
    pub reminder: bool,
    pub can_pin: bool,
    pub pinned: bool,
    pub can_start_thread: bool,
    pub can_view_thread: bool,
    pub can_forward: bool,
    pub can_reply: bool,
    pub can_edit: bool,
    pub can_react: bool,
    pub can_publish: bool,
    pub can_delete: bool,
    /// Shift held, not in keyboard mode, and no picker or menu of the bar open.
    pub expanded: bool,
    /// Not in the pinned client: the QuickMention plugin's button (`plugin_hooks.rs`).
    pub quick_mention: bool,
    /// Not in the pinned client: the DownloadAllAttachments plugin's button (`plugin_hooks/download_all.rs`).
    pub download_all: bool,
    /// Not in the pinned client: Translate+ (`plugin_hooks/translate_plus.rs`).
    pub translate: bool,
    /// Not in the pinned client: InvisibleChat (`plugin_hooks/invisible_chat.rs`).
    pub decrypt_invisible: bool,
    /// Not in the pinned client: MessageLogger's Clear history (a message with history), and whether the message is
    /// a deleted one in its highlight (only that button shows, `plugin_hooks/message_logger.rs`).
    pub clear_history: bool,
    pub deleted: bool,
    /// Not in the pinned client: ShowAllMessageButtons with `noQuickReacts` off keeps the quick reactions in the
    /// expanded bar (`plugin_hooks/show_all_message_buttons.rs`).
    pub quick_expanded: bool,
    /// Not in the pinned client: HideMedia (`plugin_hooks/hide_media.rs`).
    pub hide_media: bool,
    /// Not in the pinned client: HideMessages (`plugin_hooks/hide_messages.rs`).
    pub hide_message: bool,
    /// Not in the pinned client: DecodeBase64 (`plugin_hooks/decode_base64.rs`).
    pub decode_base64: bool,
    /// Not in the pinned client: RepeatMessages (`plugin_hooks/repeat_messages.rs`).
    pub repeat_message: bool,
    /// Not in the pinned client: ViewRaw (`plugin_hooks/view_raw.rs`).
    pub view_raw: bool,
    /// Not in the pinned client: FindReply (`plugin_hooks/find_reply.rs`).
    pub find_reply: bool,
    /// Not in the pinned client: UnitConverter (`plugin_hooks/unit_converter.rs`).
    pub unit_converter: bool,
    /// Not in the pinned client: Husk (`plugin_hooks/husk.rs`).
    pub husk: bool,
    /// Not in the pinned client: AddAttachments (`plugin_hooks/add_attachments.rs`).
    pub add_attachments: bool,
}

/// One button of the bar, in its order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Button {
    CopyId,
    CopyLink,
    MarkUnread,
    Bookmark,
    Pin,
    Thread,
    /// The three quick reactions and the separator after them.
    Quick,
    AddReaction,
    Reply,
    Edit,
    Forward,
    ViewThread,
    Publish,
    Delete,
    More,
    /// Not in the pinned client: QuickMention (`plugin_hooks.rs`).
    QuickMention,
    /// Not in the pinned client: DownloadAllAttachments (`plugin_hooks/download_all.rs`).
    DownloadAll,
    /// Not in the pinned client: Translate+ (`plugin_hooks/translate_plus.rs`).
    Translate,
    /// Not in the pinned client: InvisibleChat (`plugin_hooks/invisible_chat.rs`).
    DecryptInvisible,
    /// Not in the pinned client: MessageLogger's Clear history (`plugin_hooks/message_logger.rs`).
    ClearHistory,
    /// Not in the pinned client: HideMedia (`plugin_hooks/hide_media.rs`).
    HideMedia,
    /// Not in the pinned client: HideMessages (`plugin_hooks/hide_messages.rs`).
    HideMessage,
    /// Not in the pinned client: DecodeBase64 (`plugin_hooks/decode_base64.rs`).
    DecodeBase64,
    /// Not in the pinned client: RepeatMessages (`plugin_hooks/repeat_messages.rs`).
    RepeatMessage,
    /// Not in the pinned client: ViewRaw (`plugin_hooks/view_raw.rs`).
    ViewRaw,
    /// Not in the pinned client: FindReply (`plugin_hooks/find_reply.rs`).
    FindReply,
    /// Not in the pinned client: UnitConverter (`plugin_hooks/unit_converter.rs`).
    UnitConverter,
    /// Not in the pinned client: Husk (`plugin_hooks/husk.rs`).
    Husk,
    /// Not in the pinned client: AddAttachments (`plugin_hooks/add_attachments.rs`).
    AddAttachments,
}

/// The buttons of `nA`, left to right. The expanded bar (Shift held) leads with the shortcuts and drops the quick
/// reactions; Delete takes More's place when it is offered.
pub(super) fn buttons(caps: Caps) -> Vec<Button> {
    let mut out = Vec::new();
    // Not in the pinned client: a deleted message's bar keeps only MessageLogger's Clear history
    // (`.messagelogger-deleted [class*="buttonsInner"] [role="button"]:not([aria-label="Clear history"])`).
    if caps.deleted {
        if caps.clear_history {
            out.push(Button::ClearHistory);
        }
        return out;
    }
    let x = caps.expanded;
    if x {
        if caps.developer {
            out.push(Button::CopyId);
        }
        out.push(Button::CopyLink);
        out.push(Button::MarkUnread);
        if !caps.reminder {
            out.push(Button::Bookmark);
        }
        if caps.can_pin {
            out.push(Button::Pin);
        }
        if caps.can_start_thread && caps.can_forward {
            out.push(Button::Thread);
        }
        if caps.can_reply && caps.can_edit {
            out.push(Button::Reply);
        }
    }
    if caps.can_react && (!x || caps.quick_expanded) {
        out.push(Button::Quick);
    }
    // Vencord's message popover buttons sit between the quick reactions and Add Reaction, in plugin order.
    if caps.download_all {
        out.push(Button::DownloadAll);
    }
    if caps.add_attachments {
        out.push(Button::AddAttachments);
    }
    if caps.clear_history {
        out.push(Button::ClearHistory);
    }
    if caps.quick_mention {
        out.push(Button::QuickMention);
    }
    if caps.translate {
        out.push(Button::Translate);
    }
    if caps.decrypt_invisible {
        out.push(Button::DecryptInvisible);
    }
    if caps.hide_media {
        out.push(Button::HideMedia);
    }
    if caps.hide_message {
        out.push(Button::HideMessage);
    }
    if caps.decode_base64 {
        out.push(Button::DecodeBase64);
    }
    if caps.repeat_message {
        out.push(Button::RepeatMessage);
    }
    if caps.view_raw {
        out.push(Button::ViewRaw);
    }
    if caps.find_reply {
        out.push(Button::FindReply);
    }
    if caps.unit_converter {
        out.push(Button::UnitConverter);
    }
    if caps.husk {
        out.push(Button::Husk);
    }
    if caps.can_react {
        out.push(Button::AddReaction);
    }
    if caps.can_reply && !caps.can_edit {
        out.push(Button::Reply);
    }
    if caps.can_edit {
        out.push(Button::Edit);
    }
    if caps.can_forward {
        out.push(Button::Forward);
    }
    if caps.can_start_thread && !caps.can_forward {
        out.push(Button::Thread);
    }
    if !caps.can_start_thread && caps.can_view_thread {
        out.push(Button::ViewThread);
    }
    if caps.can_publish {
        out.push(Button::Publish);
    }
    if caps.can_delete && x {
        out.push(Button::Delete);
    } else {
        out.push(Button::More);
    }
    out
}

impl Root {
    /// The pointer is on a message of the group that the row `row_ix` starts (`F` in module 21299 dispatches
    /// `ANIMATE_CHAT_AVATAR` keyed by `<groupId>:<authorId>`, so the group's avatar plays while any of its messages is
    /// hovered).
    pub(super) fn group_hovered(&self, row_ix: usize) -> bool {
        let Some(hovered) = self.hovered else {
            return false;
        };
        if row_ix >= self.rows.len() {
            return false;
        }
        let Some(channel) = self.channel else {
            return false;
        };
        let Some(messages) = self.stores.messages.get(&channel) else {
            return false;
        };
        // A compact row of the group's middle looks back to the row that starts the group.
        let start = self.rows[..=row_ix]
            .iter()
            .rposition(|row| matches!(row, super::Row::Message { head: true, .. }))
            .unwrap_or(row_ix);
        let ids = self.rows.iter().skip(start).map_while(|row| match row {
            super::Row::Message { index, head } => Some((*index, *head)),
            _ => None,
        });
        group_contains(
            ids,
            |index| messages.get(index).map(|message| message.id),
            hovered,
        )
    }

    /// The reaction picker is open on this message: its row stays selected (tint and bar) as while its menu is.
    pub(super) fn reaction_picker_on(&self, message: &Message) -> bool {
        self.picker.as_ref().is_some_and(|open| {
            open.target
                == super::picker::Target::Reaction {
                    channel: message.channel_id,
                    message: message.id,
                }
        })
    }

    /// True while a message context menu or hover-bar reaction picker locks row hover switching.
    pub(super) fn message_hover_locked(&self) -> bool {
        self.menu.is_some()
            || self
                .picker
                .as_ref()
                .is_some_and(|open| matches!(open.target, super::picker::Target::Reaction { .. }))
    }

    /// The hook at the top of `nA` for this message in the channel in view.
    pub(super) fn bar_caps(&self, message: &Message, own: bool) -> Caps {
        let kind = message.kind;
        let user_message = USER_MESSAGE.contains(&kind);
        let saved = self.saved_flags(message.id);
        let channel = self.current_channel();
        let private = channel.is_none() && self.current_dm().is_some();
        // `isSystemDM()`: no pin (module 492841), reaction (module 707985) or reply (module 517997 `u`) there.
        let system_dm = channel.is_none()
            && self
                .current_dm()
                .is_some_and(|dm| self.stores.is_system_dm(dm));
        let can = |permission: u64| {
            channel.is_some_and(|channel| self.can_in_channel(channel, permission))
        };
        let channel_type = channel.map(|channel| match channel.kind {
            ChannelKind::Text => 0,
            ChannelKind::Voice => 2,
            ChannelKind::Category => 4,
            ChannelKind::Other(other) => other,
        });
        let forum_like = matches!(channel_type, Some(15 | 16));
        // Module 406704 `n` (`g` and `C`).
        let can_start_thread = channel_type.is_some_and(|kind| THREAD_PARENTS.contains(&kind))
            && if forum_like {
                can(SEND_MESSAGES)
            } else {
                can(CREATE_PUBLIC_THREADS | READ_MESSAGE_HISTORY)
            }
            && message.flags & HAS_THREAD == 0
            && user_message;
        // Module 406704 `R`: the thread is known and may be seen.
        let can_view_thread = message.flags & HAS_THREAD != 0
            && self
                .current_guild()
                .is_some_and(|guild| guild.threads.iter().any(|thread| thread.id == message.id))
            && can(VIEW_CHANNEL);
        // Module 492841.
        let can_pin = user_message
            && !system_dm
            && (private || can(PIN_MESSAGES | READ_MESSAGE_HISTORY))
            && !matches!(channel_type, Some(2 | 13));
        // Module 707985 `disableReactionCreates` with the "Show emoji reactions" setting.
        let can_react = self.pref_on("chat_emoji_render_reactions", true)
            && !system_dm
            && (private || can(ADD_REACTIONS)
                || (channel.is_none() && self.current_guild().is_some_and(|guild| {
                    guild.threads.iter().find(|thread| thread.id == message.channel_id)
                        .and_then(|thread| guild.channels.iter().find(|c| c.id == thread.parent_id))
                        .is_some_and(|parent| self.can_in_channel(parent, ADD_REACTIONS))
                })));
        let can_edit = own && user_message;
        Caps {
            developer: self.pref_on("developer_mode", false),
            bookmarked: saved.bookmarked,
            reminder: saved.reminder,
            can_pin,
            pinned: message.pinned,
            can_start_thread,
            can_view_thread,
            can_forward: FORWARDABLE.contains(&kind),
            can_reply: REPLYABLE.contains(&kind) && !system_dm,
            can_edit,
            can_react,
            can_publish: self.can_publish(message),
            can_delete: (own || can(MANAGE_MESSAGES)) && !UNDELETABLE.contains(&kind),
            expanded: false,
            quick_mention: super::plugin_hooks::quick_mention(private || can(SEND_MESSAGES)),
            download_all: super::plugin_hooks::download_all(message),
            translate: super::plugin_hooks::translate_plus(&message.content)
                || super::plugin_hooks::translate::offers_translate(&message.content),
            decrypt_invisible: super::plugin_hooks::invisible_chat::offers_decrypt(
                &message.content,
            ),
            clear_history: super::plugin_hooks::message_logger_history(message),
            deleted: super::plugin_hooks::message_logger_highlight(message.id).is_some(),
            quick_expanded: super::plugin_hooks::show_all_message_buttons()
                .is_some_and(|settings| settings.quick_reacts),
            hide_media: super::plugin_hooks::hide_media::hide_media_on()
                && (!message.attachments.is_empty() || !message.embeds.is_empty()),
            hide_message: super::plugin_hooks::hide_messages::show_popover_button(),
            decode_base64: super::plugin_hooks::decode_base64::on() && !message.content.is_empty(),
            repeat_message: super::plugin_hooks::repeat_messages::on()
                && (!message.content.is_empty() || !message.attachments.is_empty()),
            view_raw: super::plugin_hooks::view_raw::on(),
            find_reply: self.find_reply_button_visible(message),
            unit_converter: super::plugin_hooks::unit_converter::is_enabled()
                && !message.content.trim().is_empty(),
            husk: super::plugin_hooks::husk::on() && can_react,
            add_attachments: self.can_add_attachments_to(message),
        }
    }
}

/// Whether `hovered` is one of the messages of the group whose rows (message index, starts a group) begin at the
/// group's first row.
fn group_contains(
    rows: impl Iterator<Item = (usize, bool)>,
    id_of: impl Fn(usize) -> Option<Id>,
    hovered: Id,
) -> bool {
    rows.enumerate()
        .take_while(|(at, (_, head))| *at == 0 || !*head)
        .any(|(_, (index, _))| id_of(index) == Some(hovered))
}

/// The label and icon of a plain button (`ni.qv` of module 194085). Quick and Publish draw their own.
pub(super) fn label_icon(button: Button, caps: Caps) -> (&'static str, &'static str) {
    match button {
        Button::CopyId => (dc_intl::tr("Copy Message ID"), "menu_id"),
        Button::CopyLink => (dc_intl::tr("Copy Link"), "menu_copy_message_link"),
        Button::MarkUnread => (dc_intl::tr("Mark Unread"), "menu_mark_unread"),
        Button::Bookmark if caps.bookmarked => {
            (dc_intl::tr("Remove Bookmark"), "menu_remove_bookmark")
        }
        Button::Bookmark => (dc_intl::tr("Bookmark Message"), "menu_bookmark_message"),
        Button::Pin if caps.pinned => (dc_intl::tr("Unpin Message"), "menu_pin_message"),
        Button::Pin => (dc_intl::tr("Pin Message"), "menu_pin_message"),
        Button::Thread => (dc_intl::tr("Create Thread"), "menu_create_thread"),
        Button::ViewThread => (dc_intl::tr("View Thread"), "menu_create_thread"),
        Button::AddReaction | Button::Quick => (dc_intl::tr("Add Reaction"), "msg_react"),
        Button::Reply => (dc_intl::tr("Reply"), "menu_reply"),
        Button::Edit => (dc_intl::tr("Edit"), "msg_edit"),
        Button::Forward => (dc_intl::tr("Forward"), "msg_forward"),
        Button::Publish => (dc_intl::tr("Publish"), "announcement_channel"),
        Button::Delete => (dc_intl::tr("Delete"), "msg_trash"),
        Button::More => (dc_intl::tr("More"), "msg_more"),
        Button::QuickMention => ("Quick Mention", "plugin_mention"),
        Button::DownloadAll => (super::plugin_hooks::DOWNLOAD_ALL, "plugin_cloud_download"),
        Button::Translate => ("Translate", "plugin_translate"),
        Button::DecryptInvisible => ("Decrypt Message", "channel_private_lock"),
        Button::ClearHistory => ("Clear history", "plugin_history"),
        Button::HideMedia => ("Hide / Show Media", "clips_eye"),
        Button::HideMessage => ("Hide Message", "eye_slash"),
        Button::DecodeBase64 => ("Decode Base64", "file_language"),
        Button::RepeatMessage => ("Repeat (Shift: Reply)", "system_refresh"),
        Button::ViewRaw => ("View Raw", "clips_copy"),
        Button::FindReply => ("Jump to Reply", "menu_reply"),
        Button::UnitConverter => ("Convert Units", "system_refresh"),
        Button::Husk => ("Husk", "msg_react"),
        Button::AddAttachments => ("Add Attachments", "attach"),
    }
}

/// The second line of a quick reaction's tooltip (`wunKKA`, `XVx5BN`).
pub(super) fn quick_hint(reacted: bool) -> &'static str {
    if reacted {
        dc_intl::tr("Click to remove")
    } else {
        dc_intl::tr("Click to react")
    }
}

/// `.popover_DpHsW6` wears `--shadow-low`, and `--shadow-medium` while the pointer is over it, through
/// `transition: box-shadow .1s ease-out` (`wrapper_Z0MHyc`). `t` runs from rest (0) to hovered (1); the shadow's
/// parts are interpolated one by one, as CSS does. Dark, darker and midnight: `0 1px 4px 0 / .14` and
/// `0 4px 8px 0 / .16`; light: `.08` for both.
pub(super) fn popover_shadow(t: f32) -> BoxShadow {
    let (low, medium) = if matches!(theme(), Theme::Light) {
        (0.08, 0.08)
    } else {
        (0.14, 0.16)
    };
    let mix = |a: f32, b: f32| a + (b - a) * t;
    BoxShadow {
        color: hsla(0., 0., 0., mix(low, medium)),
        offset: point(px(0.), px(mix(1., 4.))),
        blur_radius: px(mix(4., 8.)),
        spread_radius: px(0.),
        inset: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain() -> Caps {
        Caps {
            can_react: true,
            can_reply: true,
            can_forward: true,
            ..Caps::default()
        }
    }

    #[test]
    fn others_messages_offer_reply_and_own_offer_edit() {
        assert_eq!(
            buttons(plain()),
            [
                Button::Quick,
                Button::AddReaction,
                Button::Reply,
                Button::Forward,
                Button::More
            ]
        );
        let own = Caps {
            can_edit: true,
            ..plain()
        };
        assert_eq!(
            buttons(own),
            [
                Button::Quick,
                Button::AddReaction,
                Button::Edit,
                Button::Forward,
                Button::More
            ]
        );
    }

    #[test]
    fn create_thread_shows_only_when_forward_does_not_until_shift() {
        let threadable = Caps {
            can_start_thread: true,
            ..plain()
        };
        assert!(!buttons(threadable).contains(&Button::Thread));
        let no_forward = Caps {
            can_forward: false,
            ..threadable
        };
        assert_eq!(
            buttons(no_forward),
            [
                Button::Quick,
                Button::AddReaction,
                Button::Reply,
                Button::Thread,
                Button::More
            ]
        );
        let viewing = Caps {
            can_view_thread: true,
            ..plain()
        };
        assert!(buttons(viewing).contains(&Button::ViewThread));
    }

    #[test]
    fn shift_expands_with_shortcuts_and_delete_replaces_more() {
        let own = Caps {
            can_edit: true,
            can_pin: true,
            can_start_thread: true,
            can_delete: true,
            developer: true,
            expanded: true,
            ..plain()
        };
        assert_eq!(
            buttons(own),
            [
                Button::CopyId,
                Button::CopyLink,
                Button::MarkUnread,
                Button::Bookmark,
                Button::Pin,
                Button::Thread,
                Button::Reply,
                Button::AddReaction,
                Button::Edit,
                Button::Forward,
                Button::Delete
            ]
        );
        let reminder = Caps {
            reminder: true,
            can_delete: false,
            ..own
        };
        let list = buttons(reminder);
        assert!(!list.contains(&Button::Bookmark));
        assert_eq!(list.last(), Some(&Button::More));
    }

    #[test]
    fn the_bar_sits_16px_up_only_on_a_cozy_group_head_written_by_a_person() {
        assert_eq!(bar_top(true, false, 0, false), -16.);
        assert_eq!(bar_top(false, false, 0, false), -25.);
        assert_eq!(bar_top(true, true, 0, false), -25.);
        // A reply with its reference, and a system line.
        assert_eq!(bar_top(true, false, 19, true), -25.);
        assert_eq!(bar_top(true, false, 19, false), -16.);
        assert_eq!(bar_top(true, false, 7, false), -25.);
    }

    #[test]
    fn the_shadow_runs_from_low_to_medium() {
        let rest = popover_shadow(0.);
        assert_eq!(rest.offset.y, px(1.));
        assert_eq!(rest.blur_radius, px(4.));
        let over = popover_shadow(1.);
        assert_eq!(over.offset.y, px(4.));
        assert_eq!(over.blur_radius, px(8.));
    }

    #[test]
    fn quick_reaction_hint_follows_the_own_reaction() {
        assert_eq!(quick_hint(false), "Click to react");
        assert_eq!(quick_hint(true), "Click to remove");
        assert_eq!(
            label_icon(Button::Bookmark, Caps::default()).0,
            "Bookmark Message"
        );
    }

    #[test]
    fn the_bar_keeps_its_message_hovered_over_the_message_above() {
        // Entering the message above while on the lower message's bar: the lower one stays.
        assert_eq!(hover_rule(1, true, Some(2), Some(2)), Some(2));
        // Leaving the lower message's box onto its bar: it stays.
        assert_eq!(hover_rule(2, false, Some(2), Some(2)), Some(2));
        // Off the bar, the ordinary rules.
        assert_eq!(hover_rule(1, true, Some(2), None), Some(1));
        assert_eq!(hover_rule(2, false, Some(2), None), None);
        assert_eq!(hover_rule(2, false, Some(1), None), Some(1));
        // A stale bar of a message that is no longer hovered counts for nothing.
        record_bar(
            7,
            Bounds::new(point(px(0.), px(0.)), gpui::size(px(10.), px(10.))),
        );
        assert_eq!(
            hover_after(1, true, Some(3), point(px(5.), px(5.))),
            Some(1)
        );
        assert_eq!(
            hover_after(1, true, Some(7), point(px(5.), px(5.))),
            Some(7)
        );
    }

    /// Coming up from its message, the pointer reaches the bar's border first: still the bar, so the message keeps it.
    #[test]
    fn the_bars_border_is_the_bar() {
        let inside = Bounds::new(point(px(1038.5), px(436.)), gpui::size(px(88.), px(32.)));
        record_bar(5, bar_box(inside));
        // The bottom border row, under the overlay's box.
        let border = point(px(1082.), px(468.));
        assert!(!inside.contains(&border));
        assert_eq!(hover_after(5, false, Some(5), border), Some(5));
        begin_frame();
    }

    /// A wheel turn over the bar scrolls its message away: the next frame draws no bar for it, so the message now
    /// under the pointer takes the hover.
    #[test]
    fn after_a_scroll_the_row_under_the_pointer_takes_the_bar() {
        let at = point(px(1150.), px(514.));
        record_bar(
            1,
            Bounds::new(point(px(1068.), px(498.)), gpui::size(px(181.), px(32.))),
        );
        // The bar is still where it was drawn: the pointer on it stays on its message.
        assert_eq!(hover_after(2, true, Some(1), at), Some(1));
        begin_frame();
        assert_eq!(hover_after(2, true, Some(1), at), Some(2));
    }

    #[test]
    fn a_group_ends_at_the_next_head() {
        let rows = [(0, true), (1, false), (2, false), (3, true), (4, false)];
        let id_of = |index: usize| Some(100 + index as Id);
        assert!(group_contains(rows.iter().copied(), id_of, 102));
        assert!(group_contains(rows.iter().copied(), id_of, 100));
        assert!(!group_contains(rows.iter().copied(), id_of, 104));
        assert!(group_contains(rows[3..].iter().copied(), id_of, 104));
    }

    #[test]
    fn shift_changes_are_reported_once() {
        assert!(!set_shift(false));
        assert!(set_shift(true));
        assert!(shift_held());
        assert!(!set_shift(true));
        assert!(set_shift(false));
    }

    #[test]
    fn stock_bar_matches_211px_and_fits_minimum_chat_column() {
        let list = buttons(plain());
        // 3 quick reactions (84) + separator (9) + 4 buttons (112) = 205; + 6px border/padding = 211.
        let track = track_width(&list, 3);
        assert_eq!(track, 205.);
        let layout = overflow_layout(track, 284.);
        assert_eq!(layout.bar_width, 211.);
        assert_eq!(layout.viewport_width, 205.);
        assert_eq!(layout.max_scroll, 0.);
        assert_eq!(show_arrows(0., layout.max_scroll), (false, false));
    }

    #[test]
    fn oversized_plugin_bar_clamps_to_row_insets_and_scrolls_from_right() {
        let with_plugins = Caps {
            quick_mention: true,
            translate: true,
            ..plain()
        };
        let list = buttons(with_plugins);
        // 5 quick reactions (140) + separator (9) + 6 buttons (168) = 317; + 6px chrome = 323.
        let track = track_width(&list, 5);
        assert_eq!(track, 317.);
        // At 940px with member list open, the message row is 284px -> available bar is 284 - 46 = 238px.
        let layout = overflow_layout(track, 284.);
        assert_eq!(layout.bar_width, 238.);
        assert_eq!(layout.viewport_width, 232.);
        assert_eq!(layout.max_scroll, 85.);
        // Initial scroll offset starts flush right so the right-side action buttons stay visible.
        let initial = scroll_offset(55, layout.max_scroll);
        assert_eq!(initial, 85.);
        assert_eq!(show_arrows(initial, layout.max_scroll), (true, false));
        // Clicking the left arrow moves left by 75% of the visible viewport, clamped at 0.
        step_scroll(55, -1., layout.viewport_width, layout.max_scroll);
        assert_eq!(scroll_offset(55, layout.max_scroll), 0.);
        assert_eq!(show_arrows(0., layout.max_scroll), (false, true));
        // Wheel right into the middle shows both arrows.
        wheel_scroll(55, 40., layout.max_scroll);
        assert_eq!(scroll_offset(55, layout.max_scroll), 40.);
        assert_eq!(show_arrows(40., layout.max_scroll), (true, true));
        // Switching to another message resets to its right end.
        assert_eq!(scroll_offset(56, layout.max_scroll), 85.);
        // When the window widens enough that everything fits, scroll resets to 0.
        assert_eq!(scroll_offset(56, 0.), 0.);
    }

    #[test]
    fn empty_quick_reactions_omit_separator_width() {
        let list = buttons(plain());
        assert_eq!(track_width(&list, 0), 4. * BUTTON_WIDTH);
    }

    #[test]
    fn measured_row_width_triggers_refresh_only_on_mismatch() {
        let used = row_width(99, 300.);
        assert_eq!(used, 300.);
        // Same width measured: no refresh needed.
        assert!(!record_row(
            99,
            Bounds::new(point(px(0.), px(0.)), gpui::size(px(300.), px(48.))),
        ));
        // Different width measured: signals one refresh, then subsequent reads return the exact width.
        assert!(record_row(
            99,
            Bounds::new(point(px(0.), px(0.)), gpui::size(px(284.), px(48.))),
        ));
        assert_eq!(row_width(99, 300.), 284.);
        assert!(!record_row(
            99,
            Bounds::new(point(px(0.), px(0.)), gpui::size(px(284.), px(48.))),
        ));
    }

    #[test]
    fn resolve_header_layout_handles_all_three_clearance_regimes() {
        // Regime 1: natural 211px stock bar fits beside header -> official -16px and unclamped width.
        let (top1, lay1) = resolve_header_layout(205., 624., -16., true, Some(300.));
        assert_eq!(top1, -16.);
        assert_eq!(lay1.bar_width, 211.);
        assert_eq!(lay1.max_scroll, 0.);

        // Regime 2: clearance = 624 - 14 - (340 + 8) = 262 (>= 211), but plugin bar is 323px -> stay at -16px and scroll!
        let (top2, lay2) = resolve_header_layout(317., 624., -16., true, Some(340.));
        assert_eq!(top2, -16.);
        assert_eq!(lay2.bar_width, 262.);
        assert_eq!(lay2.viewport_width, 256.);
        assert_eq!(lay2.max_scroll, 61.);

        // Regime 3: clearance = 624 - 14 - (420 + 8) = 182 (< 211) -> lift bar above header to -32px!
        let (top3, lay3) = resolve_header_layout(205., 624., -16., true, Some(420.));
        assert_eq!(top3, LIFTED_HEADER_TOP);
        assert_eq!(lay3.bar_width, 211.);
        assert_eq!(lay3.max_scroll, 0.);

        // Non-cozy or reply rows keep their caller top even when header_right is small.
        let (top_reply, _) = resolve_header_layout(205., 624., -25., false, Some(420.));
        assert_eq!(top_reply, -25.);
    }

    #[test]
    fn header_probe_records_single_line_and_wrapped_headers_and_refreshes_once() {
        begin_frame();
        assert_eq!(header_right(77), None);
        record_row(
            77,
            Bounds::new(point(px(100.), px(200.)), gpui::size(px(624.), px(48.))),
        );
        // Single-line header ending at x=410 -> 310px from row origin; first measurement triggers refresh.
        assert!(record_header_right(
            77,
            Bounds::new(point(px(410.), px(202.)), gpui::size(px(0.), px(1.))),
        ));
        assert_eq!(header_right(77), Some(310.));
        // Matching repeat measurement needs no refresh.
        assert!(!record_header_right(
            77,
            Bounds::new(point(px(410.), px(202.)), gpui::size(px(0.), px(1.))),
        ));
        // Wrapped header (y >= row.y + 24) maps right edge to row width - 24 = 600 and triggers refresh once.
        assert!(record_header_right(
            77,
            Bounds::new(point(px(210.), px(224.)), gpui::size(px(0.), px(1.))),
        ));
        assert_eq!(header_right(77), Some(600.));
        assert!(!record_header_right(
            77,
            Bounds::new(point(px(210.), px(224.)), gpui::size(px(0.), px(1.))),
        ));
    }
}
