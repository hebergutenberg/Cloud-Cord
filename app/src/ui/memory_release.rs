//! What the client lets go of when its windows leave the user's sight or the system runs short of memory, by the
//! official client's release table: each kind of held media is released for some reasons, either only what no window
//! draws or all of it. After the releases that follow the window being hidden, and after a critical one, every window is
//! drawn again, so no frame refers to something released. The heaps' free pages then go back to the system at once
//! (`heap_trim`).
//!
//! Kinds of the official table with no counterpart here are listed with what stands in for them, if anything: local
//! clips, chat placeholders and text previews have none; frame buffers and GPU frames belong to the renderer, whose
//! atlas tiles go with the decoded pictures they hold.

use super::Root;
use gpui::{App, Context, Entity, WeakEntity, Window, WindowVisibility};
use std::cell::Cell;
use std::time::{Duration, Instant};

/// Why the caches are released, in the official order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Reason {
    /// No window of the client is focused.
    Unfocused,
    /// The main window was minimised or hidden to the tray.
    Hidden,
    /// Still hidden [`HIDDEN_PURGE_AFTER`] after it was hidden.
    HiddenAgain,
    /// The system suspends while the window is shown or hidden. Not watched yet.
    SuspendShown,
    SuspendHidden,
    /// Under 10 % of physical memory available (`memory_pressure`).
    Moderate,
    /// Under 5 %.
    Critical,
}

/// How much of a kind goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    /// What no window draws.
    NotDrawn,
    /// Everything; what is on screen is made again when drawn.
    All,
}

/// The kinds of held media of the official release table, in its order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Stage {
    DecodedImages,
    SpriteComposites,
    KeptAnimationLoops,
    AnimationFiles,
    LocalClips,
    ChatPlaceholders,
    TextPreviews,
    FrameBuffers,
    GpuFrames,
}

use Mode::{All, NotDrawn};
use Reason::*;

/// The official table: for each kind, the reasons it is released for and how much.
const TABLE: [(Stage, &[(Reason, Mode)]); 9] = [
    (
        Stage::DecodedImages,
        &[
            (Unfocused, NotDrawn),
            (Hidden, NotDrawn),
            (SuspendShown, NotDrawn),
            (SuspendHidden, All),
            (Moderate, NotDrawn),
            (Critical, All),
        ],
    ),
    (
        Stage::SpriteComposites,
        &[
            (Hidden, All),
            (HiddenAgain, All),
            (SuspendHidden, All),
            (Critical, All),
        ],
    ),
    (
        Stage::KeptAnimationLoops,
        &[
            (Unfocused, NotDrawn),
            (Hidden, All),
            (HiddenAgain, All),
            (Moderate, All),
            (Critical, All),
        ],
    ),
    (
        Stage::AnimationFiles,
        &[
            (Unfocused, NotDrawn),
            (Hidden, NotDrawn),
            (HiddenAgain, NotDrawn),
            (SuspendShown, NotDrawn),
            (SuspendHidden, NotDrawn),
            (Critical, NotDrawn),
        ],
    ),
    (
        Stage::LocalClips,
        &[
            (Unfocused, All),
            (Hidden, All),
            (HiddenAgain, All),
            (Moderate, All),
            (Critical, All),
        ],
    ),
    (
        Stage::ChatPlaceholders,
        &[
            (Hidden, All),
            (HiddenAgain, All),
            (SuspendHidden, All),
            (Critical, All),
        ],
    ),
    (
        Stage::TextPreviews,
        &[(SuspendHidden, All), (Critical, All)],
    ),
    (
        Stage::FrameBuffers,
        &[
            (Unfocused, All),
            (Hidden, All),
            (HiddenAgain, All),
            (Critical, All),
        ],
    ),
    (
        Stage::GpuFrames,
        &[
            (Unfocused, NotDrawn),
            (Hidden, NotDrawn),
            (HiddenAgain, NotDrawn),
        ],
    ),
];

/// The kinds released for `reason`, with how much of each, in table order.
pub(crate) fn stages(reason: Reason) -> impl Iterator<Item = (Stage, Mode)> {
    TABLE.iter().filter_map(move |(stage, cells)| {
        cells
            .iter()
            .find(|(cell, _)| *cell == reason)
            .map(|(_, mode)| (*stage, *mode))
    })
}

/// Whether every window is drawn again after the release.
pub(crate) fn redraws(reason: Reason) -> bool {
    matches!(reason, Hidden | HiddenAgain | SuspendHidden | Critical)
}

/// Whether the stores that are fetched again on their own are trimmed too: once the window stayed hidden, and under
/// memory pressure.
pub(super) fn trims_stores(reason: Reason) -> bool {
    matches!(reason, HiddenAgain | Moderate | Critical)
}

/// Tighter cap on off-screen disk-backed encoded images kept when unfocused or hidden.
const BACKGROUND_DISK_ENCODED_BUDGET: usize = 2 * 1024 * 1024;

/// Grace delay before a hidden window trims GPUI buffers and detaches its hidden swap chain.
/// Quick minimize/restore cycles cancel this cleanly; sustained hides still release GPU memory.
pub(super) const HIDDEN_DETACH_AFTER: Duration = Duration::from_secs(10);

/// A window still hidden this long after it was hidden is released again (`HiddenAgain`), its stores with it.
const HIDDEN_PURGE_AFTER: Duration = Duration::from_secs(300);
/// Shorter delay before `HiddenAgain` while a detected game is running (`30 s`).
const HIDDEN_PURGE_GAME_AFTER: Duration = Duration::from_secs(30);
/// Poll interval for main-window occlusion while shown and unfocused behind other applications.
const OCCLUSION_POLL_INTERVAL: Duration = Duration::from_millis(500);
/// Upper bound on top-level windows inspected above the main window in Z-order.
#[cfg(windows)]
const OCCLUSION_Z_WALK_LIMIT: usize = 64;

/// Whether `reason` immediately releases prepared Lottie ASTs.
/// `Unfocused` defers to `lottie`'s own 10 s idle timer to avoid re-parse stutters on quick focus changes
/// or while visible `AlwaysAnimate` stickers play.
pub(super) fn releases_prepared_lottie(reason: Reason) -> bool {
    matches!(
        reason,
        Hidden | HiddenAgain | SuspendShown | SuspendHidden | Critical
    )
}

/// Whether `reason` trims GPUI layout/GPU buffers immediately. `Unfocused` relies on `memory_trim`'s
/// periodic quiet-idle loop, and `Hidden` schedules trimming after [`HIDDEN_DETACH_AFTER`].
pub(super) fn trims_gpui_immediately(reason: Reason) -> bool {
    matches!(
        reason,
        HiddenAgain | SuspendShown | SuspendHidden | Moderate | Critical
    )
}

/// Whether a scheduled hidden trim/detach task for `scheduled_hide` should still execute.
pub(super) fn should_run_hidden_detach(
    scheduled_hide: u64,
    current_hide: u64,
    shown: bool,
) -> bool {
    current_hide == scheduled_hide && !shown
}

/// Delay before a hidden window executes `HiddenAgain`.
pub(crate) fn hidden_purge_after(game_mode_active: bool) -> Duration {
    if game_mode_active {
        HIDDEN_PURGE_GAME_AFTER
    } else {
        HIDDEN_PURGE_AFTER
    }
}

pub(super) fn remaining_hidden_purge(
    hidden_at: Option<Instant>,
    now: Instant,
    game_mode_active: bool,
) -> Option<Duration> {
    let target = hidden_purge_after(game_mode_active);
    let elapsed = now.saturating_duration_since(hidden_at?);
    Some(target.saturating_sub(elapsed))
}

/// Whether `SpriteComposites` (nameplates and member avatar composites) are dropped for `reason`.
/// Immediate `Hidden` is kept intact so quick Alt-Tab never flashes uncomposed rows; sustained hides
/// (`HiddenAgain`) and `Critical` pressure release them and rebuild seamlessly on restore.
pub(crate) fn releases_sprite_composites(reason: Reason) -> bool {
    matches!(reason, HiddenAgain | Critical)
}

thread_local! {
    /// Counts the main window's hides, so a purge timer from an earlier hide does nothing.
    static HIDES: Cell<u64> = const { Cell::new(0) };
    /// The main window is shown: neither minimised nor hidden to the tray.
    static SHOWN: Cell<bool> = const { Cell::new(true) };
    /// The main window is shown (`SHOWN == true`) but completely covered by an opaque window of another process.
    static OCCLUDED: Cell<bool> = const { Cell::new(false) };
    /// Generation counter preventing duplicate 500 ms occlusion poll loops from stacking.
    static OCCLUSION_POLL_GEN: Cell<u64> = const { Cell::new(0) };
    /// Native main window handle (`HWND` on Windows), captured in [`watch_window`].
    #[cfg(windows)]
    static MAIN_HWND: Cell<usize> = const { Cell::new(0) };
    /// GPUI window id of the watched main window so occlusion pauses only the main window, never popouts.
    static MAIN_WINDOW_ID: Cell<u64> = const { Cell::new(0) };
    /// GPUI window id of the in-game overlay's window (0 while there is none), see [`set_overlay_window`].
    static OVERLAY_WINDOW_ID: Cell<u64> = const { Cell::new(0) };
    /// When the main window entered `WindowVisibility::Hidden`, cleared when shown again.
    static HIDDEN_AT: Cell<Option<Instant>> = const { Cell::new(None) };
    /// Latest `HIDES` generation for which `HiddenAgain` already executed, preventing duplicate purges.
    static PURGED_HIDE: Cell<u64> = const { Cell::new(0) };
}

/// Pure geometry check: whether non-empty `cover` (`[left, top, right, bottom]`) completely covers non-empty `mine`.
/// Even 1 px peeking out returns `false` so animations continue smoothly on side-by-side or secondary monitors.
pub(crate) fn is_rect_covered(mine: [i32; 4], cover: [i32; 4]) -> bool {
    let mine_non_empty = mine[2] > mine[0] && mine[3] > mine[1];
    let cover_non_empty = cover[2] > cover[0] && cover[3] > cover[1];
    mine_non_empty
        && cover_non_empty
        && cover[0] <= mine[0]
        && cover[1] <= mine[1]
        && cover[2] >= mine[2]
        && cover[3] >= mine[3]
}

/// Whether an occluding window's extended styles and layered attributes indicate a strictly opaque surface.
/// Any `WS_EX_TRANSPARENT`, `LWA_COLORKEY`, `alpha < 255`, or `UpdateLayeredWindow` per-pixel alpha
/// (`layered_attrs == None` when `WS_EX_LAYERED` is set) is treated as non-opaque.
#[cfg(any(windows, test))]
fn is_window_strictly_opaque(
    ex_style: u32,
    ws_ex_transparent: u32,
    ws_ex_layered: u32,
    layered_attrs: Option<(u8, u32)>,
    lwa_alpha: u32,
) -> bool {
    if (ex_style & ws_ex_transparent) != 0 {
        return false;
    }
    if (ex_style & ws_ex_layered) != 0 {
        return matches!(layered_attrs, Some((255, flags)) if flags == lwa_alpha);
    }
    true
}

/// Desktop shell window classes that must never count as occluders.
#[cfg(any(windows, test))]
fn is_ignored_shell_class(class_name: &str) -> bool {
    matches!(class_name, "Progman" | "WorkerW" | "Shell_TrayWnd")
}

#[cfg(windows)]
fn is_ignored_shell_class_utf16(wide: &[u16]) -> bool {
    if wide.len() > 16 || wide.iter().any(|&code| code > 0x7f) {
        return false;
    }
    let mut ascii = [0u8; 16];
    for (dst, &src) in ascii.iter_mut().zip(wide) {
        *dst = src as u8;
    }
    std::str::from_utf8(&ascii[..wide.len()]).is_ok_and(is_ignored_shell_class)
}

fn effective_shown_for(shown: bool, occluded: bool) -> bool {
    shown && !occluded
}

#[cfg(any(windows, test))]
fn should_continue_occlusion_poll(
    poll_gen: u64,
    current_gen: u64,
    shown: bool,
    unfocused: bool,
) -> bool {
    poll_gen == current_gen && shown && unfocused
}

/// Whether the main window is shown and not completely occluded behind another process's opaque window.
pub(crate) fn effective_shown() -> bool {
    effective_shown_for(SHOWN.get(), OCCLUDED.get())
}

/// Whether `window` is both non-hidden and (for the watched main window) not completely occluded.
/// Secondary/popout windows are unaffected by main-window occlusion.
pub(crate) fn window_effectively_visible(window: &Window) -> bool {
    if window.visibility() == WindowVisibility::Hidden {
        return false;
    }
    let main_id = MAIN_WINDOW_ID.get();
    !(OCCLUDED.get()
        && main_id != 0
        && window.window_handle().window_id().as_u64() == main_id)
}

#[cfg(windows)]
fn hwnd_of(window: &Window) -> usize {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match HasWindowHandle::window_handle(window)
        .ok()
        .map(|handle| handle.as_raw())
    {
        Some(RawWindowHandle::Win32(handle)) => handle.hwnd.get() as usize,
        _ => 0,
    }
}

#[cfg(windows)]
#[allow(unsafe_code)]
unsafe fn window_bounds(hwnd: windows::Win32::Foundation::HWND) -> Option<[i32; 4]> {
    use windows::Win32::Foundation::RECT;
    use windows::Win32::Graphics::Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
    use windows::Win32::UI::WindowsAndMessaging::GetWindowRect;

    let mut rect = RECT::default();
    // SAFETY: read-only DWM extended frame bounds query with exact `RECT` output buffer size.
    let ok = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            (&raw mut rect).cast(),
            size_of::<RECT>() as u32,
        )
        .is_ok()
            || GetWindowRect(hwnd, &mut rect).is_ok()
    };
    ok.then_some([rect.left, rect.top, rect.right, rect.bottom])
}

/// Returns `true` only when some visible, non-minimized, non-cloaked, strictly opaque top-level window belonging
/// to another process sits above `mine` in Z-order and completely covers `mine`'s frame bounds.
#[cfg(windows)]
#[allow(unsafe_code)]
fn is_hwnd_occluded(mine: windows::Win32::Foundation::HWND) -> bool {
    use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
    use windows::Win32::System::Threading::GetCurrentProcessId;
    use windows::Win32::UI::WindowsAndMessaging::{
        GW_HWNDPREV, GWL_EXSTYLE, GetClassNameW, GetLayeredWindowAttributes, GetWindow,
        GetWindowLongW, GetWindowThreadProcessId, IsIconic, IsWindowVisible,
        LAYERED_WINDOW_ATTRIBUTES_FLAGS, LWA_ALPHA, WS_EX_LAYERED, WS_EX_TRANSPARENT,
    };

    if mine.0.is_null() {
        return false;
    }
    // SAFETY: read-only Win32/DWM window enumeration queries; stale handles fail cleanly and are skipped.
    unsafe {
        let Some(mine_rect) = window_bounds(mine) else {
            return false;
        };
        if mine_rect[2] <= mine_rect[0] || mine_rect[3] <= mine_rect[1] {
            return false;
        }
        let current_pid = GetCurrentProcessId();
        let mut class_buf = [0u16; 64];
        let mut cur = mine;
        for _ in 0..OCCLUSION_Z_WALK_LIMIT {
            let Ok(prev) = GetWindow(cur, GW_HWNDPREV) else {
                return false;
            };
            if prev.0.is_null() {
                return false;
            }
            cur = prev;
            if cur == mine {
                continue;
            }
            let mut pid = 0u32;
            GetWindowThreadProcessId(cur, Some(&mut pid));
            if pid == 0 || pid == current_pid {
                continue;
            }
            if !IsWindowVisible(cur).as_bool() || IsIconic(cur).as_bool() {
                continue;
            }
            let mut cloaked = 0u32;
            if DwmGetWindowAttribute(
                cur,
                DWMWA_CLOAKED,
                (&raw mut cloaked).cast(),
                size_of::<u32>() as u32,
            )
            .is_ok()
                && cloaked != 0
            {
                continue;
            }
            let ex_style = GetWindowLongW(cur, GWL_EXSTYLE) as u32;
            let layered_attrs = if (ex_style & WS_EX_LAYERED.0) != 0 {
                let mut alpha = 0u8;
                let mut flags = LAYERED_WINDOW_ATTRIBUTES_FLAGS(0);
                GetLayeredWindowAttributes(cur, None, Some(&mut alpha), Some(&mut flags))
                    .ok()
                    .map(|()| (alpha, flags.0))
            } else {
                None
            };
            if !is_window_strictly_opaque(
                ex_style,
                WS_EX_TRANSPARENT.0,
                WS_EX_LAYERED.0,
                layered_attrs,
                LWA_ALPHA.0,
            ) {
                continue;
            }
            let class_len = GetClassNameW(cur, &mut class_buf) as usize;
            if class_len > 0 && is_ignored_shell_class_utf16(&class_buf[..class_len.min(class_buf.len())])
            {
                continue;
            }
            let Some(cover_rect) = window_bounds(cur) else {
                continue;
            };
            if is_rect_covered(mine_rect, cover_rect) {
                return true;
            }
        }
        false
    }
}

#[cfg(windows)]
fn probe_main_window_occluded() -> bool {
    if crate::storage::is_capture_run() {
        return false;
    }
    let raw = MAIN_HWND.get();
    if raw == 0 {
        return false;
    }
    is_hwnd_occluded(windows::Win32::Foundation::HWND(raw as *mut _))
}

#[cfg(not(windows))]
fn probe_main_window_occluded() -> bool {
    false
}

fn stop_occlusion_poll() {
    OCCLUSION_POLL_GEN.set(OCCLUSION_POLL_GEN.get().wrapping_add(1));
}

#[cfg(windows)]
fn sync_main_window_occluded(occluded: bool, cx: &mut App) {
    let occluded = occluded && !crate::storage::is_capture_run();
    let main_id = MAIN_WINDOW_ID.get();
    if main_id == 0 {
        return;
    }
    for handle in cx.windows() {
        if handle.window_id().as_u64() == main_id {
            let _ = handle.update(cx, |_, window, _| window.set_occluded(occluded));
            break;
        }
    }
}

#[cfg(windows)]
fn apply_occlusion_transition(root: &Entity<Root>, occluded: bool, cx: &mut App) {
    if OCCLUDED.replace(occluded) == occluded {
        return;
    }
    tracing::debug!(occluded, "main window occlusion changed");
    super::motion::set_window_visible(effective_shown());
    sync_main_window_occluded(occluded, cx);
    root.update(cx, |root, cx| {
        root.update_power_mode(cx);
        if !occluded && SHOWN.get() {
            cx.notify();
        }
    });
}

/// Capture runs only: the id of the main window `watch_window` registered.
#[cfg(feature = "capture")]
pub(crate) fn main_window_id() -> u64 {
    MAIN_WINDOW_ID.get()
}

/// Capture runs only: the main window counts as completely covered by another application's window (or not), as the
/// occlusion poll decides outside a harness run, which leaves a capture run's window alone.
#[cfg(feature = "capture")]
pub(crate) fn harness_occlude(occluded: bool, cx: &mut App) {
    stop_occlusion_poll();
    OCCLUDED.set(occluded);
    super::motion::set_window_visible(effective_shown());
    let main_id = MAIN_WINDOW_ID.get();
    for handle in cx.windows() {
        if handle.window_id().as_u64() == main_id {
            let _ = handle.update(cx, |_, window, _| window.set_occluded(occluded));
            break;
        }
    }
}

/// Clears occlusion state and cancels any background poll when the main window regains focus.
/// Returns `true` if the window was previously occluded so the caller can trigger a resume redraw.
pub(crate) fn on_window_focused(window: &Window) -> bool {
    stop_occlusion_poll();
    let was_occluded = OCCLUDED.replace(false);
    super::motion::set_window_visible(effective_shown());
    if !crate::storage::is_capture_run() {
        window.set_occluded(false);
    }
    was_occluded
}

/// Checks occlusion immediately when the client loses focus while the main window is shown, and starts a
/// single generation-guarded 500 ms poll that exits as soon as focus returns or the window becomes `Hidden`.
/// Returns `true` if occlusion cleared (`true -> false`) so the caller can schedule a redraw without
/// re-entrantly updating `Root`.
pub(crate) fn on_window_unfocused(weak: WeakEntity<Root>, window: &Window, cx: &mut App) -> bool {
    if !SHOWN.get() || !main_in_background(cx) {
        stop_occlusion_poll();
        let was_occluded = OCCLUDED.replace(false);
        super::motion::set_window_visible(effective_shown());
        if !crate::storage::is_capture_run() {
            window.set_occluded(false);
        }
        return was_occluded && SHOWN.get();
    }
    let occluded = probe_main_window_occluded();
    let was_occluded = OCCLUDED.replace(occluded);
    if was_occluded != occluded {
        tracing::debug!(occluded, "main window occlusion changed");
    }
    super::motion::set_window_visible(effective_shown());
    if !crate::storage::is_capture_run() {
        window.set_occluded(occluded);
    }
    let poll_gen = OCCLUSION_POLL_GEN.get().wrapping_add(1);
    OCCLUSION_POLL_GEN.set(poll_gen);
    #[cfg(windows)]
    if MAIN_HWND.get() != 0 && !crate::storage::is_capture_run() {
        cx.spawn(async move |cx| {
            loop {
                cx.background_executor()
                    .timer(OCCLUSION_POLL_INTERVAL)
                    .await;
                let keep_going = cx.update(|cx| {
                    if !should_continue_occlusion_poll(
                        poll_gen,
                        OCCLUSION_POLL_GEN.get(),
                        SHOWN.get(),
                        main_in_background(cx),
                    ) {
                        if !main_in_background(cx) && OCCLUDED.replace(false) {
                            super::motion::set_window_visible(effective_shown());
                            sync_main_window_occluded(false, cx);
                            if let Some(root) = weak.upgrade() {
                                root.update(cx, |root, cx| {
                                    root.update_power_mode(cx);
                                    if SHOWN.get() {
                                        cx.notify();
                                    }
                                });
                            }
                        }
                        return false;
                    }
                    let Some(root) = weak.upgrade() else {
                        return false;
                    };
                    let occluded = probe_main_window_occluded();
                    apply_occlusion_transition(&root, occluded, cx);
                    true
                });
                if !keep_going {
                    break;
                }
            }
        })
        .detach();
    }
    #[cfg(not(windows))]
    let _ = (weak, cx, OCCLUSION_POLL_INTERVAL);
    was_occluded && !occluded
}

fn schedule_hidden_purge(weak: WeakEntity<Root>, hide: u64, delay: Duration, cx: &mut App) {
    if delay.is_zero() {
        cx.defer(move |cx| {
            if HIDES.get() != hide || PURGED_HIDE.get() == hide {
                return;
            }
            PURGED_HIDE.set(hide);
            let _ = weak.update(cx, |root, cx| root.release_memory(HiddenAgain, cx));
        });
        return;
    }
    cx.spawn(async move |cx| {
        cx.background_executor().timer(delay).await;
        if HIDES.get() != hide || PURGED_HIDE.get() == hide {
            return;
        }
        PURGED_HIDE.set(hide);
        let _ = weak.update(cx, |root, cx| root.release_memory(HiddenAgain, cx));
    })
    .detach();
}

fn detach_hidden_swap_chains(cx: &mut App) {
    // Spawn onto the next foreground turn so no window is mid-`update_window_erased`.
    cx.spawn(async move |cx| {
        cx.update(|cx| {
            for handle in cx.windows() {
                let _ = handle.update(cx, |_, window, _| window.release_hidden_swap_chain());
            }
            crate::heap_trim::wake();
        });
    })
    .detach();
}

fn schedule_hidden_trim_and_detach(hide: u64, cx: &mut App) {
    cx.spawn(async move |cx| {
        cx.background_executor().timer(HIDDEN_DETACH_AFTER).await;
        cx.update(|cx| {
            if !should_run_hidden_detach(hide, HIDES.get(), SHOWN.get()) {
                return;
            }
            super::memory_trim::trim_gpui_buffers(cx);
            for handle in cx.windows() {
                let _ = handle.update(cx, |_, window, _| window.release_hidden_swap_chain());
            }
            crate::heap_trim::wake();
        });
    })
    .detach();
}

/// No window of the client is focused.
pub(crate) fn client_unfocused(cx: &gpui::App) -> bool {
    super::voice_video::client_unfocused(cx)
}

/// Records the in-game overlay's window (`None` once it is closed). The overlay sits over the game: it taking the
/// keyboard when unlocked leaves the main window exactly as covered as it was.
pub(crate) fn set_overlay_window(id: Option<u64>) {
    OVERLAY_WINDOW_ID.set(id.unwrap_or(0));
}

/// Whether the main window's occlusion is watched: no window of the client is focused, or the focused one is the
/// in-game overlay.
fn main_in_background(cx: &gpui::App) -> bool {
    main_in_background_for(
        client_unfocused(cx),
        cx.active_window().map(|handle| handle.window_id().as_u64()),
        OVERLAY_WINDOW_ID.get(),
    )
}

fn main_in_background_for(client_unfocused: bool, active: Option<u64>, overlay: u64) -> bool {
    client_unfocused || (overlay != 0 && active == Some(overlay))
}

/// Whether the releases run (a perf run can measure without them: `CLOUDCORD_PERF_LEGACY=release`).
fn enabled() -> bool {
    #[cfg(feature = "capture")]
    if crate::perf::legacy("release") {
        return false;
    }
    true
}

/// Whether restoring from `Hidden` needs an explicit redraw (including unfocused `SW_SHOWNOACTIVATE`).
pub(super) fn should_notify_on_visibility(was_shown: bool, visibility: WindowVisibility) -> bool {
    !was_shown && visibility != WindowVisibility::Hidden
}

/// Releases on the main window's events: when no window of the client is focused any more, when the main window is
/// hidden and again when it stays hidden.
pub(crate) fn watch_window(root: &Entity<Root>, window: &mut Window) {
    MAIN_WINDOW_ID.set(window.window_handle().window_id().as_u64());
    #[cfg(windows)]
    MAIN_HWND.set(hwnd_of(window));
    SHOWN.set(window.visibility() != WindowVisibility::Hidden);
    OCCLUDED.set(false);
    let weak = root.downgrade();
    window
        .observe_window_visibility(move |visibility, window, cx| {
            let Some(root) = weak.upgrade() else {
                return;
            };
            let hide = HIDES.get() + 1;
            HIDES.set(hide);
            let visible = visibility != WindowVisibility::Hidden;
            let was_shown = SHOWN.replace(visible);
            let became_unoccluded = if !visible {
                stop_occlusion_poll();
                OCCLUDED.set(false);
                super::motion::set_window_visible(false);
                if !crate::storage::is_capture_run() {
                    window.set_occluded(false);
                }
                false
            } else if main_in_background(cx) {
                on_window_unfocused(root.downgrade(), window, cx)
            } else {
                on_window_focused(window)
            };
            root.update(cx, |root, cx| {
                root.update_power_mode(cx);
                if should_notify_on_visibility(was_shown, visibility) || became_unoccluded {
                    cx.notify();
                }
            });
            if visible {
                HIDDEN_AT.set(None);
                return;
            }
            HIDDEN_AT.set(Some(Instant::now()));
            let game_running = root.update(cx, |root, cx| {
                root.release_memory(Hidden, cx);
                root.game_mode_active()
            });
            schedule_hidden_purge(
                root.downgrade(),
                hide,
                hidden_purge_after(game_running),
                cx,
            );
        })
        .detach();
}

/// Releases by the system's memory pressure (`memory_pressure`), in the main view `root_of` gives at the time. Started
/// once for the process.
pub(crate) fn watch_pressure(
    root_of: impl Fn(&App) -> Option<Entity<Root>> + 'static,
    cx: &mut App,
) {
    if !enabled() {
        return;
    }
    // A perf run on a busy machine can measure without the system's pressure: `CLOUDCORD_PERF_LEGACY=pressure`.
    #[cfg(feature = "capture")]
    if crate::perf::legacy("pressure") {
        return;
    }
    static STARTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if STARTED.swap(true, std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    let mut levels = crate::memory_pressure::start();
    cx.spawn(async move |cx| {
        while let Some(level) = levels.recv().await {
            let reason = match level {
                crate::memory_pressure::Level::Moderate => Moderate,
                crate::memory_pressure::Level::Critical => Critical,
                crate::memory_pressure::Level::Normal => continue,
            };
            cx.update(|cx| {
                if let Some(root) = root_of(cx) {
                    root.update(cx, |root, cx| root.release_memory(reason, cx));
                }
            });
        }
    })
    .detach();
}

impl Root {
    /// Releases what `reason` releases, then gives the heaps' free pages back.
    pub(crate) fn release_memory(&mut self, reason: Reason, cx: &mut Context<Self>) {
        if !enabled() {
            return;
        }
        tracing::debug!(?reason, "memory release");
        // Snapshot on-screen source image ids before `release_all` / sprite-composite drops clear active tables, so
        // `trim_memory_under_pressure` keeps currently visible encoded assets pinned while still freeing decoded pixels.
        let pre_release_protected = if trims_stores(reason) {
            super::image_cache::sync_painted();
            self.protected_image_ids()
        } else {
            std::collections::HashSet::new()
        };
        for (stage, mode) in stages(reason) {
            match (stage, mode) {
                // Losing focus arms the background sweep, which lets go of pictures not drawn once they were off
                // screen for its background idle time, rather than at the moment focus moves elsewhere.
                (Stage::DecodedImages, NotDrawn) if reason == Unfocused => {
                    super::image_cache::start(cx);
                }
                // The first frames GIF picker tiles keep while scrolled out of view are decoded pictures no window
                // draws.
                (Stage::DecodedImages, NotDrawn) => {
                    super::image_cache::release_not_drawn(cx);
                    self.release_off_screen_posters(cx);
                }
                (Stage::DecodedImages, All) => {
                    super::image_cache::release_all(cx);
                    self.release_off_screen_posters(cx);
                }
                // The composites of animated avatars, decorations and nameplates. Immediate `Hidden` keeps them warm so
                // quick Alt-Tab never flashes uncomposed rows; sustained hides (`HiddenAgain`) and `Critical` release
                // them while source bytes remain pinned in `Root::images` and animations re-download cleanly on restore.
                (Stage::SpriteComposites, _) => {
                    if releases_sprite_composites(reason) {
                        self.release_nameplates(cx);
                        self.release_member_avatars(cx);
                    }
                }
                (Stage::KeptAnimationLoops, NotDrawn) => self.release_not_drawn_kept_loops(cx),
                (Stage::KeptAnimationLoops, All) => self.release_kept_loops(cx),
                (Stage::AnimationFiles, _) => {
                    super::lottie_icon::release_unused(cx);
                    if releases_prepared_lottie(reason) {
                        crate::lottie::release_prepared();
                    }
                    let now = std::time::Instant::now();
                    self.sticker_ui.player.borrow_mut().trim_idle(now);
                    self.profile_effects.borrow_mut().trim_idle(now);
                }
                (
                    Stage::LocalClips
                    | Stage::ChatPlaceholders
                    | Stage::TextPreviews
                    | Stage::FrameBuffers
                    | Stage::GpuFrames,
                    _,
                ) => {}
            }
        }
        if trims_stores(reason) {
            self.trim_memory_under_pressure(&pre_release_protected, cx);
        } else if matches!(reason, Unfocused | Hidden) {
            super::image_cache::sync_painted();
            let protected = self.protected_image_ids();
            let tracked = super::image_cache::tracked_ids();
            if reason == Hidden {
                self.evict_closed_surface_encoded(
                    super::image_retry::now_ms(),
                    0,
                    &protected,
                    &tracked,
                );
            }
            if crate::ui::start_cache::enabled() {
                let dropped = self.images.evict_matching_to_budget(
                    &protected,
                    BACKGROUND_DISK_ENCODED_BUDGET,
                    crate::net::disk_cacheable_raw_image_kind,
                );
                for key in dropped {
                    self.requested.remove(&key);
                }
            } else {
                let shop_idle = (!self.shop_active()).then_some(0);
                let dropped = self.images.evict_with_shop_idle(
                    super::image_retry::now_ms(),
                    &protected,
                    BACKGROUND_DISK_ENCODED_BUDGET,
                    BACKGROUND_DISK_ENCODED_BUDGET / 2,
                    0,
                    0,
                    shop_idle,
                );
                for key in dropped {
                    self.requested.remove(&key);
                }
            }
            let gone = self.images.take_gone_ids();
            if !gone.is_empty() {
                super::image_cache::forget_unpainted(&gone, cx);
            }
            self.images.shrink_sparse();
            super::image_retry::shrink_set_if_sparse(&mut self.requested);
        }
        if matches!(reason, Hidden | HiddenAgain | Moderate | Critical) {
            self.clear_go_live_thumbnails(cx);
            self.release_idle_paused_videos(true, cx);
            dc_media::trim_scratch();
        }
        let redraw = redraws(reason);
        let trim_now = trims_gpui_immediately(reason);
        let detach_now = reason == HiddenAgain;
        let schedule_hidden_detach = reason == Hidden;
        let hide = HIDES.get();
        // After the pictures released above have left the atlas (their drops are deferred too).
        cx.defer(move |cx| {
            if redraw {
                cx.refresh_windows();
            }
            if trim_now {
                super::memory_trim::trim_gpui_buffers(cx);
            }
            if detach_now {
                detach_hidden_swap_chains(cx);
            } else if schedule_hidden_detach {
                schedule_hidden_trim_and_detach(hide, cx);
            }
            crate::heap_trim::wake();
        });
    }

    /// Whether at least one detected game is currently running.
    pub(crate) fn game_mode_active(&self) -> bool {
        !self.detect.store.running_games().is_empty()
    }

    /// Shortens an active hidden-purge timer to [`HIDDEN_PURGE_GAME_AFTER`] when a game launches while hidden.
    pub(crate) fn on_game_mode_changed(&mut self, playing: bool, cx: &mut Context<Self>) {
        if !playing || SHOWN.get() || !enabled() {
            return;
        }
        let hide = HIDES.get();
        if PURGED_HIDE.get() == hide {
            return;
        }
        let Some(remaining) = remaining_hidden_purge(HIDDEN_AT.get(), Instant::now(), true) else {
            return;
        };
        schedule_hidden_purge(self.weak.clone(), hide, remaining, cx);
    }

    /// EcoQoS, priority class, and per-thread media policy while the client is in the background (`crate::power`).
    pub(crate) fn update_power_mode(&self, cx: &App) {
        let shown = effective_shown();
        let always_animate_shown = shown
            && super::plugin_hooks::always_animate_enabled()
            && !super::voice_video::is_fake_unfocused();
        let mode = power_mode(
            !client_unfocused(cx),
            always_animate_shown,
            self.call.is_some(),
            self.video_hub.borrow().media_playing(shown),
            dc_voice::voice_player::engine().status().playing,
            super::plugin_hooks::picture_in_picture::is_playing(),
            dc_clips::recorder().has_source(),
        );
        crate::power::apply(mode, cx);
    }
}

/// Power mode decision from window focus, visible `AlwaysAnimate` playback, active voice call, real-time media
/// playback (including `VoiceMessagesInBackground` and `PictureInPicture`), and active Clips recording.
fn power_mode(
    focused: bool,
    always_animate_shown: bool,
    voice_connected: bool,
    video_playing: bool,
    voice_message_playing: bool,
    pip_playing: bool,
    clips_recording: bool,
) -> crate::power::Mode {
    crate::power::mode(
        focused || always_animate_shown,
        voice_connected,
        video_playing || voice_message_playing || pip_playing || clips_recording,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moderate_frees_pictures_not_drawn_loops_and_clips() {
        let got: Vec<_> = stages(Moderate).collect();
        assert_eq!(
            got,
            vec![
                (Stage::DecodedImages, NotDrawn),
                (Stage::KeptAnimationLoops, All),
                (Stage::LocalClips, All),
            ]
        );
    }

    #[test]
    fn critical_frees_everything_but_gpu_frames() {
        let got: Vec<_> = stages(Critical).map(|(stage, _)| stage).collect();
        assert_eq!(got.len(), 8);
        assert!(!got.contains(&Stage::GpuFrames));
        assert!(stages(Critical).any(|cell| cell == (Stage::DecodedImages, All)));
    }

    #[test]
    fn unfocused_only_drops_what_is_not_drawn_among_pictures() {
        assert!(stages(Unfocused).any(|cell| cell == (Stage::DecodedImages, NotDrawn)));
        assert!(!stages(Unfocused).any(|(stage, _)| stage == Stage::SpriteComposites));
    }

    #[test]
    fn hidden_and_critical_redraw_unfocused_and_moderate_do_not() {
        assert!(redraws(Hidden));
        assert!(redraws(HiddenAgain));
        assert!(redraws(SuspendHidden));
        assert!(redraws(Critical));
        assert!(!redraws(Unfocused));
        assert!(!redraws(SuspendShown));
        assert!(!redraws(Moderate));
    }

    #[test]
    fn a_long_hide_and_pressure_trim_the_stores() {
        assert!(trims_stores(Moderate));
        assert!(trims_stores(Critical));
        assert!(trims_stores(HiddenAgain));
        assert!(!trims_stores(Hidden));
        assert!(!trims_stores(Unfocused));
    }

    #[test]
    fn restoring_from_hidden_requests_immediate_notify() {
        assert!(should_notify_on_visibility(false, WindowVisibility::Visible));
        assert!(!should_notify_on_visibility(false, WindowVisibility::Hidden));
        assert!(!should_notify_on_visibility(true, WindowVisibility::Visible));
        assert!(!should_notify_on_visibility(true, WindowVisibility::Hidden));
    }

    #[test]
    fn hidden_purge_uses_30s_delay_in_game_mode_and_300s_otherwise() {
        assert_eq!(hidden_purge_after(false), Duration::from_secs(300));
        assert_eq!(hidden_purge_after(true), Duration::from_secs(30));

        let hidden_at = Instant::now();
        assert_eq!(remaining_hidden_purge(None, hidden_at, true), None);
        assert_eq!(
            remaining_hidden_purge(Some(hidden_at), hidden_at + Duration::from_secs(10), true),
            Some(Duration::from_secs(20))
        );
        assert_eq!(
            remaining_hidden_purge(Some(hidden_at), hidden_at + Duration::from_secs(45), true),
            Some(Duration::ZERO)
        );
        assert_eq!(
            remaining_hidden_purge(Some(hidden_at), hidden_at + Duration::from_secs(45), false),
            Some(Duration::from_secs(255))
        );
    }

    #[test]
    fn sprite_composites_release_on_hidden_again_and_critical_only() {
        assert!(!releases_sprite_composites(Unfocused));
        assert!(!releases_sprite_composites(Hidden));
        assert!(releases_sprite_composites(HiddenAgain));
        assert!(!releases_sprite_composites(Moderate));
        assert!(releases_sprite_composites(Critical));
    }

    #[test]
    fn power_mode_covers_focus_idle_call_voice_messages_pip_and_clips() {
        use crate::power::Mode as PowerMode;

        // Focused always stays Full regardless of active call, media, or clip recording.
        assert_eq!(
            power_mode(true, false, false, false, false, false, false),
            PowerMode::Full
        );
        assert_eq!(
            power_mode(true, false, true, false, false, false, false),
            PowerMode::Full
        );
        assert_eq!(
            power_mode(true, false, false, true, true, true, true),
            PowerMode::Full
        );

        // Visible window with AlwaysAnimate stays Full even when unfocused.
        assert_eq!(
            power_mode(false, true, false, false, false, false, false),
            PowerMode::Full
        );

        // Background with nothing active (or hidden even with AlwaysAnimate ON) enters IdleBackground.
        assert_eq!(
            power_mode(false, false, false, false, false, false, false),
            PowerMode::IdleBackground
        );

        // Background with a voice call, active video, VoiceMessagesInBackground, PictureInPicture, or
        // standalone Clips recording uses BackgroundMedia (normal priority + per-thread opt-out).
        assert_eq!(
            power_mode(false, false, true, false, false, false, false),
            PowerMode::BackgroundMedia
        );
        assert_eq!(
            power_mode(false, false, false, true, false, false, false),
            PowerMode::BackgroundMedia
        );
        assert_eq!(
            power_mode(false, false, false, false, true, false, false),
            PowerMode::BackgroundMedia
        );
        assert_eq!(
            power_mode(false, false, false, false, false, true, false),
            PowerMode::BackgroundMedia
        );
        assert_eq!(
            power_mode(false, false, false, false, false, false, true),
            PowerMode::BackgroundMedia
        );
    }

    #[test]
    fn unfocused_defers_heavy_trims_and_hidden_uses_grace_delay() {
        assert!(!trims_gpui_immediately(Unfocused));
        assert!(!trims_gpui_immediately(Hidden));
        assert!(trims_gpui_immediately(HiddenAgain));
        assert!(trims_gpui_immediately(SuspendShown));
        assert!(trims_gpui_immediately(SuspendHidden));
        assert!(trims_gpui_immediately(Moderate));
        assert!(trims_gpui_immediately(Critical));

        assert!(!releases_prepared_lottie(Unfocused));
        assert!(releases_prepared_lottie(Hidden));
        assert!(releases_prepared_lottie(HiddenAgain));
        assert!(releases_prepared_lottie(SuspendShown));
        assert!(releases_prepared_lottie(SuspendHidden));
        assert!(releases_prepared_lottie(Critical));

        assert_eq!(HIDDEN_DETACH_AFTER, Duration::from_secs(10));
        assert!(should_run_hidden_detach(5, 5, false));
        // Restored before the grace timer fired: cancelled.
        assert!(!should_run_hidden_detach(5, 6, true));
        // Restored and hidden again before the first timer fired: superseded.
        assert!(!should_run_hidden_detach(5, 7, false));
        // Still reported shown for same generation: skipped.
        assert!(!should_run_hidden_detach(5, 5, true));
    }

    #[test]
    fn occlusion_rect_coverage_requires_non_empty_full_containment() {
        let mine = [0, 0, 2560, 1440];
        // Exact borderless fullscreen cover and larger multi-monitor cover.
        assert!(is_rect_covered(mine, [0, 0, 2560, 1440]));
        assert!(is_rect_covered(mine, [-10, -10, 2570, 1450]));
        // Even 1 px peeking out on any side must NOT count as occluded.
        assert!(!is_rect_covered(mine, [1, 0, 2560, 1440]));
        assert!(!is_rect_covered(mine, [0, 1, 2560, 1440]));
        assert!(!is_rect_covered(mine, [0, 0, 2559, 1440]));
        assert!(!is_rect_covered(mine, [0, 0, 2560, 1439]));
        // Side-by-side tiling or second monitor never occludes.
        assert!(!is_rect_covered([2560, 0, 5120, 1440], [0, 0, 2560, 1440]));
        assert!(!is_rect_covered([0, 0, 1280, 1440], [1280, 0, 2560, 1440]));
        // Empty or inverted rectangles never count.
        assert!(!is_rect_covered([0, 0, 0, 1440], [0, 0, 2560, 1440]));
        assert!(!is_rect_covered([100, 100, 50, 200], [0, 0, 2560, 1440]));
        assert!(!is_rect_covered(mine, [0, 0, 2560, 0]));
        assert!(!is_rect_covered(mine, [10, 10, 10, 10]));
    }

    #[test]
    fn occlusion_opacity_shell_classes_and_poll_state_rules() {
        const TRANSPARENT: u32 = 0x0000_0020;
        const LAYERED: u32 = 0x0008_0000;
        const LWA_COLORKEY: u32 = 0x1;
        const LWA_ALPHA: u32 = 0x2;

        // Ordinary non-layered window is opaque.
        assert!(is_window_strictly_opaque(0, TRANSPARENT, LAYERED, None, LWA_ALPHA));
        // WS_EX_TRANSPARENT is always non-opaque (e.g. click-through overlays).
        assert!(!is_window_strictly_opaque(TRANSPARENT, TRANSPARENT, LAYERED, None, LWA_ALPHA));
        assert!(!is_window_strictly_opaque(
            TRANSPARENT | LAYERED,
            TRANSPARENT,
            LAYERED,
            Some((255, LWA_ALPHA)),
            LWA_ALPHA
        ));
        // Layered window requires strictly `flags == LWA_ALPHA && alpha == 255`.
        assert!(is_window_strictly_opaque(
            LAYERED,
            TRANSPARENT,
            LAYERED,
            Some((255, LWA_ALPHA)),
            LWA_ALPHA
        ));
        assert!(!is_window_strictly_opaque(
            LAYERED,
            TRANSPARENT,
            LAYERED,
            Some((254, LWA_ALPHA)),
            LWA_ALPHA
        ));
        assert!(!is_window_strictly_opaque(
            LAYERED,
            TRANSPARENT,
            LAYERED,
            Some((255, LWA_COLORKEY)),
            LWA_ALPHA
        ));
        assert!(!is_window_strictly_opaque(
            LAYERED,
            TRANSPARENT,
            LAYERED,
            Some((255, LWA_ALPHA | LWA_COLORKEY)),
            LWA_ALPHA
        ));
        assert!(!is_window_strictly_opaque(
            LAYERED,
            TRANSPARENT,
            LAYERED,
            Some((255, 0)),
            LWA_ALPHA
        ));
        // UpdateLayeredWindow per-pixel alpha (`GetLayeredWindowAttributes` failed -> `None`) is non-opaque.
        assert!(!is_window_strictly_opaque(LAYERED, TRANSPARENT, LAYERED, None, LWA_ALPHA));

        // Ignored Windows desktop shell classes.
        assert!(is_ignored_shell_class("Progman"));
        assert!(is_ignored_shell_class("WorkerW"));
        assert!(is_ignored_shell_class("Shell_TrayWnd"));
        assert!(!is_ignored_shell_class("CoDWindowClass"));
        assert!(!is_ignored_shell_class(""));

        // Effective shown combines `SHOWN && !OCCLUDED`.
        assert!(effective_shown_for(true, false));
        assert!(!effective_shown_for(true, true));
        assert!(!effective_shown_for(false, false));
        assert!(!effective_shown_for(false, true));

        // Poll loop runs only for matching generation while shown and unfocused.
        assert!(should_continue_occlusion_poll(3, 3, true, true));
        assert!(!should_continue_occlusion_poll(2, 3, true, true));
        assert!(!should_continue_occlusion_poll(3, 3, false, true));
        assert!(!should_continue_occlusion_poll(3, 3, true, false));
    }

    #[test]
    fn the_overlay_taking_focus_keeps_the_main_window_in_the_background() {
        // No window of the client focused, or only the overlay over the game: the main window stays watched.
        assert!(main_in_background_for(true, None, 7));
        assert!(main_in_background_for(false, Some(7), 7));
        // The main window or a popout focused: the user can see the client.
        assert!(!main_in_background_for(false, Some(3), 7));
        assert!(!main_in_background_for(false, Some(7), 0));
    }
}

#[cfg(all(test, feature = "capture"))]
mod focus_tests {
    use gpui::{IntoElement, Render, TestAppContext, Window, div};

    struct Blank;

    impl Render for Blank {
        fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
            div()
        }
    }

    /// Unlocking the overlay hands it the keyboard while the game still covers the main window: the occlusion poll
    /// must go on (and keep the main window from drawing) instead of taking the overlay for the client in front.
    #[gpui::test]
    fn the_occlusion_poll_survives_the_overlay_taking_focus(cx: &mut TestAppContext) {
        let main = cx.add_window(|_, _| Blank);
        let overlay = cx.add_window(|_, _| Blank);
        super::set_overlay_window(Some(overlay.window_id().as_u64()));
        let watched = |cx: &mut TestAppContext| {
            cx.update(|cx| {
                super::should_continue_occlusion_poll(1, 1, true, super::main_in_background(cx))
            })
        };
        overlay
            .update(cx, |_, window, _| window.activate_window())
            .unwrap();
        cx.run_until_parked();
        assert!(watched(cx), "the overlay in front of the game");
        main.update(cx, |_, window, _| window.activate_window())
            .unwrap();
        cx.run_until_parked();
        assert!(!watched(cx), "the main window in front");
        super::set_overlay_window(None);
    }
}
