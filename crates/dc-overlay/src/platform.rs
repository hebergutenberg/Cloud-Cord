//! Windows: the out-of-process overlay window's styles and placement, the foreground watcher, and the desktop check.
//!
//! The official native module (`discord_desktop_overlay.node`) watches the foreground with `SetWinEventHook`
//! (`EVENT_SYSTEM_FOREGROUND`, `SWITCHEND`, `MINIMIZEEND`, `MOVESIZESTART`/`MOVESIZEEND`, `OBJECT_FOCUS`,
//! `OBJECT_DESTROY`) and with a 100 ms timer that reads `GetForegroundWindow` again and puts its window back on top;
//! it keeps its window over the game's client area with `SetWindowPos` (`MapWindowPoints` of `GetClientRect`) and
//! shows it with `SW_SHOWNOACTIVATE` or hides it with `SW_HIDE` (`OnVisibilityChanged`). Its Electron window
//! (`discord_desktop_core`, `outOfProcessOverlay`) is frameless (`frame: false`), transparent, always on top, out of
//! the taskbar (`skipTaskbar`, `type: "toolbar"`) and shown without activation. Here the same is done with a gpui
//! window:
//!
//! - No frame: gpui makes a pop-up an overlapped window with a caption and resize borders, which Windows 11 draws as
//!   a rounded, bordered rectangle with a shadow around the whole game. The style becomes `WS_POPUP` alone, and DWM
//!   is told not to round, border or shadow it.
//! - `WS_EX_TOOLWINDOW`: no taskbar button, not in Alt+Tab.
//! - `WS_EX_TOPMOST`, placed with `HWND_TOPMOST` and `SWP_NOACTIVATE`.
//! - `WS_EX_LAYERED | WS_EX_TRANSPARENT` while locked: clicks go through to the game. `WS_EX_NOACTIVATE` keeps it from
//!   taking the focus. Unlocked, both go and the window takes input.
//! - Capturable by default, as the official overlay is. `WDA_EXCLUDEFROMCAPTURE` (see [`exclude_from_capture`]) only
//!   while this account streams a window or a game (module 48345) or Streamer Mode hides Discord from captures
//!   (module 926935).
//!
//! Nothing here reads input or another process's memory: only window positions, styles and the owning process id.

use crate::decision::{Foreground, FullscreenType, Rect, Watch};
use std::ptr;
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{HWND, POINT, RECT};
use windows_sys::Win32::Graphics::Dwm::{
    DWMNCRP_DISABLED, DWMWA_BORDER_COLOR, DWMWA_CLOAKED, DWMWA_COLOR_NONE,
    DWMWA_NCRENDERING_POLICY, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND,
    DwmGetWindowAttribute, DwmSetWindowAttribute,
};
use windows_sys::Win32::Graphics::Gdi::{
    ClientToScreen, GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
    PtInRect, ScreenToClient,
};
use windows_sys::Win32::System::StationsAndDesktops::{
    GetThreadDesktop, GetUserObjectInformationW, UOI_NAME,
};
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows_sys::Win32::UI::Shell::{QUNS_RUNNING_D3D_FULL_SCREEN, SHQueryUserNotificationState};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    ALTTABINFO, EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_MINIMIZEEND, EVENT_SYSTEM_MINIMIZESTART,
    EVENT_SYSTEM_MOVESIZEEND, EVENT_SYSTEM_MOVESIZESTART, EVENT_SYSTEM_SWITCHEND, GA_ROOT,
    GW_HWNDPREV, GWL_EXSTYLE, GWL_STYLE, GetAltTabInfoW, GetAncestor, GetClientRect, GetCursorPos,
    GetForegroundWindow, GetLayeredWindowAttributes, GetMessageW, GetWindow,
    GetWindowDisplayAffinity, GetWindowLongPtrW,
    GetWindowRect, GetWindowThreadProcessId, HWND_TOPMOST, IsIconic, IsWindow, IsWindowVisible,
    IsZoomed, KillTimer, LWA_ALPHA, MSG, PostThreadMessageW, RealGetWindowClassW, SW_HIDE,
    SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW,
    SetForegroundWindow, SetLayeredWindowAttributes, SetTimer, SetWindowDisplayAffinity,
    SetWindowLongPtrW, SetWindowPos, ShowWindow, WDA_EXCLUDEFROMCAPTURE, WDA_NONE,
    WINEVENT_OUTOFCONTEXT, WM_QUIT, WM_TIMER, WS_BORDER, WS_CAPTION, WS_DLGFRAME, WS_EX_LAYERED,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_MAXIMIZEBOX,
    WS_MINIMIZEBOX, WS_POPUP, WS_SYSMENU, WS_THICKFRAME,
};

/// The name of the desktop this thread draws on (`Default` for the user's own).
pub fn desktop_name() -> Option<String> {
    // SAFETY: the desktop handle of this thread is not owned and not closed.
    let desktop = unsafe { GetThreadDesktop(GetCurrentThreadId()) };
    if desktop.is_null() {
        return None;
    }
    let mut buffer = [0u16; 256];
    let mut needed = 0u32;
    // SAFETY: the buffer is 512 bytes as stated; `needed` is a valid out pointer.
    let ok = unsafe {
        GetUserObjectInformationW(
            desktop,
            UOI_NAME,
            buffer.as_mut_ptr().cast(),
            (buffer.len() * 2) as u32,
            &mut needed,
        )
    };
    if ok == 0 {
        return None;
    }
    let length = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
    Some(String::from_utf16_lossy(&buffer[..length]))
}

fn hwnd(value: isize) -> HWND {
    value as HWND
}

/// How a window is shown. Exclusive fullscreen is what the shell reports as a running Direct3D fullscreen
/// application; a window that covers its whole monitor is borderless fullscreen.
fn fullscreen_type(window: HWND) -> FullscreenType {
    // SAFETY: plain queries on a window handle; a stale handle only makes them fail.
    unsafe {
        if IsIconic(window) != 0 {
            return FullscreenType::Minimized;
        }
        let mut state = 0;
        if SHQueryUserNotificationState(&mut state) == 0
            && state == QUNS_RUNNING_D3D_FULL_SCREEN
            && GetForegroundWindow() == window
        {
            return FullscreenType::Fullscreen;
        }
        if IsZoomed(window) != 0 {
            return FullscreenType::Maximized;
        }
        let mut rect = RECT::default();
        if GetWindowRect(window, &mut rect) == 0 {
            return FullscreenType::Unknown;
        }
        let monitor = MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            rcMonitor: RECT::default(),
            rcWork: RECT::default(),
            dwFlags: 0,
        };
        if !monitor.is_null() && GetMonitorInfoW(monitor, &mut info) != 0 {
            let screen = info.rcMonitor;
            if rect.left <= screen.left
                && rect.top <= screen.top
                && rect.right >= screen.right
                && rect.bottom >= screen.bottom
            {
                return FullscreenType::BorderlessFullscreen;
            }
        }
        FullscreenType::Windowed
    }
}

/// The client area of a window on screen.
fn client_rect(window: HWND) -> Option<Rect> {
    let mut rect = RECT::default();
    let mut origin = POINT { x: 0, y: 0 };
    // SAFETY: plain queries with valid out pointers.
    unsafe {
        if GetClientRect(window, &mut rect) == 0 || ClientToScreen(window, &mut origin) == 0 {
            return None;
        }
    }
    Some(Rect {
        x: origin.x,
        y: origin.y,
        width: rect.right - rect.left,
        height: rect.bottom - rect.top,
    })
}

/// The foreground window now.
pub fn foreground() -> Option<Foreground> {
    // SAFETY: plain query.
    let window = unsafe { GetForegroundWindow() };
    describe(window)
}

fn describe(window: HWND) -> Option<Foreground> {
    if window.is_null() {
        return None;
    }
    let mut pid = 0u32;
    // SAFETY: `pid` is a valid out pointer.
    unsafe { GetWindowThreadProcessId(window, &mut pid) };
    if pid == 0 {
        return None;
    }
    // SAFETY: plain query; a stale handle gives null.
    let root = unsafe { GetAncestor(window, GA_ROOT) };
    Some(Foreground {
        hwnd: window as isize,
        pid,
        client: client_rect(window).unwrap_or_default(),
        fullscreen: fullscreen_type(window),
        kind: crate::decision::window_kind(&class_name(window), alt_tab(window)),
        root: if root.is_null() {
            window as isize
        } else {
            root as isize
        },
    })
}

/// The window's class name (`RealGetWindowClassW`), empty when it cannot be read.
fn class_name(window: HWND) -> String {
    let mut buffer = [0u16; 256];
    // SAFETY: the buffer holds as many characters as stated.
    let length = unsafe { RealGetWindowClassW(window, buffer.as_mut_ptr(), buffer.len() as u32) };
    String::from_utf16_lossy(&buffer[..(length as usize).min(buffer.len())])
}

/// `GetAltTabInfoW` answers only for the Alt+Tab switcher's own window.
fn alt_tab(window: HWND) -> bool {
    let mut info = ALTTABINFO {
        cbSize: std::mem::size_of::<ALTTABINFO>() as u32,
        cItems: 0,
        cColumns: 0,
        cRows: 0,
        iColFocus: 0,
        iRowFocus: 0,
        cxItem: 0,
        cyItem: 0,
        ptStart: POINT { x: 0, y: 0 },
    };
    // SAFETY: `info` is a valid ALTTABINFO with its size set; no text is asked for.
    unsafe { GetAltTabInfoW(window, -1, &mut info, ptr::null_mut(), 0) != 0 }
}

/// Whether another application's ordinary window lies over the middle of `target`'s client area: a window above it
/// in the z-order, of another process, visible, not cloaked or minimised, neither topmost (the taskbar, other
/// overlays, this one) nor click-through, whose rectangle holds that point. The official module probes the same
/// point (`ChildWindowFromPointEx` at the middle of the game's window) to see whether its own window is shown there.
pub fn covered(target: isize) -> bool {
    let target = hwnd(target);
    let Some(rect) = client_rect(target) else {
        return false;
    };
    let middle = POINT {
        x: rect.x + rect.width / 2,
        y: rect.y + rect.height / 2,
    };
    let mut pid = 0u32;
    // SAFETY: `pid` is a valid out pointer.
    unsafe { GetWindowThreadProcessId(target, &mut pid) };
    // SAFETY: plain query.
    let mut window = unsafe { GetWindow(target, GW_HWNDPREV) };
    for _ in 0..1024 {
        if window.is_null() {
            return false;
        }
        if covers(window, pid, middle) {
            return true;
        }
        // SAFETY: as above.
        window = unsafe { GetWindow(window, GW_HWNDPREV) };
    }
    false
}

/// Whether a `WS_EX_LAYERED` window's attributes mark it fully transparent (`LWA_ALPHA` with `alpha == 0`).
fn is_fully_transparent_layered(extended: u32, attrs: Option<(u8, u32)>) -> bool {
    extended & WS_EX_LAYERED != 0 && matches!(attrs, Some((0, flags)) if flags & LWA_ALPHA != 0)
}

fn covers(window: HWND, game_pid: u32, point: POINT) -> bool {
    // SAFETY: plain queries with valid out pointers; a stale handle only makes them fail.
    unsafe {
        if IsWindowVisible(window) == 0 || IsIconic(window) != 0 {
            return false;
        }
        let extended = GetWindowLongPtrW(window, GWL_EXSTYLE) as u32;
        if extended & (WS_EX_TOPMOST | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW) != 0 {
            return false;
        }
        if extended & WS_EX_LAYERED != 0 {
            let mut alpha = 255u8;
            let mut flags = 0u32;
            let attrs = (GetLayeredWindowAttributes(window, ptr::null_mut(), &mut alpha, &mut flags)
                != 0)
                .then_some((alpha, flags));
            if is_fully_transparent_layered(extended, attrs) {
                return false;
            }
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(window, &mut pid);
        if pid == game_pid {
            return false;
        }
        let mut cloaked = 0u32;
        if DwmGetWindowAttribute(
            window,
            DWMWA_CLOAKED as u32,
            (&mut cloaked as *mut u32).cast(),
            4,
        ) == 0
            && cloaked != 0
        {
            return false;
        }
        let mut rect = RECT::default();
        GetWindowRect(window, &mut rect) != 0 && PtInRect(&rect, point) != 0
    }
}

/// Consecutive identical non-fullscreen samples and sustained elapsed time required before leaving
/// `FullscreenType::Fullscreen` on the same window (suppresses transient DX12 `SHQueryUserNotificationState` flaps).
const FULLSCREEN_EXIT_SAMPLES: u8 = 3;
const FULLSCREEN_EXIT_DEBOUNCE: Duration = Duration::from_millis(300);
/// Consecutive identical `Fullscreen` samples and elapsed time required before entering `Fullscreen` on the same
/// already-tracked window (ignores single-sample `QUNS_RUNNING_D3D_FULL_SCREEN` spikes without delaying window launch).
const FULLSCREEN_ENTER_SAMPLES: u8 = 2;
const FULLSCREEN_ENTER_DEBOUNCE: Duration = Duration::from_millis(100);

#[derive(Clone, Copy, Debug)]
struct PendingFullscreen {
    state: FullscreenType,
    samples: u8,
    since: Instant,
}

#[derive(Default, Debug)]
struct FullscreenHysteresis {
    hwnd: Option<isize>,
    stable: Option<FullscreenType>,
    pending: Option<PendingFullscreen>,
}

impl FullscreenHysteresis {
    /// Stabilizes `front.fullscreen` for repeated readings of the same `hwnd`. Window changes (Alt+Tab, launch,
    /// loss of focus) and `FullscreenType::Minimized` apply immediately with zero lag.
    fn stabilize(&mut self, front: Option<Foreground>, at: Instant) -> Option<Foreground> {
        let mut front = match front {
            Some(front) => front,
            None => {
                self.hwnd = None;
                self.stable = None;
                self.pending = None;
                return None;
            }
        };
        if self.hwnd != Some(front.hwnd) || front.fullscreen == FullscreenType::Minimized {
            self.hwnd = Some(front.hwnd);
            self.stable = Some(front.fullscreen);
            self.pending = None;
            return Some(front);
        }
        let stable = match self.stable {
            Some(stable) => stable,
            None => {
                self.stable = Some(front.fullscreen);
                self.pending = None;
                return Some(front);
            }
        };
        if front.fullscreen == stable {
            self.pending = None;
            return Some(front);
        }
        let (min_samples, min_duration) = if stable == FullscreenType::Fullscreen {
            (FULLSCREEN_EXIT_SAMPLES, FULLSCREEN_EXIT_DEBOUNCE)
        } else if front.fullscreen == FullscreenType::Fullscreen {
            (FULLSCREEN_ENTER_SAMPLES, FULLSCREEN_ENTER_DEBOUNCE)
        } else {
            self.stable = Some(front.fullscreen);
            self.pending = None;
            return Some(front);
        };
        let pending = match self.pending {
            Some(prev) if prev.state == front.fullscreen => PendingFullscreen {
                state: prev.state,
                samples: prev.samples.saturating_add(1),
                since: prev.since,
            },
            _ => PendingFullscreen {
                state: front.fullscreen,
                samples: 1,
                since: at,
            },
        };
        if pending.samples >= min_samples && at.saturating_duration_since(pending.since) >= min_duration
        {
            self.stable = Some(front.fullscreen);
            self.pending = None;
        } else {
            self.pending = Some(pending);
            front.fullscreen = stable;
        }
        Some(front)
    }
}

type Callback = dyn Fn(Watch) + Send + Sync;

struct SharedState {
    last: Option<Foreground>,
    hysteresis: FullscreenHysteresis,
}

struct Shared {
    on_change: Box<Callback>,
    state: std::sync::Mutex<SharedState>,
}

impl Shared {
    fn report(&self) {
        let raw = foreground();
        let at = Instant::now();
        let next = match self.state.lock() {
            Ok(mut state) => {
                let stabilized = state.hysteresis.stabilize(raw, at);
                if state.last != stabilized {
                    state.last = stabilized;
                    Some(stabilized)
                } else {
                    None
                }
            }
            Err(_) => None,
        };
        if let Some(now) = next {
            (self.on_change)(Watch::Front(now));
        }
    }
}

thread_local! {
    static ACTIVE: std::cell::RefCell<Option<Arc<Shared>>> = const { std::cell::RefCell::new(None) };
}

unsafe extern "system" fn event_proc(
    _hook: HWINEVENTHOOK,
    event: u32,
    window: HWND,
    _object: i32,
    _child: i32,
    _thread: u32,
    _time: u32,
) {
    let shared = ACTIVE.with(|active| active.borrow().clone());
    let Some(shared) = shared else {
        return;
    };
    if matches!(event, EVENT_SYSTEM_MOVESIZESTART | EVENT_SYSTEM_MOVESIZEEND) && !window.is_null() {
        let mut pid = 0u32;
        // SAFETY: `pid` is a valid out pointer.
        unsafe { GetWindowThreadProcessId(window, &mut pid) };
        if pid != 0 {
            (shared.on_change)(Watch::MoveSize {
                pid,
                start: event == EVENT_SYSTEM_MOVESIZESTART,
            });
        }
    }
    shared.report();
}

/// The running watcher. Dropping it removes the hooks.
pub struct Watcher {
    thread_id: u32,
    thread: Option<JoinHandle<()>>,
}

/// How often the foreground is read again whatever the hooks said (the native module's timer, `SetTimer(.., 100)`).
pub const POLL_MS: u32 = 100;

/// Starts watching the foreground window on a thread of its own: `on_change` gets the new foreground (or none) each
/// time it or its state or bounds change, and once at the start; and the start and end of every move or resize.
///
/// The hooks are the low-rate system events the native module hooks (foreground, the end of Alt+Tab, minimize, move
/// and resize), and every [`POLL_MS`] the foreground is read again, so a missed or late event never leaves the overlay
/// over a window that is not the game. `EVENT_OBJECT_FOCUS` and `EVENT_OBJECT_DESTROY` are left to the poll and to
/// the overlay's own check that the game's window still exists: both fire for every control of every application.
pub fn watch(on_change: impl Fn(Watch) + Send + Sync + 'static) -> Result<Watcher, &'static str> {
    let shared = Arc::new(Shared {
        on_change: Box::new(on_change),
        state: std::sync::Mutex::new(SharedState {
            last: None,
            hysteresis: FullscreenHysteresis::default(),
        }),
    });
    let (ready, installed) = std::sync::mpsc::channel::<Result<u32, &'static str>>();
    let thread = std::thread::Builder::new()
        .name("dc-overlay-focus".into())
        .spawn(move || {
            ACTIVE.with(|active| *active.borrow_mut() = Some(shared.clone()));
            run(&ready, &shared);
        })
        .map_err(|_| "Could not start the foreground watcher thread")?;
    match installed.recv() {
        Ok(Ok(thread_id)) => Ok(Watcher {
            thread_id,
            thread: Some(thread),
        }),
        other => {
            let _ = thread.join();
            Err(other
                .unwrap_or(Err("The foreground watcher thread ended"))
                .unwrap_err())
        }
    }
}

fn run(ready: &std::sync::mpsc::Sender<Result<u32, &'static str>>, shared: &Shared) {
    let hook = |from: u32, to: u32| {
        // SAFETY: an out-of-context hook with a procedure that lives as long as the process.
        unsafe {
            SetWinEventHook(
                from,
                to,
                ptr::null_mut(),
                Some(event_proc),
                0,
                0,
                WINEVENT_OUTOFCONTEXT,
            )
        }
    };
    let hooks = [
        hook(EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND),
        hook(EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MINIMIZEEND),
        hook(EVENT_SYSTEM_MOVESIZESTART, EVENT_SYSTEM_MOVESIZEEND),
        hook(EVENT_SYSTEM_SWITCHEND, EVENT_SYSTEM_SWITCHEND),
    ];
    if hooks[0].is_null() {
        unhook(&hooks);
        let _ = ready.send(Err("Windows refused the foreground hook"));
        return;
    }
    // SAFETY: plain call.
    let _ = ready.send(Ok(unsafe { GetCurrentThreadId() }));
    shared.report();
    let mut message: MSG = MSG {
        hwnd: ptr::null_mut(),
        message: 0,
        wParam: 0,
        lParam: 0,
        time: 0,
        pt: POINT { x: 0, y: 0 },
    };
    // SAFETY: a thread timer: its WM_TIMER comes to this thread's queue with no window.
    let timer = unsafe { SetTimer(ptr::null_mut(), 0, POLL_MS, None) };
    // SAFETY: `message` is a valid MSG; 0 is WM_QUIT, -1 an error.
    while unsafe { GetMessageW(&mut message, ptr::null_mut(), 0, 0) } > 0 {
        if message.message == WM_TIMER {
            shared.report();
        }
    }
    if timer != 0 {
        // SAFETY: the timer this thread set.
        unsafe { KillTimer(ptr::null_mut(), timer) };
    }
    unhook(&hooks);
}

fn unhook(hooks: &[HWINEVENTHOOK]) {
    for hook in hooks.iter().filter(|hook| !hook.is_null()) {
        // SAFETY: a hook this thread installed.
        unsafe { UnhookWinEvent(*hook) };
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        if let Some(thread) = self.thread.take() {
            // SAFETY: posts WM_QUIT to the watcher's queue.
            unsafe { PostThreadMessageW(self.thread_id, WM_QUIT, 0, 0) };
            let _ = thread.join();
        }
    }
}

/// The extended styles of the overlay window for a lock state.
pub fn overlay_styles(current: isize, locked: bool) -> isize {
    let always = (WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_LAYERED) as isize;
    let locked_only = (WS_EX_TRANSPARENT | WS_EX_NOACTIVATE) as isize;
    let base = (current | always) & !locked_only;
    if locked { base | locked_only } else { base }
}

/// The window style of the overlay: a pop-up with no caption, border or resize frame (`frame: false`).
pub fn frameless_style(current: isize) -> isize {
    let frame = (WS_CAPTION
        | WS_BORDER
        | WS_DLGFRAME
        | WS_THICKFRAME
        | WS_SYSMENU
        | WS_MINIMIZEBOX
        | WS_MAXIMIZEBOX) as isize;
    (current & !frame) | WS_POPUP as isize
}

/// Takes the frame off the window and tells DWM not to round its corners, draw its border or cast its shadow.
fn frameless(window: HWND) {
    // SAFETY: style and attribute changes on a window this process created; each value is the 4 bytes DWM expects.
    unsafe {
        let current = GetWindowLongPtrW(window, GWL_STYLE);
        let wanted = frameless_style(current);
        if wanted != current {
            SetWindowLongPtrW(window, GWL_STYLE, wanted);
            SetWindowPos(
                window,
                ptr::null_mut(),
                0,
                0,
                0,
                0,
                SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
        let corner = DWMWCP_DONOTROUND;
        DwmSetWindowAttribute(
            window,
            DWMWA_WINDOW_CORNER_PREFERENCE as u32,
            (&corner as *const i32).cast(),
            4,
        );
        let border = DWMWA_COLOR_NONE;
        DwmSetWindowAttribute(
            window,
            DWMWA_BORDER_COLOR as u32,
            (&border as *const u32).cast(),
            4,
        );
        let policy = DWMNCRP_DISABLED;
        DwmSetWindowAttribute(
            window,
            DWMWA_NCRENDERING_POLICY as u32,
            (&policy as *const i32).cast(),
            4,
        );
    }
}

/// Gives the window the overlay's styles for the lock state (no frame, see [`frameless_style`]). Capture is left to
/// [`exclude_from_capture`].
pub fn style(window: isize, locked: bool) {
    let window = hwnd(window);
    frameless(window);
    // SAFETY: style changes on a window this process created.
    unsafe {
        let current = GetWindowLongPtrW(window, GWL_EXSTYLE);
        SetWindowLongPtrW(window, GWL_EXSTYLE, overlay_styles(current, locked));
        // A layered window needs its attributes once: fully opaque, the picture's own alpha does the rest.
        SetLayeredWindowAttributes(window, 0, 255, LWA_ALPHA);
    }
}

/// `setWindowContentProtection`: `WDA_EXCLUDEFROMCAPTURE` leaves the window out of screenshots and screen captures,
/// `WDA_NONE` lets them see it. Returns whether Windows took the change.
pub fn exclude_from_capture(window: isize, on: bool) -> bool {
    let affinity = if on { WDA_EXCLUDEFROMCAPTURE } else { WDA_NONE };
    // SAFETY: an affinity change on a window this process created; a stale handle only fails.
    unsafe { SetWindowDisplayAffinity(hwnd(window), affinity) != 0 }
}

/// The window's display affinity now (`WDA_NONE` is 0), `None` when it cannot be read.
pub fn capture_affinity(window: isize) -> Option<u32> {
    let mut affinity = 0u32;
    // SAFETY: reads into a local.
    (unsafe { GetWindowDisplayAffinity(hwnd(window), &mut affinity) } != 0).then_some(affinity)
}

/// The window rectangle whose client area is `client`, for a window whose frame adds `frame` (left, top, right,
/// bottom) around its client area.
pub fn outer_rect(client: Rect, frame: (i32, i32, i32, i32)) -> Rect {
    Rect {
        x: client.x - frame.0,
        y: client.y - frame.1,
        width: client.width + frame.0 + frame.2,
        height: client.height + frame.1 + frame.3,
    }
}

/// What the window's frame adds around its client area now: nothing once [`style`] took the frame off.
pub fn frame_of_window(window: isize) -> (i32, i32, i32, i32) {
    frame_of(hwnd(window))
}

fn frame_of(window: HWND) -> (i32, i32, i32, i32) {
    let mut outer = RECT::default();
    let mut inner = RECT::default();
    let mut origin = POINT { x: 0, y: 0 };
    // SAFETY: plain queries with valid out pointers.
    unsafe {
        if GetWindowRect(window, &mut outer) == 0
            || GetClientRect(window, &mut inner) == 0
            || ClientToScreen(window, &mut origin) == 0
        {
            return (0, 0, 0, 0);
        }
    }
    let left = origin.x - outer.left;
    let top = origin.y - outer.top;
    (
        left,
        top,
        outer.right - outer.left - left - inner.right,
        outer.bottom - outer.top - top - inner.bottom,
    )
}

/// Shows the window with its client area over `rect` (the game's client area), above every other, without
/// activating it.
pub fn place(window: isize, rect: Rect) {
    let window = hwnd(window);
    let outer = outer_rect(rect, frame_of(window));
    // SAFETY: placement of a window this process created.
    unsafe {
        SetWindowPos(
            window,
            HWND_TOPMOST,
            outer.x,
            outer.y,
            outer.width,
            outer.height,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
    }
}

/// [`place`], then the window's client area read back: Windows may move or resize it on the way (a monitor of
/// another DPI sends `WM_DPICHANGED`, and gpui then takes the suggested rectangle), so it is placed again, at most
/// three times. Returns whether the client area covers `rect`.
pub fn place_checked(window: isize, rect: Rect) -> bool {
    for _ in 0..3 {
        place(window, rect);
        if client_rect(hwnd(window)) == Some(rect) {
            return true;
        }
    }
    client_rect(hwnd(window)) == Some(rect)
}

/// The client area of a window on screen, in device pixels.
pub fn client_rect_of(window: isize) -> Option<Rect> {
    client_rect(hwnd(window))
}

/// The window still exists (a game that quit leaves a stale handle).
pub fn window_alive(window: isize) -> bool {
    // SAFETY: plain query; any value is a valid argument.
    window != 0 && unsafe { IsWindow(hwnd(window)) } != 0
}

/// Puts the window back on top of every other (the native module does it on each tick of its timer).
pub fn raise(window: isize) {
    // SAFETY: placement of a window this process created; only its z-order changes.
    unsafe {
        SetWindowPos(
            hwnd(window),
            HWND_TOPMOST,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
    }
}

pub fn hide(window: isize) {
    // SAFETY: as above.
    unsafe { ShowWindow(hwnd(window), SW_HIDE) };
}

/// The clickable regions of a locked overlay. `WS_EX_TRANSPARENT` is all or nothing, and `HTTRANSPARENT` from
/// `WM_NCHITTEST` only passes a click to windows of the same thread (never to the game), while a window region would
/// also clip what is drawn outside it. So the cursor is followed instead: over a zone the window takes the click
/// (still without being activated), anywhere else it is click-through. `cursor` is the cursor in the window's client
/// area with the area's size, both in device pixels.
pub fn cursor(window: isize) -> Option<((f32, f32), (f32, f32))> {
    let window = hwnd(window);
    let mut point = POINT { x: 0, y: 0 };
    let mut rect = RECT::default();
    // SAFETY: plain queries with valid out pointers; a stale handle only makes them fail.
    unsafe {
        if GetCursorPos(&mut point) == 0
            || ScreenToClient(window, &mut point) == 0
            || GetClientRect(window, &mut rect) == 0
        {
            return None;
        }
    }
    Some((
        (point.x as f32, point.y as f32),
        (
            (rect.right - rect.left) as f32,
            (rect.bottom - rect.top) as f32,
        ),
    ))
}

/// The extended styles for a locked window that takes clicks now (`through` false) or lets them through.
pub fn click_through_styles(current: isize, through: bool) -> isize {
    let transparent = WS_EX_TRANSPARENT as isize;
    if through {
        current | transparent
    } else {
        current & !transparent
    }
}

/// Turns click-through on or off for a locked window; it is never activated either way (`WS_EX_NOACTIVATE` stays).
pub fn set_click_through(window: isize, through: bool) {
    let window = hwnd(window);
    // SAFETY: a style change on a window this process created.
    unsafe {
        let current = GetWindowLongPtrW(window, GWL_EXSTYLE);
        let wanted = click_through_styles(current, through);
        if wanted != current {
            SetWindowLongPtrW(window, GWL_EXSTYLE, wanted);
        }
    }
}

/// Hands the keyboard to a window: the overlay when it unlocks, the game when it locks again.
pub fn focus(window: isize) {
    // SAFETY: plain call; Windows may refuse, which leaves the focus where it is.
    unsafe { SetForegroundWindow(hwnd(window)) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locked_is_click_through_and_never_activates() {
        let locked = overlay_styles(0, true);
        for flag in [
            WS_EX_TOOLWINDOW,
            WS_EX_TOPMOST,
            WS_EX_LAYERED,
            WS_EX_TRANSPARENT,
            WS_EX_NOACTIVATE,
        ] {
            assert_ne!(locked & flag as isize, 0);
        }
        let unlocked = overlay_styles(locked, false);
        assert_eq!(unlocked & WS_EX_TRANSPARENT as isize, 0);
        assert_eq!(unlocked & WS_EX_NOACTIVATE as isize, 0);
        assert_ne!(unlocked & WS_EX_TOOLWINDOW as isize, 0);
        // Other styles of the window stay.
        assert_ne!(overlay_styles(0x0200_0000, true) & 0x0200_0000, 0);
    }

    #[test]
    fn a_zone_under_the_cursor_takes_the_click_without_activating() {
        let locked = overlay_styles(0, true);
        let taking = click_through_styles(locked, false);
        assert_eq!(taking & WS_EX_TRANSPARENT as isize, 0);
        assert_ne!(taking & WS_EX_NOACTIVATE as isize, 0);
        assert_eq!(click_through_styles(taking, true), locked);
    }

    #[test]
    fn the_client_area_covers_the_games() {
        let game = Rect {
            x: 100,
            y: 50,
            width: 1280,
            height: 720,
        };
        assert_eq!(outer_rect(game, (0, 0, 0, 0)), game);
        assert_eq!(
            outer_rect(game, (8, 0, 8, 8)),
            Rect {
                x: 92,
                y: 50,
                width: 1296,
                height: 728
            }
        );
    }

    #[test]
    fn a_stale_or_empty_handle_is_not_alive() {
        assert!(!window_alive(0));
        assert!(!window_alive(0x7fff_fff0));
        assert_eq!(client_rect_of(0x7fff_fff0), None);
    }

    #[test]
    fn the_overlay_window_has_no_frame() {
        let overlapped = (WS_CAPTION | WS_THICKFRAME | WS_SYSMENU | WS_MAXIMIZEBOX) as isize;
        let popup = frameless_style(overlapped | 0x0400_0000);
        assert_eq!(
            popup & (WS_CAPTION | WS_THICKFRAME | WS_SYSMENU | WS_BORDER) as isize,
            0
        );
        assert_ne!(popup & WS_POPUP as isize, 0);
        // `WS_CLIPSIBLINGS` stays.
        assert_ne!(popup & 0x0400_0000, 0);
    }

    #[test]
    fn a_stale_window_is_not_covered_and_has_no_class() {
        assert!(!covered(0x7fff_fff0));
        assert_eq!(class_name(hwnd(0x7fff_fff0)), "");
        assert!(!alt_tab(hwnd(0x7fff_fff0)));
        assert_eq!(describe(ptr::null_mut()), None);
        assert!(!exclude_from_capture(0x7fff_fff0, true));
        assert_eq!(capture_affinity(0x7fff_fff0), None);
    }

    #[test]
    fn the_desktop_has_a_name() {
        assert!(desktop_name().is_some_and(|name| !name.is_empty()));
    }

    #[test]
    fn fully_transparent_layered_windows_do_not_cover() {
        assert!(is_fully_transparent_layered(WS_EX_LAYERED, Some((0, LWA_ALPHA))));
        assert!(!is_fully_transparent_layered(WS_EX_LAYERED, Some((1, LWA_ALPHA))));
        assert!(!is_fully_transparent_layered(WS_EX_LAYERED, Some((255, LWA_ALPHA))));
        assert!(!is_fully_transparent_layered(WS_EX_LAYERED, Some((0, 0))));
        assert!(!is_fully_transparent_layered(WS_EX_LAYERED, None));
        assert!(!is_fully_transparent_layered(0, Some((0, LWA_ALPHA))));
    }

    #[test]
    fn fullscreen_hysteresis_filters_dx12_flaps_without_delaying_focus_changes() {
        let sample = |hwnd: isize, fullscreen: FullscreenType| Foreground {
            hwnd,
            pid: 42,
            client: Rect {
                x: 0,
                y: 0,
                width: 1920,
                height: 1080,
            },
            fullscreen,
            kind: crate::decision::WindowKind::Normal,
            root: hwnd,
        };
        let t0 = Instant::now();
        let mut h = FullscreenHysteresis::default();

        // Initial launch commits immediately.
        assert_eq!(
            h.stabilize(Some(sample(1, FullscreenType::Fullscreen)), t0)
                .unwrap()
                .fullscreen,
            FullscreenType::Fullscreen
        );

        // Rapid alternating DX12 flaps (36 cycles at 100 ms) produce zero false exits.
        for i in 1..=36u64 {
            let raw = if i % 2 == 1 {
                FullscreenType::BorderlessFullscreen
            } else {
                FullscreenType::Fullscreen
            };
            let out = h
                .stabilize(Some(sample(1, raw)), t0 + Duration::from_millis(i * 100))
                .unwrap()
                .fullscreen;
            assert_eq!(out, FullscreenType::Fullscreen, "flap {i}");
        }

        // Rapid WinEvent burst (< 300 ms) does not prematurely leave Fullscreen.
        let base = t0 + Duration::from_millis(4_000);
        for ms in [0u64, 5, 10, 15, 100, 200] {
            let out = h
                .stabilize(
                    Some(sample(1, FullscreenType::BorderlessFullscreen)),
                    base + Duration::from_millis(ms),
                )
                .unwrap()
                .fullscreen;
            assert_eq!(out, FullscreenType::Fullscreen, "burst at {ms}ms");
        }
        // Sustained exit at 300 ms commits cleanly.
        assert_eq!(
            h.stabilize(
                Some(sample(1, FullscreenType::BorderlessFullscreen)),
                base + Duration::from_millis(300),
            )
            .unwrap()
            .fullscreen,
            FullscreenType::BorderlessFullscreen
        );

        // Single spurious spike into Fullscreen is ignored; sustained re-entry commits after 100 ms.
        let t_enter = base + Duration::from_millis(500);
        assert_eq!(
            h.stabilize(Some(sample(1, FullscreenType::Fullscreen)), t_enter)
                .unwrap()
                .fullscreen,
            FullscreenType::BorderlessFullscreen
        );
        assert_eq!(
            h.stabilize(
                Some(sample(1, FullscreenType::BorderlessFullscreen)),
                t_enter + Duration::from_millis(50),
            )
            .unwrap()
            .fullscreen,
            FullscreenType::BorderlessFullscreen
        );
        let t_real = base + Duration::from_millis(700);
        assert_eq!(
            h.stabilize(Some(sample(1, FullscreenType::Fullscreen)), t_real)
                .unwrap()
                .fullscreen,
            FullscreenType::BorderlessFullscreen
        );
        assert_eq!(
            h.stabilize(
                Some(sample(1, FullscreenType::Fullscreen)),
                t_real + Duration::from_millis(100),
            )
            .unwrap()
            .fullscreen,
            FullscreenType::Fullscreen
        );

        // Minimizing and Alt+Tab (different hwnd) commit immediately with zero lag.
        assert_eq!(
            h.stabilize(
                Some(sample(1, FullscreenType::Minimized)),
                t_real + Duration::from_millis(110),
            )
            .unwrap()
            .fullscreen,
            FullscreenType::Minimized
        );
        assert_eq!(
            h.stabilize(
                Some(sample(2, FullscreenType::Windowed)),
                t_real + Duration::from_millis(120),
            )
            .unwrap()
            .fullscreen,
            FullscreenType::Windowed
        );
        assert_eq!(h.stabilize(None, t_real + Duration::from_millis(130)), None);
    }
}
