//! The low-level keyboard and mouse hooks (`WH_KEYBOARD_LL`, `WH_MOUSE_LL`), shared by every keybind in the process.
//!
//! Windows calls a low-level hook synchronously, on the thread that installed it, for every event of its kind, and the
//! event waits until the callback returns. A mouse hook is therefore called for every mouse move of the whole desktop,
//! so what it does has to be constant and tiny, and its thread has to be scheduled at once even when the machine is
//! busy. The design follows from that:
//!
//! * One hook thread serves all keybinds (push to talk, the clip key, the keybind list). It installs one keyboard hook,
//!   and one mouse hook only while some keybind has a mouse button in it.
//! * The callbacks only classify the event and put it in a fixed ring of atomics ([`Ring`]); no lock, no allocation,
//!   no call into the keybind code. A mouse move returns through `CallNextHookEx` without being looked at.
//! * The hook thread runs at the highest priority and out of power throttling, which is safe because it never does
//!   more than that.
//! * A second thread takes the events off the ring, feeds each keybind's [`Matcher`] and calls its `on_change`.
//!
//! The hooks only read, with one opt-in exception: a keybind that is a lone middle, X1 or X2 button can ask to be
//! hidden from other apps (see [`Swallow`]). Every other event is passed on with `CallNextHookEx`. What the matchers
//! keep is which keybind keys are down; no key, code or text is logged or stored.

use crate::matcher::{MOUSE_BUTTON, Matcher, Part};
use std::cell::RefCell;
use std::ptr;
use std::sync::atomic::{
    AtomicBool, AtomicIsize, AtomicU16, AtomicU32, AtomicU64, AtomicUsize, Ordering,
};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::{
    CreateEventW, GetCurrentThread, GetCurrentThreadId, INFINITE, SetEvent, SetThreadInformation,
    SetThreadPriority, THREAD_POWER_THROTTLING_CURRENT_VERSION,
    THREAD_POWER_THROTTLING_EXECUTION_SPEED, THREAD_POWER_THROTTLING_STATE,
    THREAD_PRIORITY_HIGHEST, THREAD_PRIORITY_TIME_CRITICAL, ThreadPowerThrottling,
    WaitForSingleObject,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetKeyState, MAPVK_VSC_TO_VK_EX, MapVirtualKeyW,
};
use windows_sys::Win32::UI::Input::{
    GetRawInputData, HRAWINPUT, RAWINPUT, RAWINPUTDEVICE, RAWINPUTHEADER, RID_INPUT,
    RIDEV_INPUTSINK, RIDEV_REMOVE, RIM_TYPEKEYBOARD, RIM_TYPEMOUSE, RegisterRawInputDevices,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    GetMessageTime, GetMessageW, HC_ACTION, HHOOK, HWND_MESSAGE, KBDLLHOOKSTRUCT, LLKHF_INJECTED,
    LLKHF_LOWER_IL_INJECTED, LLMHF_INJECTED, LLMHF_LOWER_IL_INJECTED, MSG, MSLLHOOKSTRUCT,
    PM_NOREMOVE, PeekMessageW, PostThreadMessageW, RI_KEY_BREAK, RI_KEY_E0, RI_KEY_E1,
    RI_MOUSE_BUTTON_4_DOWN, RI_MOUSE_BUTTON_4_UP, RI_MOUSE_BUTTON_5_DOWN, RI_MOUSE_BUTTON_5_UP,
    RI_MOUSE_MIDDLE_BUTTON_DOWN,
    RI_MOUSE_MIDDLE_BUTTON_UP, RI_MOUSE_RIGHT_BUTTON_DOWN, RI_MOUSE_RIGHT_BUTTON_UP,
    RegisterClassW, SetWindowsHookExW, UnhookWindowsHookEx, UnregisterClassW, WH_KEYBOARD_LL,
    WH_MOUSE_LL, WM_APP, WM_INPUT, WM_KEYDOWN, WM_KEYFIRST, WM_KEYLAST, WM_KEYUP, WM_MBUTTONDOWN,
    WM_MBUTTONUP, WM_QUIT, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SYSKEYDOWN, WM_SYSKEYUP,
    WM_XBUTTONDOWN, WM_XBUTTONUP, WNDCLASSW,
};

const WM_SYNC_MOUSE_HOOK: u32 = WM_APP + 1;
const HID_USAGE_PAGE_GENERIC: u16 = 0x01;
const HID_USAGE_GENERIC_MOUSE: u16 = 0x02;
const HID_USAGE_GENERIC_KEYBOARD: u16 = 0x06;
const VK_BROWSER_BACK: u16 = 0xA6;
const VK_BROWSER_FORWARD: u16 = 0xA7;

fn has_mouse_part(shortcut: &[Part]) -> bool {
    shortcut.iter().any(|&[kind, _, _]| kind == MOUSE_BUTTON)
}

/// The button bit a keybind asks to have hidden: a shortcut that is exactly one middle, X1 or X2 button (no keyboard
/// key, no other part), as the bit of its native button number. Zero for any other shortcut.
fn lone_button_bit(shortcut: &[Part]) -> u32 {
    match shortcut {
        &[[MOUSE_BUTTON, code @ 2..=4, _]] => 1 << code,
        _ => 0,
    }
}

/// Which mouse buttons the hook keeps from other apps, and which of their downs it has kept. Both are plain atomics
/// (one bit per native button number), so the callback decides without a lock.
///
/// A down is kept only for a hidden button, and its up is kept exactly when its down was, however the setting or the
/// shortcut changed in between: other apps never see an up without its down, or a down without its up.
struct Swallow {
    hidden: AtomicU32,
    pending: AtomicU32,
}

impl Swallow {
    const fn new() -> Self {
        Self {
            hidden: AtomicU32::new(0),
            pending: AtomicU32::new(0),
        }
    }

    /// Whether the event of button `code` is to be kept from other apps.
    fn decide(&self, code: u32, down: bool) -> bool {
        let bit = 1 << code;
        if down {
            if self.hidden.load(Ordering::Acquire) & bit == 0 {
                return false;
            }
            self.pending.fetch_or(bit, Ordering::AcqRel);
            true
        } else {
            self.pending.fetch_and(!bit, Ordering::AcqRel) & bit != 0
        }
    }

    /// No down is waiting for its up (the mouse hook was installed or removed).
    fn forget_pending(&self) {
        self.pending.store(0, Ordering::Release);
    }
}

static SWALLOW: Swallow = Swallow::new();

const VK_SHIFT: u32 = 16;
const VK_CONTROL: u32 = 17;
const VK_MENU: u32 = 18;
const VK_CAPITAL: u32 = 20;
const VK_LSHIFT: u32 = 160;
const VK_RSHIFT: u32 = 161;
const VK_LCONTROL: u32 = 162;
const VK_RCONTROL: u32 = 163;
const VK_LMENU: u32 = 164;
const VK_RMENU: u32 = 165;
const VK_LWIN: u32 = 91;
const VK_RWIN: u32 = 92;
/// Sentinel `RAWKEYBOARD.VKey` emitted by Windows for fake NumLock-shift prefixes before extended keys.
const RAW_KEYBOARD_FAKE_VK: u16 = 0xFF;
/// Bit 24 in Win32 `WM_KEYDOWN`/`WM_SYSKEYDOWN` `lParam`, set for extended right-side keys.
const LPARAM_EXTENDED_KEY_BIT: isize = 1 << 24;
/// Bit set by Windows in `KBDLLHOOKSTRUCT.scanCode` on the synthetic `VK_LCONTROL` injected for
/// `AltGr` (`VK_RMENU`), typically `0x021D` versus physical Left Ctrl `0x001D`.
const ALTGR_SYNTHETIC_SCANCODE_BIT: u32 = 0x0200;

fn is_altgr_synthetic_lctrl(vk_code: u32, scan_code: u32) -> bool {
    vk_code == VK_LCONTROL && (scan_code & ALTGR_SYNTHETIC_SCANCODE_BIT) != 0
}

/// Tracks physical `VK_LCONTROL` separately from Windows' synthetic `AltGr` `VK_LCONTROL` so
/// Right Alt on international layouts never masquerades as `CTRL + RIGHT ALT`, while a real
/// `Left Ctrl + Right Alt` press still preserves both keys.
struct AltGrState {
    physical_lctrl: AtomicBool,
    synthetic_lctrl: AtomicBool,
    last_lctrl_was_synthetic: AtomicBool,
}

impl AltGrState {
    const fn new() -> Self {
        Self {
            physical_lctrl: AtomicBool::new(false),
            synthetic_lctrl: AtomicBool::new(false),
            last_lctrl_was_synthetic: AtomicBool::new(false),
        }
    }

    fn reset(&self) {
        self.physical_lctrl.store(false, Ordering::Release);
        self.synthetic_lctrl.store(false, Ordering::Release);
        self.last_lctrl_was_synthetic.store(false, Ordering::Release);
    }

    /// Processes a `WH_KEYBOARD_LL` transition. Returns `false` when the event is a synthetic
    /// `AltGr` `VK_LCONTROL` press/release and should be dropped.
    fn observe_hook_key(
        &self,
        vk_code: u32,
        scan_code: u32,
        down: bool,
        raw_lctrl_down: bool,
    ) -> bool {
        if is_altgr_synthetic_lctrl(vk_code, scan_code) {
            self.synthetic_lctrl.store(down, Ordering::Release);
            if down && !self.physical_lctrl.load(Ordering::Acquire) {
                self.last_lctrl_was_synthetic.store(true, Ordering::Release);
            }
            return false;
        }
        if vk_code == VK_LCONTROL {
            self.physical_lctrl.store(down, Ordering::Release);
            if down {
                self.last_lctrl_was_synthetic.store(false, Ordering::Release);
            } else if self.synthetic_lctrl.load(Ordering::Acquire) {
                self.last_lctrl_was_synthetic.store(true, Ordering::Release);
            }
        } else if vk_code == VK_RMENU && !down {
            self.synthetic_lctrl.store(false, Ordering::Release);
        } else if vk_code != VK_RMENU && !raw_lctrl_down {
            // Clear stale state if a key-up was missed (e.g. while an elevated window had focus).
            self.physical_lctrl.store(false, Ordering::Release);
            self.synthetic_lctrl.store(false, Ordering::Release);
        }
        true
    }

    fn physical_lctrl_down(&self) -> bool {
        self.physical_lctrl.load(Ordering::Acquire)
    }

    fn lctrl_suppressed_async(&self) -> bool {
        !self.physical_lctrl.load(Ordering::Acquire) && self.synthetic_lctrl.load(Ordering::Acquire)
    }

    fn lctrl_suppressed_queued(&self, ralt_down: bool) -> bool {
        !self.physical_lctrl.load(Ordering::Acquire)
            && (self.synthetic_lctrl.load(Ordering::Acquire)
                || (ralt_down && self.last_lctrl_was_synthetic.load(Ordering::Acquire)))
    }

    fn effective_vk_down(&self, vk: u32, is_down: impl Fn(u32) -> bool) -> bool {
        match vk {
            VK_LCONTROL => is_down(VK_LCONTROL) && !self.lctrl_suppressed_async(),
            VK_CONTROL => {
                if self.lctrl_suppressed_async() {
                    is_down(VK_RCONTROL)
                } else {
                    is_down(VK_CONTROL)
                }
            }
            _ => is_down(vk),
        }
    }
}

static ALTGR: AltGrState = AltGrState::new();

/// Per-UI-thread fallback for detecting Windows' synthetic `AltGr` `VK_LCONTROL` message when
/// `WH_KEYBOARD_LL` is unavailable, blocked, or evicted.
#[derive(Default)]
struct QueuedAltGrState {
    physical_lctrl: bool,
    synthetic_lctrl: bool,
}

impl QueuedAltGrState {
    fn observe(
        &mut self,
        control: bool,
        lctrl_down: bool,
        ralt_down: bool,
        hook_physical_lctrl: bool,
        hook_suppressed: bool,
        peek_rmenu: impl FnOnce() -> bool,
    ) -> bool {
        if !control || !lctrl_down {
            self.physical_lctrl = false;
            self.synthetic_lctrl = false;
            return hook_suppressed;
        }
        if hook_physical_lctrl {
            self.physical_lctrl = true;
            self.synthetic_lctrl = false;
            return false;
        }
        if hook_suppressed {
            self.physical_lctrl = false;
            self.synthetic_lctrl = true;
            return true;
        }
        if !self.physical_lctrl && !self.synthetic_lctrl {
            if !ralt_down && peek_rmenu() {
                self.synthetic_lctrl = true;
            } else {
                self.physical_lctrl = true;
            }
        }
        self.synthetic_lctrl && !self.physical_lctrl
    }
}

thread_local! {
    static QUEUED_ALTGR: RefCell<QueuedAltGrState> = RefCell::new(QueuedAltGrState::default());
}

fn is_queued_altgr_rmenu_message(
    message: u32,
    wparam: u32,
    lparam: isize,
    next_time: u32,
    current_time: u32,
) -> bool {
    matches!(message, WM_KEYDOWN | WM_SYSKEYDOWN)
        && matches!(wparam, VK_MENU | VK_RMENU)
        && (lparam & LPARAM_EXTENDED_KEY_BIT) != 0
        && next_time == current_time
}

fn peek_queued_altgr_rmenu() -> bool {
    let mut msg = MSG {
        hwnd: ptr::null_mut(),
        message: 0,
        wParam: 0,
        lParam: 0,
        time: 0,
        pt: windows_sys::Win32::Foundation::POINT { x: 0, y: 0 },
    };
    // SAFETY: inspects the calling thread's next queued keyboard message without removing it.
    let has_next =
        unsafe { PeekMessageW(&mut msg, ptr::null_mut(), WM_KEYFIRST, WM_KEYLAST, PM_NOREMOVE) }
            != 0;
    if !has_next {
        return false;
    }
    // SAFETY: plain read of the timestamp of the last message retrieved on this thread.
    let current_time = unsafe { GetMessageTime() } as u32;
    is_queued_altgr_rmenu_message(
        msg.message,
        msg.wParam as u32,
        msg.lParam,
        msg.time,
        current_time,
    )
}

/// Maps a keyboard VK to the modifier/toggle code forwarded to keybind recording taps.
/// Caps Lock (`VK_CAPITAL`) is included because GPUI reports it only via `ModifiersChanged`
/// rather than `KeyDown`/`KeyUp`, so keybind recorders rely on the native tap for it too.
fn record_modifier_vk(vk: u32) -> Option<u32> {
    match vk {
        16 => Some(VK_LSHIFT),
        17 => Some(VK_LCONTROL),
        18 => Some(VK_LMENU),
        VK_CAPITAL | VK_LWIN | VK_RWIN | VK_LSHIFT..=VK_RMENU => Some(vk),
        _ => None,
    }
}

fn resolve_side_modifiers(
    control: bool,
    shift: bool,
    alt: bool,
    platform: bool,
    is_down: impl Fn(u32) -> bool,
    suppress_lctrl: bool,
) -> Vec<u32> {
    let mut out = Vec::with_capacity(4);
    if control {
        let left = is_down(VK_LCONTROL) && !suppress_lctrl;
        let right = is_down(VK_RCONTROL);
        if left {
            out.push(VK_LCONTROL);
        }
        if right {
            out.push(VK_RCONTROL);
        }
        if !left && !right && !suppress_lctrl {
            out.push(VK_LCONTROL);
        }
    }
    if shift {
        let left = is_down(VK_LSHIFT);
        let right = is_down(VK_RSHIFT);
        if left {
            out.push(VK_LSHIFT);
        }
        if right {
            out.push(VK_RSHIFT);
        }
        if !left && !right {
            out.push(VK_LSHIFT);
        }
    }
    if alt {
        let left = is_down(VK_LMENU);
        let right = is_down(VK_RMENU);
        if left {
            out.push(VK_LMENU);
        }
        if right {
            out.push(VK_RMENU);
        }
        if !left && !right {
            out.push(VK_LMENU);
        }
    }
    if platform {
        let left = is_down(VK_LWIN);
        let right = is_down(VK_RWIN);
        if left {
            out.push(VK_LWIN);
        }
        if right {
            out.push(VK_RWIN);
        }
        if !left && !right {
            out.push(VK_LWIN);
        }
    }
    out
}

/// The modifier virtual keys whose physical state is sampled with each key event, in bit order.
const MODIFIER_VKS: [u32; 11] = [16, 17, 18, 91, 92, 160, 161, 162, 163, 164, 165];
/// Keys tracked by [`ModifierTapEntry`]: [`MODIFIER_VKS`] plus `VK_CAPITAL` (bit 11).
const TAP_VKS: [u32; 12] = [16, 17, 18, 91, 92, 160, 161, 162, 163, 164, 165, VK_CAPITAL];

fn modifier_bit(vk: u32) -> Option<u16> {
    MODIFIER_VKS
        .iter()
        .position(|&modifier| modifier == vk)
        .map(|at| 1 << at)
}

fn tap_bit(vk: u32) -> Option<u16> {
    TAP_VKS
        .iter()
        .position(|&code| code == vk)
        .map(|at| 1 << at)
}

/// The modifiers `is_down` reports as pressed, one bit each (see [`MODIFIER_VKS`]).
fn modifier_mask(is_down: impl Fn(u32) -> bool) -> u16 {
    MODIFIER_VKS
        .iter()
        .enumerate()
        .filter(|&(_, &vk)| is_down(vk))
        .fold(0, |mask, (at, _)| mask | 1 << at)
}

/// Whether `mask` still considers recorded modifier `vk` held, treating a generic virtual-key bit
/// (`VK_SHIFT` / `VK_CONTROL` / `VK_MENU`) as holding the mapped left-side code when injected
/// without side-specific bits and the right side is not the sole active side.
fn modifier_mask_holds(mask: u16, vk: u32) -> bool {
    if modifier_bit(vk).is_some_and(|bit| mask & bit != 0) {
        return true;
    }
    let pair = match vk {
        VK_LSHIFT => Some((VK_SHIFT, VK_RSHIFT)),
        VK_LCONTROL => Some((VK_CONTROL, VK_RCONTROL)),
        VK_LMENU => Some((VK_MENU, VK_RMENU)),
        _ => None,
    };
    pair.is_some_and(|(generic, right)| {
        modifier_bit(generic).is_some_and(|bit| mask & bit != 0)
            && modifier_bit(right).is_none_or(|bit| mask & bit == 0)
    })
}

/// What a callback hands to the thread that runs the keybinds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Input {
    /// A key event, with the modifiers that were physically down when it happened.
    Key {
        code: u32,
        down: bool,
        modifiers: u16,
    },
    /// A mouse button event, by native button number.
    Button { code: u32, down: bool },
    /// A hardware side-specific modifier transition from Windows Raw Input, delivered only to recorder taps.
    RawModifier { code: u32, down: bool },
}

const BIT_DOWN: u64 = 1 << 32;
const BIT_BUTTON: u64 = 1 << 33;
/// Above the full 16-bit modifier mask (`bits 34..50`).
const BIT_RAW_MODIFIER: u64 = 1 << 50;

impl Input {
    fn encode(self) -> u64 {
        match self {
            Input::Key {
                code,
                down,
                modifiers,
            } => u64::from(code) | if down { BIT_DOWN } else { 0 } | u64::from(modifiers) << 34,
            Input::Button { code, down } => {
                u64::from(code) | if down { BIT_DOWN } else { 0 } | BIT_BUTTON
            }
            Input::RawModifier { code, down } => {
                u64::from(code) | if down { BIT_DOWN } else { 0 } | BIT_RAW_MODIFIER
            }
        }
    }

    fn decode(bits: u64) -> Self {
        let code = bits as u32;
        let down = bits & BIT_DOWN != 0;
        if bits & BIT_BUTTON != 0 {
            Input::Button { code, down }
        } else if bits & BIT_RAW_MODIFIER != 0 {
            Input::RawModifier { code, down }
        } else {
            Input::Key {
                code,
                down,
                modifiers: (bits >> 34) as u16,
            }
        }
    }
}

const RING_SLOTS: usize = 1024;

/// A single-producer, single-consumer ring of encoded [`Input`]s. The producer is the hook thread, which never waits:
/// a full ring sets a flag and drops the event, and the consumer then lets go of every keybind instead of trusting a
/// state with a missing release in it.
struct Ring {
    slots: [AtomicU64; RING_SLOTS],
    head: AtomicUsize,
    tail: AtomicUsize,
    overflowed: AtomicBool,
}

impl Ring {
    const fn new() -> Self {
        Self {
            slots: [const { AtomicU64::new(0) }; RING_SLOTS],
            head: AtomicUsize::new(0),
            tail: AtomicUsize::new(0),
            overflowed: AtomicBool::new(false),
        }
    }

    /// Producer side. Returns false when the ring was full.
    fn push(&self, input: Input) -> bool {
        let head = self.head.load(Ordering::Relaxed);
        if head.wrapping_sub(self.tail.load(Ordering::Acquire)) >= RING_SLOTS {
            self.overflowed.store(true, Ordering::Release);
            return false;
        }
        self.slots[head % RING_SLOTS].store(input.encode(), Ordering::Relaxed);
        self.head.store(head.wrapping_add(1), Ordering::Release);
        true
    }

    /// Consumer side.
    fn pop(&self) -> Option<Input> {
        let tail = self.tail.load(Ordering::Relaxed);
        if tail == self.head.load(Ordering::Acquire) {
            return None;
        }
        let bits = self.slots[tail % RING_SLOTS].load(Ordering::Relaxed);
        self.tail.store(tail.wrapping_add(1), Ordering::Release);
        Some(Input::decode(bits))
    }

    /// Consumer side: forgets everything queued so far.
    fn clear(&self) {
        self.tail
            .store(self.head.load(Ordering::Acquire), Ordering::Release);
    }

    /// Consumer side: whether the producer dropped an event since the last call.
    fn take_overflow(&self) -> bool {
        self.overflowed.swap(false, Ordering::AcqRel)
    }
}

static RING: Ring = Ring::new();
/// The auto-reset event the worker waits on, as an `isize` so the callbacks can signal it without a lock.
static WAKE: AtomicIsize = AtomicIsize::new(0);
static STOP: AtomicBool = AtomicBool::new(false);
/// Some keybind or mouse recorder tap wants mouse events.
static WANT_MOUSE: AtomicBool = AtomicBool::new(false);
static MOUSE_INSTALLED: AtomicBool = AtomicBool::new(false);
/// True while Windows Raw Input (`RIDEV_INPUTSINK`) is actively receiving hardware mouse events on the hook thread.
static RAW_MOUSE_ACTIVE: AtomicBool = AtomicBool::new(false);
/// True while Windows Raw Input keyboard sink is active for hardware browser back/forward keys.
static RAW_BROWSER_KEYS_ACTIVE: AtomicBool = AtomicBool::new(false);
/// True while at least one shortcut-recording [`ModifierTap`] is active.
static WANT_MODIFIER_TAP: AtomicBool = AtomicBool::new(false);

pub fn raw_mouse_active() -> bool {
    RAW_MOUSE_ACTIVE.load(Ordering::Acquire)
}

/// One keybind: its matcher and what to tell when it goes down or up.
struct Entry {
    state: Mutex<State>,
    want_mouse: AtomicBool,
    /// [`lone_button_bit`] of the current shortcut.
    lone_button: AtomicU32,
    /// The user asked for the lone button to be hidden from other apps.
    hide_button: AtomicBool,
    on_change: Box<dyn Fn(bool) + Send + Sync>,
}

struct State {
    matcher: Matcher,
    /// The hook was stopped: events still in flight are dropped, so nothing fires after `stop` returned.
    closed: bool,
}

impl Entry {
    fn new(shortcut: Vec<Part>, on_change: Box<dyn Fn(bool) + Send + Sync>) -> Self {
        Self {
            want_mouse: AtomicBool::new(has_mouse_part(&shortcut)),
            lone_button: AtomicU32::new(lone_button_bit(&shortcut)),
            hide_button: AtomicBool::new(false),
            state: Mutex::new(State {
                matcher: Matcher::new(shortcut),
                closed: false,
            }),
            on_change,
        }
    }

    /// The button bit this keybind has hidden from other apps now, if any.
    fn hidden_bit(&self) -> u32 {
        if self.hide_button.load(Ordering::Acquire) {
            self.lone_button.load(Ordering::Acquire)
        } else {
            0
        }
    }

    fn keyboard(&self, message: u32, code: u32) {
        let down = match message {
            WM_KEYDOWN | WM_SYSKEYDOWN => true,
            WM_KEYUP | WM_SYSKEYUP => false,
            _ => return,
        };
        self.apply(|matcher| matcher.key(code, down));
    }

    fn button(&self, code: u32, down: bool) {
        self.apply(|matcher| matcher.button(code, down));
    }

    /// Lets go of held keys that are no longer physically down (`modifiers` for modifiers, `is_vk_down` for
    /// non-modifier keys or when no modifier mask was sampled), except the key of the event itself.
    fn prune_stale_keys_with(
        &self,
        current_vk: Option<u32>,
        modifiers: Option<u16>,
        is_vk_down: impl Fn(u32) -> bool,
    ) {
        self.apply(|matcher| {
            if matcher.held_keys().is_empty() {
                return None;
            }
            let stale: Vec<u32> = matcher
                .held_keys()
                .iter()
                .copied()
                .filter(|&vk| {
                    if Some(vk) == current_vk {
                        return false;
                    }
                    if is_modifier_vk(vk) {
                        modifiers.map_or_else(
                            || !is_vk_down(vk),
                            |mask| modifier_bit(vk).is_none_or(|bit| mask & bit == 0),
                        )
                    } else {
                        !is_vk_down(vk)
                    }
                })
                .collect();
            let mut changed = None;
            for vk in stale {
                if let Some(held) = matcher.force_up(vk) {
                    changed = Some(held);
                }
            }
            changed
        });
    }

    fn dispatch(&self, input: Input) {
        match input {
            Input::Key {
                code,
                down,
                modifiers,
            } => {
                self.prune_stale_keys_with(Some(code), Some(modifiers), live_vk_down);
                self.keyboard(if down { WM_KEYDOWN } else { WM_KEYUP }, code);
            }
            Input::Button { code, down } => {
                self.prune_stale_keys_with(None, None, effective_live_vk_down);
                self.button(code, down);
            }
            Input::RawModifier { .. } => {}
        }
    }

    fn apply(&self, change: impl FnOnce(&mut Matcher) -> Option<bool>) {
        let changed = match self.state.lock() {
            Ok(mut state) if !state.closed => change(&mut state.matcher),
            _ => None,
        };
        if let Some(held) = changed {
            (self.on_change)(held);
        }
    }

    /// Forgets what was down and never fires again; `on_change(false)` follows when something was held.
    fn close(&self) {
        let changed = match self.state.lock() {
            Ok(mut state) => {
                let changed = state.matcher.release_all();
                state.closed = true;
                changed
            }
            Err(_) => None,
        };
        if let Some(held) = changed {
            (self.on_change)(held);
        }
    }
}

/// The native button number of a mouse message and whether it went down. The primary (left) button is ignored, as the
/// official recorder ignores it (module 368484: `s !== +!isWindows`, which is 0 on Windows). The others count from it as
/// Windows raw input numbers them: right 1, middle 2, X1 3, X2 4.
fn mouse_event(message: u32, mouse_data: u32) -> Option<(u32, bool)> {
    let x_button = || match mouse_data >> 16 {
        1 => Some(3),
        2 => Some(4),
        _ => None,
    };
    match message {
        WM_RBUTTONDOWN => Some((1, true)),
        WM_RBUTTONUP => Some((1, false)),
        WM_MBUTTONDOWN => Some((2, true)),
        WM_MBUTTONUP => Some((2, false)),
        WM_XBUTTONDOWN => x_button().map(|code| (code, true)),
        WM_XBUTTONUP => x_button().map(|code| (code, false)),
        _ => None,
    }
}

fn key_event(message: u32) -> Option<bool> {
    match message {
        WM_KEYDOWN | WM_SYSKEYDOWN => Some(true),
        WM_KEYUP | WM_SYSKEYUP => Some(false),
        _ => None,
    }
}

fn is_modifier_vk(vk: u32) -> bool {
    matches!(vk, 16..=18 | 91 | 92 | 160..=165)
}

fn live_vk_down(vk: u32) -> bool {
    // SAFETY: a plain query of the asynchronous key state table.
    (unsafe { GetAsyncKeyState(vk as i32) } as u16 & 0x8000) != 0
}

fn effective_live_vk_down(vk: u32) -> bool {
    ALTGR.effective_vk_down(vk, live_vk_down)
}

fn live_modifier_mask() -> u16 {
    modifier_mask(effective_live_vk_down)
}

fn queued_vk_down(vk: u32) -> bool {
    // SAFETY: a plain query of the calling thread's synchronous message-queue key state.
    unsafe { GetKeyState(vk as i32) < 0 }
}

/// Resolves generic window modifier booleans to exact Windows left/right virtual-key codes,
/// filtering out Windows' synthetic `VK_LCONTROL` injected for `AltGr` even when `WH_KEYBOARD_LL`
/// has not observed the event.
pub fn active_modifier_codes(
    control: bool,
    shift: bool,
    alt: bool,
    platform: bool,
) -> Option<Vec<u32>> {
    let lctrl_down = control && queued_vk_down(VK_LCONTROL);
    let ralt_down = alt && queued_vk_down(VK_RMENU);
    let hook_physical_lctrl = ALTGR.physical_lctrl_down();
    let hook_suppressed = ALTGR.lctrl_suppressed_queued(ralt_down);
    let suppress_lctrl = QUEUED_ALTGR.with(|state| {
        state.borrow_mut().observe(
            control,
            lctrl_down,
            ralt_down,
            hook_physical_lctrl,
            hook_suppressed,
            peek_queued_altgr_rmenu,
        )
    });
    Some(resolve_side_modifiers(
        control,
        shift,
        alt,
        platform,
        queued_vk_down,
        suppress_lctrl,
    ))
}

/// Queues `input` and wakes the worker. Nothing here waits.
fn submit(input: Input) {
    RING.push(input);
    wake();
}

fn wake() {
    let event = WAKE.load(Ordering::Acquire);
    if event != 0 {
        // SAFETY: `event` is the live event of the running service; setting it has no other requirement.
        unsafe { SetEvent(event as HANDLE) };
    }
}

unsafe extern "system" fn keyboard_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32
        && lparam != 0
        && let Some(down) = key_event(wparam as u32)
    {
        // SAFETY: for HC_ACTION, lParam points at the KBDLLHOOKSTRUCT of this event.
        let info = unsafe { &*(lparam as *const KBDLLHOOKSTRUCT) };
        let raw_lctrl_down = live_vk_down(VK_LCONTROL);
        if ALTGR.observe_hook_key(info.vkCode, info.scanCode, down, raw_lctrl_down)
            && should_submit_browser_key_from_hook(
                RAW_BROWSER_KEYS_ACTIVE.load(Ordering::Acquire),
                info.vkCode,
                info.flags,
            )
        {
            submit(Input::Key {
                code: info.vkCode,
                down,
                modifiers: live_modifier_mask(),
            });
        }
    }
    // SAFETY: passing the call on unchanged is what a hook must do.
    unsafe { CallNextHookEx(ptr::null_mut(), code, wparam, lparam) }
}

/// Only hardware VK_BROWSER_BACK / VK_BROWSER_FORWARD go through the raw keyboard path for global keybinds;
/// hardware modifiers are additionally forwarded to active shortcut-recording taps via [`raw_modifier_key_event`].
fn raw_browser_key_event(vkey: u16, flags: u16) -> Option<(u32, bool)> {
    if vkey != VK_BROWSER_BACK && vkey != VK_BROWSER_FORWARD {
        return None;
    }
    let down = (u32::from(flags) & RI_KEY_BREAK) == 0;
    Some((u32::from(vkey), down))
}

fn map_shift_scancode(make_code: u16) -> u32 {
    // SAFETY: pure lookup translating a hardware scan code to `VK_LSHIFT` / `VK_RSHIFT`.
    let mapped = unsafe { MapVirtualKeyW(u32::from(make_code), MAPVK_VSC_TO_VK_EX) };
    match mapped {
        VK_LSHIFT | VK_RSHIFT => mapped,
        _ if make_code == 0x36 => VK_RSHIFT,
        _ => VK_LSHIFT,
    }
}

/// Maps a Windows Raw Input keyboard packet (`RAWKEYBOARD`) to a side-specific modifier `(vk, down)`.
/// Ignores Windows' fake NumLock-shift overrun (`0xFF`), `Pause` (`RI_KEY_E1`), and synthetic `AltGr`
/// `VK_CONTROL` scan codes (`0x0200` bit).
fn raw_modifier_key_event(
    vkey: u16,
    make_code: u16,
    flags: u16,
    map_shift: impl FnOnce(u16) -> u32,
) -> Option<(u32, bool)> {
    let flags = u32::from(flags);
    if vkey == RAW_KEYBOARD_FAKE_VK || (flags & RI_KEY_E1) != 0 {
        return None;
    }
    let down = (flags & RI_KEY_BREAK) == 0;
    let extended = (flags & RI_KEY_E0) != 0;
    let vk = match u32::from(vkey) {
        VK_SHIFT => map_shift(make_code),
        VK_CONTROL => {
            if (u32::from(make_code) & ALTGR_SYNTHETIC_SCANCODE_BIT) != 0 {
                return None;
            }
            if extended { VK_RCONTROL } else { VK_LCONTROL }
        }
        VK_MENU => {
            if extended { VK_RMENU } else { VK_LMENU }
        }
        code @ (VK_CAPITAL | VK_LWIN | VK_RWIN | VK_LSHIFT..=VK_RMENU) => code,
        _ => return None,
    };
    Some((vk, down))
}

fn should_submit_browser_key_from_hook(raw_active: bool, vkey: u32, flags: u32) -> bool {
    if vkey != u32::from(VK_BROWSER_BACK) && vkey != u32::from(VK_BROWSER_FORWARD) {
        return true;
    }
    let injected = flags & (LLKHF_INJECTED | LLKHF_LOWER_IL_INJECTED) != 0;
    injected || !raw_active
}

/// Maps Windows Raw Input `usButtonFlags` to `(native_button_code, down)` pairs.
/// The primary (left) button and mouse moves produce nothing.
fn raw_mouse_events(button_flags: u16) -> ([Option<(u32, bool)>; 8], usize) {
    const MAP: [(u32, u32, bool); 8] = [
        (RI_MOUSE_RIGHT_BUTTON_DOWN, 1, true),
        (RI_MOUSE_RIGHT_BUTTON_UP, 1, false),
        (RI_MOUSE_MIDDLE_BUTTON_DOWN, 2, true),
        (RI_MOUSE_MIDDLE_BUTTON_UP, 2, false),
        (RI_MOUSE_BUTTON_4_DOWN, 3, true),
        (RI_MOUSE_BUTTON_4_UP, 3, false),
        (RI_MOUSE_BUTTON_5_DOWN, 4, true),
        (RI_MOUSE_BUTTON_5_UP, 4, false),
    ];
    let bits = u32::from(button_flags);
    let mut out = [None; 8];
    let mut count = 0;
    for (flag, code, down) in MAP {
        if bits & flag != 0 {
            out[count] = Some((code, down));
            count += 1;
        }
    }
    (out, count)
}

/// Real hardware clicks arrive through Raw Input (`WM_INPUT`), even when a low-level hook swallows them before
/// `mouse_proc` runs; synthetic `SendInput`/`mouse_event` clicks only reach `WH_MOUSE_LL` (`LLMHF_INJECTED`).
fn should_submit_from_hook(raw_active: bool, flags: u32) -> bool {
    let injected = flags & (LLMHF_INJECTED | LLMHF_LOWER_IL_INJECTED) != 0;
    injected || !raw_active
}

/// What a mouse message adds to the queue and whether the event is kept from other apps; nothing for a mouse move or
/// any button that is not a keybind button.
fn on_mouse(swallow: &Swallow, message: u32, mouse_data: u32) -> Option<(Input, bool)> {
    let (code, down) = mouse_event(message, mouse_data)?;
    Some((Input::Button { code, down }, swallow.decide(code, down)))
}

unsafe extern "system" fn raw_mouse_wnd_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == WM_INPUT {
        let mut raw = RAWINPUT::default();
        let mut size = size_of::<RAWINPUT>() as u32;
        // SAFETY: `lparam` is a valid HRAWINPUT during WM_INPUT, and `raw` holds one fixed-size mouse RAWINPUT.
        let read = unsafe {
            GetRawInputData(
                lparam as HRAWINPUT,
                RID_INPUT,
                (&raw mut raw).cast(),
                &mut size,
                size_of::<RAWINPUTHEADER>() as u32,
            )
        };
        if read != u32::MAX && raw.header.dwType == RIM_TYPEMOUSE {
            // SAFETY: `dwType == RIM_TYPEMOUSE` guarantees the `mouse` union variant is active.
            let flags = unsafe { raw.data.mouse.Anonymous.Anonymous.usButtonFlags };
            if flags != 0 {
                let (events, count) = raw_mouse_events(flags);
                for (code, down) in events[..count].iter().flatten().copied() {
                    submit(Input::Button { code, down });
                }
            }
        } else if read != u32::MAX && raw.header.dwType == RIM_TYPEKEYBOARD {
            // SAFETY: `dwType == RIM_TYPEKEYBOARD` guarantees the `keyboard` union variant is active.
            let kb = unsafe { raw.data.keyboard };
            if let Some((code, down)) = raw_browser_key_event(kb.VKey, kb.Flags) {
                submit(Input::Key {
                    code,
                    down,
                    modifiers: live_modifier_mask(),
                });
            } else if WANT_MODIFIER_TAP.load(Ordering::Acquire)
                && let Some((code, down)) =
                    raw_modifier_key_event(kb.VKey, kb.MakeCode, kb.Flags, map_shift_scancode)
            {
                submit(Input::RawModifier { code, down });
            }
        }
    }
    // SAFETY: plain default window procedure for our message-only window.
    unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
}

unsafe extern "system" fn mouse_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    // A mouse move, the only message that matters for speed, matches nothing here and goes straight on.
    if code == HC_ACTION as i32 && lparam != 0 {
        // SAFETY: for HC_ACTION, lParam points at the MSLLHOOKSTRUCT of this event.
        let info = unsafe { &*(lparam as *const MSLLHOOKSTRUCT) };
        if let Some((input, swallowed)) = on_mouse(&SWALLOW, wparam as u32, info.mouseData) {
            if should_submit_from_hook(RAW_MOUSE_ACTIVE.load(Ordering::Acquire), info.flags) {
                submit(input);
            }
            if swallowed {
                // A non-zero result keeps the event from the rest of the hook chain and from the window under the cursor.
                return 1;
            }
        }
    }
    // SAFETY: as above.
    unsafe { CallNextHookEx(ptr::null_mut(), code, wparam, lparam) }
}

/// A live mouse button tap while recording keybinds.
struct MouseTapEntry {
    closed: AtomicBool,
    on_button: Box<dyn Fn(u32, bool) + Send + Sync>,
}

/// A live side-specific modifier key tap while recording keybinds.
struct ModifierTapEntry {
    closed: AtomicBool,
    /// Bits (by [`MODIFIER_VKS`] index) reported as down to `on_modifier`, deduplicating auto-repeat
    /// and duplicate `WH_KEYBOARD_LL` + Raw Input notifications. Updated only on the single worker thread.
    down_mask: AtomicU16,
    /// Bits whose Raw Input key-down was skipped because `is_down(vk)` was false (either swallowed by
    /// a key-remapper hook, or `WM_INPUT` raced ahead of async key state). Kept so the matching release
    /// is still forwarded once if the focused window recorded the key via `ModifiersChanged`.
    skipped_raw_down_mask: AtomicU16,
    on_modifier: Box<dyn Fn(u32, bool) + Send + Sync>,
}

impl ModifierTapEntry {
    fn new(on_modifier: Box<dyn Fn(u32, bool) + Send + Sync>) -> Self {
        Self {
            closed: AtomicBool::new(false),
            down_mask: AtomicU16::new(0),
            skipped_raw_down_mask: AtomicU16::new(0),
            on_modifier,
        }
    }

    fn dispatch_key(&self, code: u32, down: bool, modifiers: u16) {
        if self.closed.load(Ordering::Acquire) {
            return;
        }
        let mapped = record_modifier_vk(code);
        let prev_mask = self.down_mask.load(Ordering::Relaxed);
        if prev_mask != 0 {
            for (at, &vk) in MODIFIER_VKS.iter().enumerate() {
                let bit = 1u16 << at;
                if prev_mask & bit != 0 && Some(vk) != mapped && !modifier_mask_holds(modifiers, vk)
                {
                    self.down_mask.fetch_and(!bit, Ordering::Relaxed);
                    self.skipped_raw_down_mask.fetch_and(!bit, Ordering::Relaxed);
                    if !self.closed.load(Ordering::Acquire) {
                        (self.on_modifier)(vk, false);
                    }
                }
            }
        }
        let Some(vk) = mapped else {
            return;
        };
        let bit = tap_bit(vk).unwrap_or(0);
        if bit != 0 {
            self.skipped_raw_down_mask.fetch_and(!bit, Ordering::Relaxed);
        }
        if down {
            if bit != 0 && self.down_mask.fetch_or(bit, Ordering::Relaxed) & bit != 0 {
                return;
            }
        } else if bit != 0 {
            self.down_mask.fetch_and(!bit, Ordering::Relaxed);
        }
        if !self.closed.load(Ordering::Acquire) {
            (self.on_modifier)(vk, down);
        }
    }

    fn dispatch_raw_modifier(&self, code: u32, down: bool, is_down: impl Fn(u32) -> bool) {
        if self.closed.load(Ordering::Acquire) {
            return;
        }
        let Some(vk) = record_modifier_vk(code) else {
            return;
        };
        let bit = tap_bit(vk).unwrap_or(0);
        if down {
            if bit != 0 && self.down_mask.load(Ordering::Relaxed) & bit != 0 {
                return;
            }
            if !is_down(vk) {
                if bit != 0 {
                    self.skipped_raw_down_mask.fetch_or(bit, Ordering::Relaxed);
                }
                return;
            }
            if bit != 0 {
                self.skipped_raw_down_mask.fetch_and(!bit, Ordering::Relaxed);
                if self.down_mask.fetch_or(bit, Ordering::Relaxed) & bit != 0 {
                    return;
                }
            }
            if !self.closed.load(Ordering::Acquire) {
                (self.on_modifier)(vk, true);
            }
        } else {
            let was_down = bit != 0 && self.down_mask.fetch_and(!bit, Ordering::Relaxed) & bit != 0;
            let was_skipped = bit != 0
                && self.skipped_raw_down_mask.fetch_and(!bit, Ordering::Relaxed) & bit != 0;
            if (was_down || was_skipped) && !self.closed.load(Ordering::Acquire) {
                (self.on_modifier)(vk, false);
            }
        }
    }

    fn release_all(&self) {
        self.skipped_raw_down_mask.store(0, Ordering::Relaxed);
        let prev_mask = self.down_mask.swap(0, Ordering::Relaxed);
        if prev_mask == 0 || self.closed.load(Ordering::Acquire) {
            return;
        }
        for (at, &vk) in TAP_VKS.iter().enumerate() {
            if prev_mask & (1u16 << at) != 0 && !self.closed.load(Ordering::Acquire) {
                (self.on_modifier)(vk, false);
            }
        }
    }
}

/// Everything that exists while at least one keybind or recorder tap is running.
struct Service {
    hook_thread_id: u32,
    hook_thread: JoinHandle<()>,
    worker: JoinHandle<()>,
    wake: HANDLE,
}

// SAFETY: the event handle is only signalled and finally closed, both of which work from any thread.
unsafe impl Send for Service {}

/// The running service. Held only by code that starts, changes or stops keybinds; neither the callbacks nor the worker
/// take it. Lock order is always `SERVICE` -> `ENTRIES` -> `MOUSE_TAPS` -> `MODIFIER_TAPS`.
static SERVICE: Mutex<Option<Service>> = Mutex::new(None);
/// The keybinds the worker feeds. Held briefly; `on_change` is never called under it.
static ENTRIES: Mutex<Vec<Arc<Entry>>> = Mutex::new(Vec::new());
/// Active mouse button observers (used by keybind recording). Held briefly; `on_button` is never called under it.
static MOUSE_TAPS: Mutex<Vec<Arc<MouseTapEntry>>> = Mutex::new(Vec::new());
/// Active modifier key observers (used by keybind recording). Held briefly; `on_modifier` is never called under it.
static MODIFIER_TAPS: Mutex<Vec<Arc<ModifierTapEntry>>> = Mutex::new(Vec::new());

fn service_is_empty() -> bool {
    lock(&ENTRIES).is_empty() && lock(&MOUSE_TAPS).is_empty() && lock(&MODIFIER_TAPS).is_empty()
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The buttons `entries` ask to hide from other apps.
fn hidden_bits(entries: &[Arc<Entry>]) -> u32 {
    entries
        .iter()
        .fold(0, |bits, entry| bits | entry.hidden_bit())
}

/// Hands the callbacks what the keybinds ask to hide. Called after any change to a shortcut or to the setting.
fn refresh_hidden() {
    let entries = lock(&ENTRIES);
    SWALLOW
        .hidden
        .store(hidden_bits(&entries), Ordering::Release);
}

/// Whether any of `entries` has a mouse button in its keybind.
fn mouse_wanted(entries: &[Arc<Entry>]) -> bool {
    entries
        .iter()
        .any(|entry| entry.want_mouse.load(Ordering::Acquire))
}

impl Service {
    fn start() -> Result<Self, &'static str> {
        // SAFETY: an unnamed auto-reset event, initially not signalled.
        let wake = unsafe { CreateEventW(ptr::null(), 0, 0, ptr::null()) };
        if wake.is_null() {
            return Err("Could not start the keyboard hook thread");
        }
        STOP.store(false, Ordering::Release);
        ALTGR.reset();
        RING.clear();
        RING.take_overflow();
        WAKE.store(wake as isize, Ordering::Release);
        let (ready, installed) = std::sync::mpsc::channel::<Result<u32, &'static str>>();
        let hook_thread = std::thread::Builder::new()
            .name("dc-hotkey".into())
            .spawn(move || run_hooks(&ready));
        let fail = |message: &'static str| {
            WAKE.store(0, Ordering::Release);
            // SAFETY: the handle was created above and nothing else holds it.
            unsafe { CloseHandle(wake) };
            Err(message)
        };
        let hook_thread = match hook_thread {
            Ok(thread) => thread,
            Err(_) => return fail("Could not start the keyboard hook thread"),
        };
        let hook_thread_id = match installed.recv() {
            Ok(Ok(id)) => id,
            other => {
                let _ = hook_thread.join();
                return fail(
                    other
                        .unwrap_or(Err("The keyboard hook thread ended"))
                        .unwrap_err(),
                );
            }
        };
        let event = wake as isize;
        let worker = std::thread::Builder::new()
            .name("dc-hotkey-keys".into())
            .spawn(move || run_worker(event));
        match worker {
            Ok(worker) => Ok(Self {
                hook_thread_id,
                hook_thread,
                worker,
                wake,
            }),
            Err(_) => {
                // SAFETY: posts WM_QUIT to the hook thread's queue.
                unsafe { PostThreadMessageW(hook_thread_id, WM_QUIT, 0, 0) };
                let _ = hook_thread.join();
                fail("Could not start the keyboard hook thread")
            }
        }
    }

    fn stop(self) {
        STOP.store(true, Ordering::Release);
        // SAFETY: posts WM_QUIT to the hook thread's queue.
        unsafe { PostThreadMessageW(self.hook_thread_id, WM_QUIT, 0, 0) };
        wake();
        let _ = self.hook_thread.join();
        let _ = self.worker.join();
        ALTGR.reset();
        WAKE.store(0, Ordering::Release);
        // SAFETY: both threads that used the event have ended.
        unsafe { CloseHandle(self.wake) };
    }

    /// Has the hook thread install or remove the mouse hook and Raw Input device to match what keybinds and taps ask for.
    fn sync_mouse(&self) {
        let wanted = mouse_wanted(&lock(&ENTRIES)) || !lock(&MOUSE_TAPS).is_empty();
        WANT_MOUSE.store(wanted, Ordering::Release);
        // SAFETY: posts a wakeup so the hook thread reconciles WH_MOUSE_LL and Raw Input on its own thread.
        unsafe { PostThreadMessageW(self.hook_thread_id, WM_SYNC_MOUSE_HOOK, 0, 0) };
    }
}

/// Ends the calling thread's opt-in to Windows power throttling, so a covered window or a fullscreen game in front
/// does not make Windows run it slowly.
fn exempt_from_power_throttling() {
    let state = THREAD_POWER_THROTTLING_STATE {
        Version: THREAD_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: THREAD_POWER_THROTTLING_EXECUTION_SPEED,
        StateMask: 0,
    };
    // SAFETY: the pseudo handle of the calling thread is valid; `state` outlives the call and its size matches.
    unsafe {
        SetThreadInformation(
            GetCurrentThread(),
            ThreadPowerThrottling,
            (&raw const state).cast(),
            size_of::<THREAD_POWER_THROTTLING_STATE>() as u32,
        );
    }
}

fn register_raw_mouse(hwnd_target: HWND, enable: bool) -> bool {
    let device = RAWINPUTDEVICE {
        usUsagePage: HID_USAGE_PAGE_GENERIC,
        usUsage: HID_USAGE_GENERIC_MOUSE,
        dwFlags: if enable {
            RIDEV_INPUTSINK
        } else {
            RIDEV_REMOVE
        },
        hwndTarget: if enable { hwnd_target } else { ptr::null_mut() },
    };
    // SAFETY: `device` points at one initialized RAWINPUTDEVICE whose `hwndTarget` lives on this thread while enabled.
    unsafe { RegisterRawInputDevices(&device, 1, size_of::<RAWINPUTDEVICE>() as u32) != 0 }
}

fn register_raw_keyboard(hwnd_target: HWND, enable: bool) -> bool {
    let device = RAWINPUTDEVICE {
        usUsagePage: HID_USAGE_PAGE_GENERIC,
        usUsage: HID_USAGE_GENERIC_KEYBOARD,
        dwFlags: if enable { RIDEV_INPUTSINK } else { RIDEV_REMOVE },
        hwndTarget: if enable { hwnd_target } else { ptr::null_mut() },
    };
    // SAFETY: `device` points at one initialized RAWINPUTDEVICE whose `hwndTarget` lives on this thread while enabled.
    unsafe { RegisterRawInputDevices(&device, 1, size_of::<RAWINPUTDEVICE>() as u32) != 0 }
}

/// The hook thread: install the keyboard hook (and the mouse hook + Raw Input sink when asked), pump messages until
/// `WM_QUIT`, then remove them cleanly. It never runs keybind callbacks, so highest priority cannot starve anything.
fn run_hooks(ready: &std::sync::mpsc::Sender<Result<u32, &'static str>>) {
    // SAFETY: plain calls on the calling thread.
    unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL) };
    exempt_from_power_throttling();
    // SAFETY: a null name asks for this process's own module handle, which hooks in this process need.
    let module = unsafe { GetModuleHandleW(ptr::null()) };
    // SAFETY: both procedures match HOOKPROC and live as long as the process.
    let keyboard = unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_proc), module, 0) };
    if keyboard.is_null() {
        let _ = ready.send(Err("Windows refused the keyboard hook"));
        return;
    }
    let class_name: Vec<u16> = "dc-hotkey-raw-mouse\0".encode_utf16().collect();
    let wc = WNDCLASSW {
        style: 0,
        lpfnWndProc: Some(raw_mouse_wnd_proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: module,
        hIcon: ptr::null_mut(),
        hCursor: ptr::null_mut(),
        hbrBackground: ptr::null_mut(),
        lpszMenuName: ptr::null(),
        lpszClassName: class_name.as_ptr(),
    };
    // SAFETY: `wc` holds static/thread-lived pointers and `class_name` is nul-terminated UTF-16.
    let atom = unsafe { RegisterClassW(&wc) };
    // SAFETY: message-only window owned by this thread for `RIDEV_INPUTSINK` Raw Input delivery.
    let raw_hwnd = if atom != 0 {
        unsafe {
            CreateWindowExW(
                0,
                class_name.as_ptr(),
                ptr::null(),
                0,
                0,
                0,
                0,
                0,
                HWND_MESSAGE,
                ptr::null_mut(),
                module,
                ptr::null(),
            )
        }
    } else {
        ptr::null_mut()
    };
    let raw_kb_registered = if !raw_hwnd.is_null() {
        register_raw_keyboard(raw_hwnd, true)
    } else {
        false
    };
    RAW_BROWSER_KEYS_ACTIVE.store(raw_kb_registered, Ordering::Release);
    let mut raw_registered = false;
    let mut mouse: HHOOK = ptr::null_mut();
    let reconcile = |mouse: &mut HHOOK, raw_registered: &mut bool| {
        let wanted = WANT_MOUSE.load(Ordering::Acquire);
        if wanted {
            if !raw_hwnd.is_null() && !*raw_registered {
                *raw_registered = register_raw_mouse(raw_hwnd, true);
            }
            RAW_MOUSE_ACTIVE.store(*raw_registered, Ordering::Release);
            if mouse.is_null() {
                // SAFETY: `mouse_proc` matches HOOKPROC and lives as long as the process.
                *mouse = unsafe { SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_proc), module, 0) };
                SWALLOW.forget_pending();
            }
        } else {
            if *raw_registered {
                register_raw_mouse(ptr::null_mut(), false);
                *raw_registered = false;
            }
            RAW_MOUSE_ACTIVE.store(false, Ordering::Release);
            if !mouse.is_null() {
                unhook(*mouse);
                *mouse = ptr::null_mut();
                // The up of a kept down now reaches no hook, so nothing is waiting for it any more.
                SWALLOW.forget_pending();
            }
        }
        MOUSE_INSTALLED.store(!mouse.is_null() || *raw_registered, Ordering::Release);
    };
    let mut message = MSG {
        hwnd: ptr::null_mut(),
        message: 0,
        wParam: 0,
        lParam: 0,
        time: 0,
        pt: windows_sys::Win32::Foundation::POINT { x: 0, y: 0 },
    };
    // Create the thread message queue before publishing the thread id so an immediate `PostThreadMessageW` from the
    // control side is never dropped.
    // SAFETY: `message` is valid and `PM_NOREMOVE` initializes the queue without consuming events.
    unsafe { PeekMessageW(&mut message, ptr::null_mut(), 0, 0, PM_NOREMOVE) };
    // The mouse hook / Raw Input sink are optional: without them, keyboard hooks still work.
    reconcile(&mut mouse, &mut raw_registered);
    // SAFETY: plain call.
    let _ = ready.send(Ok(unsafe { GetCurrentThreadId() }));
    // SAFETY: `message` is a valid MSG; GetMessageW returns 0 on WM_QUIT and -1 on error.
    while unsafe { GetMessageW(&mut message, ptr::null_mut(), 0, 0) } > 0 {
        if message.hwnd.is_null() && message.message == WM_SYNC_MOUSE_HOOK {
            reconcile(&mut mouse, &mut raw_registered);
        } else {
            // SAFETY: dispatches `WM_INPUT` and other window messages to `raw_mouse_wnd_proc`.
            unsafe { DispatchMessageW(&message) };
        }
    }
    if raw_registered {
        register_raw_mouse(ptr::null_mut(), false);
    }
    RAW_MOUSE_ACTIVE.store(false, Ordering::Release);
    if raw_kb_registered {
        register_raw_keyboard(ptr::null_mut(), false);
    }
    RAW_BROWSER_KEYS_ACTIVE.store(false, Ordering::Release);
    if !raw_hwnd.is_null() {
        // SAFETY: `raw_hwnd` was created on this thread.
        unsafe { DestroyWindow(raw_hwnd) };
    }
    if atom != 0 {
        // SAFETY: `class_name` was registered on `module` and its window is destroyed.
        unsafe { UnregisterClassW(class_name.as_ptr(), module) };
    }
    unhook(keyboard);
    unhook(mouse);
    SWALLOW.forget_pending();
    MOUSE_INSTALLED.store(false, Ordering::Release);
}

/// The worker: takes inputs off the ring and runs them through every keybind and active mouse tap.
fn run_worker(wake: isize) {
    // SAFETY: plain call on the calling thread.
    unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST) };
    exempt_from_power_throttling();
    loop {
        drain();
        if STOP.load(Ordering::Acquire) {
            drain();
            return;
        }
        // SAFETY: the event outlives this thread, which `Service::stop` joins before closing it.
        unsafe { WaitForSingleObject(wake as HANDLE, INFINITE) };
    }
}

fn drain() {
    loop {
        if RING.take_overflow() {
            // An event was dropped, so a release may be missing: nothing stays held on a guess.
            RING.clear();
            let entries: Vec<Arc<Entry>> = lock(&ENTRIES).clone();
            for entry in entries {
                entry.apply(|matcher| matcher.release_all());
            }
            let taps: Vec<Arc<ModifierTapEntry>> = lock(&MODIFIER_TAPS).clone();
            for tap in taps {
                tap.release_all();
            }
            continue;
        }
        let Some(input) = RING.pop() else {
            return;
        };
        if !matches!(input, Input::RawModifier { .. }) {
            let entries: Vec<Arc<Entry>> = lock(&ENTRIES).clone();
            for entry in entries {
                entry.dispatch(input);
            }
        }
        match input {
            Input::Button { code, down } => {
                let taps: Vec<Arc<MouseTapEntry>> = lock(&MOUSE_TAPS).clone();
                for tap in taps {
                    if !tap.closed.load(Ordering::Acquire) {
                        (tap.on_button)(code, down);
                    }
                }
            }
            Input::Key {
                code,
                down,
                modifiers,
            } => {
                let taps: Vec<Arc<ModifierTapEntry>> = lock(&MODIFIER_TAPS).clone();
                for tap in taps {
                    tap.dispatch_key(code, down, modifiers);
                }
            }
            Input::RawModifier { code, down } => {
                let taps: Vec<Arc<ModifierTapEntry>> = lock(&MODIFIER_TAPS).clone();
                for tap in taps {
                    tap.dispatch_raw_modifier(code, down, effective_live_vk_down);
                }
            }
        }
    }
}

fn unhook(hook: HHOOK) {
    if !hook.is_null() {
        // SAFETY: a handle this thread installed.
        unsafe { UnhookWindowsHookEx(hook) };
    }
}

/// A running keybind. Dropping it, or [`Hook::stop`], takes it off the hooks and lets go of push to talk.
pub struct Hook {
    entry: Arc<Entry>,
    stopped: bool,
}

/// Registers a keybind with the shared hooks, starting them if it is the first. `on_change(true)` is called when the
/// whole keybind goes down and `on_change(false)` when it is no longer down, including when the hook stops with it
/// held.
pub fn start(
    shortcut: Vec<Part>,
    on_change: impl Fn(bool) + Send + Sync + 'static,
) -> Result<Hook, &'static str> {
    let entry = Arc::new(Entry::new(shortcut, Box::new(on_change)));
    let mut service = lock(&SERVICE);
    if service.is_none() {
        *service = Some(Service::start()?);
    }
    lock(&ENTRIES).push(entry.clone());
    if let Some(service) = service.as_ref() {
        service.sync_mouse();
    }
    Ok(Hook {
        entry,
        stopped: false,
    })
}

/// [`start`]: Windows binds keys itself, so the name and description the Linux portal shows are not needed.
pub fn start_named(
    name: &str,
    description: &str,
    shortcut: Vec<Part>,
    on_change: impl Fn(bool) + Send + Sync + 'static,
) -> Result<Hook, &'static str> {
    let _ = (name, description);
    start(shortcut, on_change)
}

impl Hook {
    /// The hook reads the keys itself; no desktop gives the keybind another trigger.
    pub fn trigger_description(&self) -> Option<String> {
        None
    }

    /// The keybind changed on the settings page.
    pub fn set_shortcut(&self, shortcut: Vec<Part>) {
        let want_mouse = has_mouse_part(&shortcut);
        let prev = self.entry.want_mouse.swap(want_mouse, Ordering::AcqRel);
        self.entry
            .lone_button
            .store(lone_button_bit(&shortcut), Ordering::Release);
        self.entry.apply(|matcher| matcher.set_shortcut(shortcut));
        refresh_hidden();
        if prev != want_mouse
            && let Some(service) = lock(&SERVICE).as_ref()
        {
            service.sync_mouse();
        }
    }

    /// Opt in (or out) of requiring a non-modifier press to trigger a modifier+main shortcut.
    pub fn set_trigger_on_main(&self, enabled: bool) {
        self.entry.apply(|matcher| {
            matcher.set_trigger_on_main(enabled);
            None
        });
    }

    /// Opt in (or out) of hiding this keybind's button from other apps. It takes effect only while the keybind is a
    /// single middle, X1 or X2 button; a keybind with any keyboard key, or with the setting off, passes every event
    /// on as before. A press that was hidden stays hidden until its release, whatever changes meanwhile.
    pub fn set_hide_mouse_button(&self, hide: bool) {
        self.entry.hide_button.store(hide, Ordering::Release);
        refresh_hidden();
    }

    /// Removes the keybind and releases push to talk.
    pub fn stop(mut self) {
        self.finish();
    }

    fn finish(&mut self) {
        if std::mem::replace(&mut self.stopped, true) {
            return;
        }
        {
            let mut service = lock(&SERVICE);
            lock(&ENTRIES).retain(|entry| !Arc::ptr_eq(entry, &self.entry));
            if service_is_empty() {
                if let Some(service) = service.take() {
                    service.stop();
                }
                WANT_MOUSE.store(false, Ordering::Release);
            } else if let Some(service) = service.as_ref() {
                service.sync_mouse();
            }
        }
        refresh_hidden();
        // Whatever was down is forgotten, and a held push to talk ends.
        self.entry.close();
    }
}

impl Drop for Hook {
    fn drop(&mut self) {
        self.finish();
    }
}

/// An active listener for global raw mouse button transitions (`(native_button_code, down)`).
pub struct MouseTap {
    entry: Arc<MouseTapEntry>,
    stopped: bool,
}

/// Starts listening for global mouse buttons (backed by Windows Raw Input `RIDEV_INPUTSINK` so blocked hooks in
/// other utilities do not hide side buttons during shortcut recording).
pub fn watch_mouse(
    on_button: impl Fn(u32, bool) + Send + Sync + 'static,
) -> Result<MouseTap, &'static str> {
    let entry = Arc::new(MouseTapEntry {
        closed: AtomicBool::new(false),
        on_button: Box::new(on_button),
    });
    let mut service = lock(&SERVICE);
    if service.is_none() {
        *service = Some(Service::start()?);
    }
    lock(&MOUSE_TAPS).push(entry.clone());
    if let Some(service) = service.as_ref() {
        service.sync_mouse();
    }
    Ok(MouseTap {
        entry,
        stopped: false,
    })
}

impl MouseTap {
    pub fn stop(mut self) {
        self.finish();
    }

    fn finish(&mut self) {
        if std::mem::replace(&mut self.stopped, true) {
            return;
        }
        self.entry.closed.store(true, Ordering::Release);
        let mut service = lock(&SERVICE);
        lock(&MOUSE_TAPS).retain(|tap| !Arc::ptr_eq(tap, &self.entry));
        if service_is_empty() {
            if let Some(service) = service.take() {
                service.stop();
            }
            WANT_MOUSE.store(false, Ordering::Release);
        } else if let Some(service) = service.as_ref() {
            service.sync_mouse();
        }
    }
}

impl Drop for MouseTap {
    fn drop(&mut self) {
        self.finish();
    }
}

/// An active listener for global side-specific modifier key transitions (`(vk_code, down)`),
/// with synthetic `AltGr` `VK_LCONTROL` events already filtered out.
pub struct ModifierTap {
    entry: Arc<ModifierTapEntry>,
    stopped: bool,
}

/// Starts listening for global side-specific modifier keys (`160..=165`, `91`, `92`) over the shared
/// `WH_KEYBOARD_LL` hook and Raw Input keyboard sink without requesting the mouse hook.
pub fn watch_modifiers(
    on_modifier: impl Fn(u32, bool) + Send + Sync + 'static,
) -> Result<ModifierTap, &'static str> {
    let entry = Arc::new(ModifierTapEntry::new(Box::new(on_modifier)));
    let mut service = lock(&SERVICE);
    if service.is_none() {
        *service = Some(Service::start()?);
    }
    lock(&MODIFIER_TAPS).push(entry.clone());
    WANT_MODIFIER_TAP.store(true, Ordering::Release);
    Ok(ModifierTap {
        entry,
        stopped: false,
    })
}

impl ModifierTap {
    pub fn stop(mut self) {
        self.finish();
    }

    fn finish(&mut self) {
        if std::mem::replace(&mut self.stopped, true) {
            return;
        }
        self.entry.closed.store(true, Ordering::Release);
        let mut service = lock(&SERVICE);
        {
            let mut taps = lock(&MODIFIER_TAPS);
            taps.retain(|tap| !Arc::ptr_eq(tap, &self.entry));
            WANT_MODIFIER_TAP.store(!taps.is_empty(), Ordering::Release);
        }
        if service_is_empty() {
            if let Some(service) = service.take() {
                service.stop();
            }
            WANT_MOUSE.store(false, Ordering::Release);
            WANT_MODIFIER_TAP.store(false, Ordering::Release);
        }
    }
}

impl Drop for ModifierTap {
    fn drop(&mut self) {
        self.finish();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::matcher::{KEYBOARD_KEY, KEYBOARD_MODIFIER_KEY, MOUSE_BUTTON};
    use std::sync::atomic::AtomicUsize;

    fn entry(shortcut: Vec<Part>) -> (Arc<Entry>, Arc<Mutex<Vec<bool>>>) {
        let log = Arc::new(Mutex::new(Vec::new()));
        let sink = log.clone();
        let entry = Arc::new(Entry::new(
            shortcut,
            Box::new(move |held| sink.lock().unwrap().push(held)),
        ));
        (entry, log)
    }

    #[test]
    fn keyboard_messages_hold_and_release_the_keybind() {
        let (entry, log) = entry(vec![[KEYBOARD_KEY, 162, 1], [KEYBOARD_KEY, 120, 1]]);
        entry.keyboard(WM_KEYDOWN, 162);
        entry.keyboard(WM_SYSKEYDOWN, 120);
        entry.keyboard(WM_SYSKEYUP, 120);
        entry.keyboard(WM_KEYDOWN, 120);
        entry.keyboard(WM_KEYUP, 120);
        entry.keyboard(0x0102, 65); // WM_CHAR is not a key event.
        assert_eq!(*log.lock().unwrap(), [true, false, true, false]);
    }

    #[test]
    fn a_modifier_bounce_under_a_held_key_fires_the_combo_once() {
        let (entry, log) = entry(vec![[KEYBOARD_MODIFIER_KEY, 164, 1], [KEYBOARD_KEY, 67, 1]]);
        entry.keyboard(WM_SYSKEYDOWN, 164);
        entry.keyboard(WM_SYSKEYDOWN, 67);
        entry.keyboard(WM_SYSKEYUP, 164);
        entry.keyboard(WM_SYSKEYDOWN, 164);
        entry.keyboard(WM_SYSKEYUP, 67);
        assert_eq!(*log.lock().unwrap(), [true, false]);
    }

    #[test]
    fn auto_repeat_of_the_main_key_does_not_fire_again() {
        let (entry, log) = entry(vec![[KEYBOARD_MODIFIER_KEY, 164, 1], [KEYBOARD_KEY, 67, 1]]);
        entry.keyboard(WM_SYSKEYDOWN, 164);
        for _ in 0..4 {
            entry.keyboard(WM_SYSKEYDOWN, 67);
        }
        assert_eq!(*log.lock().unwrap(), [true]);
    }

    #[test]
    fn a_modifier_only_keybind_is_held_with_its_modifier() {
        let (entry, log) = entry(vec![[KEYBOARD_MODIFIER_KEY, 164, 1]]);
        entry.keyboard(WM_SYSKEYDOWN, 164);
        entry.keyboard(WM_SYSKEYUP, 164);
        entry.keyboard(WM_SYSKEYDOWN, 164);
        entry.keyboard(WM_SYSKEYUP, 164);
        assert_eq!(*log.lock().unwrap(), [true, false, true, false]);
    }

    #[test]
    fn mouse_messages_map_to_native_button_numbers_and_skip_the_primary() {
        assert_eq!(mouse_event(WM_RBUTTONDOWN, 0), Some((1, true)));
        assert_eq!(mouse_event(WM_MBUTTONUP, 0), Some((2, false)));
        assert_eq!(mouse_event(WM_XBUTTONDOWN, 1 << 16), Some((3, true)));
        assert_eq!(mouse_event(WM_XBUTTONUP, 2 << 16), Some((4, false)));
        assert_eq!(mouse_event(WM_XBUTTONDOWN, 3 << 16), None);
        // WM_LBUTTONDOWN and WM_MOUSEMOVE are not buttons we use.
        assert_eq!(mouse_event(0x0201, 0), None);
        assert_eq!(mouse_event(0x0200, 0), None);

        let (entry, log) = entry(vec![[MOUSE_BUTTON, 3, 1]]);
        entry.dispatch(Input::Button {
            code: 3,
            down: true,
        });
        entry.dispatch(Input::Button {
            code: 3,
            down: false,
        });
        entry.dispatch(Input::Button {
            code: 1,
            down: true,
        });
        assert_eq!(*log.lock().unwrap(), [true, false]);
    }

    /// A mouse move is by far the most frequent event: it must produce no input for the queue at all.
    #[test]
    fn a_mouse_move_and_the_left_button_queue_nothing() {
        const WM_MOUSEMOVE: u32 = 0x0200;
        const WM_LBUTTONDOWN: u32 = 0x0201;
        const WM_MOUSEWHEEL: u32 = 0x020A;
        for message in [WM_MOUSEMOVE, WM_LBUTTONDOWN, WM_MOUSEWHEEL, 0] {
            assert_eq!(mouse_event(message, 0), None);
            assert_eq!(mouse_event(message, u32::MAX), None);
        }
    }

    #[test]
    fn key_messages_are_down_up_or_ignored() {
        assert_eq!(key_event(WM_KEYDOWN), Some(true));
        assert_eq!(key_event(WM_SYSKEYDOWN), Some(true));
        assert_eq!(key_event(WM_KEYUP), Some(false));
        assert_eq!(key_event(WM_SYSKEYUP), Some(false));
        assert_eq!(key_event(0x0102), None);
    }

    #[test]
    fn inputs_survive_the_trip_through_the_ring() {
        let inputs = [
            Input::Key {
                code: 0x7B,
                down: true,
                modifiers: 0x7FF,
            },
            Input::Key {
                code: 1,
                down: false,
                modifiers: 0,
            },
            Input::Button {
                code: 4,
                down: true,
            },
            Input::Button {
                code: 2,
                down: false,
            },
        ];
        let ring = Ring::new();
        for input in inputs {
            assert!(ring.push(input));
        }
        for input in inputs {
            assert_eq!(ring.pop(), Some(input));
        }
        assert_eq!(ring.pop(), None);
    }

    #[test]
    fn a_full_ring_drops_the_event_and_says_so_without_waiting() {
        let ring = Ring::new();
        let input = Input::Button {
            code: 3,
            down: true,
        };
        for _ in 0..RING_SLOTS {
            assert!(ring.push(input));
        }
        assert!(!ring.take_overflow());
        assert!(!ring.push(input), "no room: dropped, not blocked");
        assert!(ring.take_overflow());
        assert!(!ring.take_overflow(), "the flag is taken once");
        // The consumer frees a slot and the producer goes on.
        assert!(ring.pop().is_some());
        assert!(ring.push(input));
        ring.clear();
        assert_eq!(ring.pop(), None);
    }

    #[test]
    fn the_ring_keeps_order_across_many_wraps() {
        let ring = Ring::new();
        for round in 0..(RING_SLOTS as u32 * 3) {
            let down = round % 2 == 0;
            assert!(ring.push(Input::Button { code: 3, down }));
            assert_eq!(ring.pop(), Some(Input::Button { code: 3, down }));
        }
    }

    #[test]
    fn a_modifier_that_is_no_longer_down_is_let_go_but_a_held_one_stays() {
        let (entry, log) = entry(vec![[KEYBOARD_KEY, 162, 1], [KEYBOARD_KEY, 120, 1]]);
        entry.dispatch(Input::Key {
            code: 162,
            down: true,
            modifiers: modifier_bit(162).unwrap(),
        });
        entry.dispatch(Input::Key {
            code: 120,
            down: true,
            modifiers: modifier_bit(162).unwrap(),
        });
        assert_eq!(*log.lock().unwrap(), [true]);
        // Control was let go while a game swallowed the key up: the next key event shows it is not down any more,
        // releasing the held combo immediately, and a new press of F9 no longer finds Control held.
        entry.dispatch(Input::Key {
            code: 65,
            down: true,
            modifiers: 0,
        });
        assert_eq!(*log.lock().unwrap(), [true, false]);
        for down in [false, true] {
            entry.dispatch(Input::Key {
                code: 120,
                down,
                modifiers: 0,
            });
        }
        assert_eq!(*log.lock().unwrap(), [true, false]);
    }

    #[test]
    fn the_modifier_mask_has_a_bit_per_modifier() {
        assert_eq!(modifier_mask(|_| false), 0);
        assert_eq!(modifier_mask(|_| true), (1 << MODIFIER_VKS.len()) - 1);
        assert_eq!(modifier_mask(|vk| vk == 162), modifier_bit(162).unwrap());
        assert!(modifier_bit(65).is_none());
        for vk in MODIFIER_VKS {
            assert!(is_modifier_vk(vk));
        }
    }

    #[test]
    fn the_mouse_hook_is_wanted_only_while_a_keybind_has_a_button() {
        let (keyboard, _) = entry(vec![[KEYBOARD_KEY, 135, 1]]);
        let (mouse, _) = entry(vec![[MOUSE_BUTTON, 3, 1]]);
        assert!(!mouse_wanted(&[]));
        assert!(!mouse_wanted(std::slice::from_ref(&keyboard)));
        assert!(mouse_wanted(&[keyboard.clone(), mouse.clone()]));
        mouse.want_mouse.store(false, Ordering::Release);
        assert!(!mouse_wanted(&[keyboard, mouse]));
    }

    #[test]
    fn a_closed_entry_never_fires_again() {
        let (entry, log) = entry(vec![[KEYBOARD_KEY, 135, 1]]);
        entry.keyboard(WM_KEYDOWN, 135);
        entry.close();
        entry.keyboard(WM_KEYDOWN, 135);
        entry.keyboard(WM_KEYUP, 135);
        assert_eq!(*log.lock().unwrap(), [true, false]);
    }

    fn hide_state(hidden: u32) -> Swallow {
        let swallow = Swallow::new();
        swallow.hidden.store(hidden, Ordering::Release);
        swallow
    }

    const X1: u32 = 1 << 16;
    const X2: u32 = 2 << 16;

    #[test]
    fn a_hidden_button_is_swallowed_down_and_up_and_still_reaches_the_keybind() {
        let swallow = hide_state(1 << 3);
        assert_eq!(
            on_mouse(&swallow, WM_XBUTTONDOWN, X1),
            Some((
                Input::Button {
                    code: 3,
                    down: true
                },
                true
            ))
        );
        assert_eq!(
            on_mouse(&swallow, WM_XBUTTONUP, X1),
            Some((
                Input::Button {
                    code: 3,
                    down: false
                },
                true
            ))
        );
        // Both ends are used up: a second press is decided afresh.
        assert_eq!(swallow.pending.load(Ordering::Acquire), 0);
    }

    #[test]
    fn an_up_is_still_swallowed_after_the_setting_is_turned_off_mid_press() {
        let swallow = hide_state(1 << 3);
        assert!(on_mouse(&swallow, WM_XBUTTONDOWN, X1).unwrap().1);
        swallow.hidden.store(0, Ordering::Release);
        assert!(on_mouse(&swallow, WM_XBUTTONUP, X1).unwrap().1);
        // Now the setting is off for good.
        assert!(!on_mouse(&swallow, WM_XBUTTONDOWN, X1).unwrap().1);
        assert!(!on_mouse(&swallow, WM_XBUTTONUP, X1).unwrap().1);
    }

    #[test]
    fn a_press_that_began_unhidden_ends_unhidden() {
        let swallow = hide_state(0);
        assert!(!on_mouse(&swallow, WM_XBUTTONDOWN, X1).unwrap().1);
        swallow.hidden.store(1 << 3, Ordering::Release);
        assert!(
            !on_mouse(&swallow, WM_XBUTTONUP, X1).unwrap().1,
            "the app saw the down, so it sees the up"
        );
    }

    #[test]
    fn everything_passes_through_with_the_setting_off() {
        let swallow = hide_state(0);
        for (message, data) in [
            (WM_XBUTTONDOWN, X1),
            (WM_XBUTTONUP, X1),
            (WM_XBUTTONDOWN, X2),
            (WM_XBUTTONUP, X2),
            (WM_MBUTTONDOWN, 0),
            (WM_MBUTTONUP, 0),
            (WM_RBUTTONDOWN, 0),
            (WM_RBUTTONUP, 0),
        ] {
            assert!(!on_mouse(&swallow, message, data).unwrap().1);
        }
        // A move and the left button are not queued, and never swallowed.
        assert_eq!(on_mouse(&swallow, 0x0200, 0), None);
        assert_eq!(on_mouse(&swallow, 0x0201, 0), None);
    }

    #[test]
    fn only_the_hidden_button_is_swallowed_and_each_button_is_tracked_alone() {
        let swallow = hide_state(1 << 3);
        assert!(on_mouse(&swallow, WM_XBUTTONDOWN, X1).unwrap().1);
        assert!(!on_mouse(&swallow, WM_XBUTTONDOWN, X2).unwrap().1);
        assert!(!on_mouse(&swallow, WM_MBUTTONDOWN, 0).unwrap().1);
        assert!(!on_mouse(&swallow, WM_XBUTTONUP, X2).unwrap().1);
        assert!(!on_mouse(&swallow, WM_MBUTTONUP, 0).unwrap().1);
        assert!(on_mouse(&swallow, WM_XBUTTONUP, X1).unwrap().1);
    }

    #[test]
    fn only_a_lone_middle_or_side_button_can_be_hidden() {
        assert_eq!(lone_button_bit(&[[MOUSE_BUTTON, 2, 1]]), 1 << 2);
        assert_eq!(lone_button_bit(&[[MOUSE_BUTTON, 3, 1]]), 1 << 3);
        assert_eq!(lone_button_bit(&[[MOUSE_BUTTON, 4, 1]]), 1 << 4);
        // Right click is never taken from other apps; there is no keybind of nothing.
        assert_eq!(lone_button_bit(&[[MOUSE_BUTTON, 1, 1]]), 0);
        assert_eq!(lone_button_bit(&[]), 0);
        // With a keyboard key in the shortcut, in either order, nothing is hidden.
        assert_eq!(
            lone_button_bit(&[[KEYBOARD_KEY, 162, 1], [MOUSE_BUTTON, 3, 1]]),
            0
        );
        assert_eq!(
            lone_button_bit(&[[MOUSE_BUTTON, 3, 1], [KEYBOARD_MODIFIER_KEY, 164, 1]]),
            0
        );
        assert_eq!(lone_button_bit(&[[KEYBOARD_KEY, 120, 1]]), 0);
    }

    #[test]
    fn the_setting_hides_a_button_only_for_a_lone_button_shortcut() {
        let (lone, _) = entry(vec![[MOUSE_BUTTON, 3, 1]]);
        let (combo, _) = entry(vec![[KEYBOARD_KEY, 162, 1], [MOUSE_BUTTON, 4, 1]]);
        let (key, _) = entry(vec![[KEYBOARD_KEY, 120, 1]]);
        let all = [lone.clone(), combo.clone(), key.clone()];
        assert_eq!(hidden_bits(&all), 0, "off by default");
        for entry in &all {
            entry.hide_button.store(true, Ordering::Release);
        }
        assert_eq!(
            hidden_bits(&all),
            1 << 3,
            "the combo and the key stay visible"
        );
        lone.hide_button.store(false, Ordering::Release);
        assert_eq!(hidden_bits(&all), 0);
        // A shortcut that gains a key stops hiding at once.
        lone.hide_button.store(true, Ordering::Release);
        lone.lone_button.store(
            lone_button_bit(&[[KEYBOARD_KEY, 162, 1], [MOUSE_BUTTON, 3, 1]]),
            Ordering::Release,
        );
        assert_eq!(hidden_bits(&all), 0);
    }

    #[test]
    fn raw_mouse_flags_map_right_middle_and_side_buttons_and_ignore_left_and_moves() {
        let collect = |flags: u16| -> Vec<(u32, bool)> {
            let (events, count) = raw_mouse_events(flags);
            events[..count].iter().flatten().copied().collect()
        };
        assert!(collect(0).is_empty());
        assert!(collect(0x0003).is_empty()); // RI_MOUSE_LEFT_BUTTON_DOWN | UP
        assert_eq!(collect(RI_MOUSE_RIGHT_BUTTON_DOWN as u16), [(1, true)]);
        assert_eq!(collect(RI_MOUSE_MIDDLE_BUTTON_UP as u16), [(2, false)]);
        assert_eq!(collect(RI_MOUSE_BUTTON_4_DOWN as u16), [(3, true)]);
        assert_eq!(collect(RI_MOUSE_BUTTON_4_UP as u16), [(3, false)]);
        assert_eq!(collect(RI_MOUSE_BUTTON_5_DOWN as u16), [(4, true)]);
        assert_eq!(collect(RI_MOUSE_BUTTON_5_UP as u16), [(4, false)]);
        assert_eq!(
            collect((RI_MOUSE_BUTTON_4_DOWN | RI_MOUSE_BUTTON_5_UP) as u16),
            [(3, true), (4, false)]
        );
    }

    #[test]
    fn mouse_hook_skips_physical_submit_when_raw_input_is_active_but_keeps_swallow_and_injected() {
        assert!(!should_submit_from_hook(true, 0));
        assert!(should_submit_from_hook(true, LLMHF_INJECTED));
        assert!(should_submit_from_hook(true, LLMHF_LOWER_IL_INJECTED));
        assert!(should_submit_from_hook(false, 0));
    }

    static TEST_SERVICE_LOCK: Mutex<()> = Mutex::new(());

    /// The hooks share one thread, a second keybind runs beside the first with its own state, and stopping removes the
    /// keybind and lets go of a held one. No input is sent: it only watches the system, and the callbacks keep nothing,
    /// so running this beside a person typing is harmless.
    #[test]
    fn hooks_run_side_by_side_and_stop_releases_push_to_talk() {
        let _guard = TEST_SERVICE_LOCK.lock().unwrap();
        let changes = Arc::new(AtomicUsize::new(0));
        let held = Arc::new(Mutex::new(false));
        let (count, state) = (changes.clone(), held.clone());
        let hook = start(vec![[KEYBOARD_KEY, 135, 1]], move |now| {
            count.fetch_add(1, Ordering::SeqCst);
            *state.lock().unwrap() = now;
        })
        .expect("the hook installs");
        let other_changes = Arc::new(AtomicUsize::new(0));
        let counted = other_changes.clone();
        let second = start(vec![[KEYBOARD_KEY, 136, 1]], move |_| {
            counted.fetch_add(1, Ordering::SeqCst);
        })
        .expect("a second hook runs beside the first");

        // Stand in for the callback seeing F24 go down: only the hook that watches it changes.
        hook.entry.keyboard(WM_KEYDOWN, 135);
        assert!(*held.lock().unwrap());
        assert_eq!(other_changes.load(Ordering::SeqCst), 0);
        hook.stop();
        assert!(!*held.lock().unwrap(), "stopping released push to talk");
        assert_eq!(changes.load(Ordering::SeqCst), 2);
        second.stop();

        // And it can start again.
        start(Vec::new(), |_| {})
            .expect("a fresh start works")
            .stop();
    }

    #[test]
    fn mouse_hook_installs_only_for_mouse_bindings() {
        use std::time::{Duration, Instant};
        let _guard = TEST_SERVICE_LOCK.lock().unwrap();

        let wait_mouse = |expected: bool| {
            let deadline = Instant::now() + Duration::from_secs(1);
            while MOUSE_INSTALLED.load(Ordering::Acquire) != expected && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(5));
            }
            assert_eq!(MOUSE_INSTALLED.load(Ordering::Acquire), expected);
        };

        assert!(!has_mouse_part(&[]));
        assert!(!has_mouse_part(&[[KEYBOARD_KEY, 162, 1]]));
        assert!(has_mouse_part(&[[MOUSE_BUTTON, 3, 1]]));

        let hook = start(vec![[KEYBOARD_KEY, 135, 1]], |_| {}).expect("keyboard hook installs");
        assert!(
            !hook.entry.want_mouse.load(Ordering::Acquire),
            "keyboard-only binding must not request WH_MOUSE_LL"
        );
        wait_mouse(false);

        hook.set_shortcut(vec![[MOUSE_BUTTON, 3, 1]]);
        assert!(hook.entry.want_mouse.load(Ordering::Acquire));
        wait_mouse(true);

        // A second keybind on the same thread does not add a hook of its own, and the mouse hook stays while either
        // keybind needs it.
        let other = start(vec![[MOUSE_BUTTON, 4, 1]], |_| {}).expect("a second keybind");
        wait_mouse(true);
        hook.set_shortcut(vec![[KEYBOARD_KEY, 136, 1]]);
        wait_mouse(true);
        other.set_shortcut(vec![[KEYBOARD_KEY, 137, 1]]);
        wait_mouse(false);

        other.stop();
        hook.stop();
    }

    #[test]
    fn watch_mouse_installs_raw_mouse_listener_and_stops_cleanly() {
        use std::time::{Duration, Instant};
        let _guard = TEST_SERVICE_LOCK.lock().unwrap();

        let received = Arc::new(Mutex::new(Vec::new()));
        let log = received.clone();
        let tap = watch_mouse(move |code, down| log.lock().unwrap().push((code, down)))
            .expect("raw mouse tap starts");

        let deadline = Instant::now() + Duration::from_secs(1);
        while !RAW_MOUSE_ACTIVE.load(Ordering::Acquire) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(
            RAW_MOUSE_ACTIVE.load(Ordering::Acquire),
            "Raw Input mouse sink did not become active"
        );
        assert!(MOUSE_INSTALLED.load(Ordering::Acquire));

        let hook = start(vec![[KEYBOARD_KEY, 135, 1]], |_| {}).expect("keyboard hook starts");
        tap.stop();

        let deadline = Instant::now() + Duration::from_secs(1);
        while (MOUSE_INSTALLED.load(Ordering::Acquire) || RAW_MOUSE_ACTIVE.load(Ordering::Acquire))
            && Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(!RAW_MOUSE_ACTIVE.load(Ordering::Acquire));
        assert!(!MOUSE_INSTALLED.load(Ordering::Acquire));

        hook.stop();
        assert!(received.lock().unwrap().is_empty());
    }

    /// The hook thread has to be scheduled at once for every mouse move of the desktop, so it runs at the highest
    /// priority, and the worker above normal.
    #[test]
    fn the_hook_thread_runs_at_the_highest_priority() {
        use windows_sys::Win32::System::Threading::{
            GetThreadPriority, OpenThread, THREAD_QUERY_LIMITED_INFORMATION,
        };
        let _guard = TEST_SERVICE_LOCK.lock().unwrap();
        let hook = start(vec![[KEYBOARD_KEY, 135, 1]], |_| {}).expect("the hook installs");
        let id = lock(&SERVICE)
            .as_ref()
            .map(|service| service.hook_thread_id)
            .expect("a running service");
        // SAFETY: a query-only handle to a thread of this process, closed right after.
        unsafe {
            let handle = OpenThread(THREAD_QUERY_LIMITED_INFORMATION, 0, id);
            assert!(!handle.is_null());
            assert_eq!(GetThreadPriority(handle), THREAD_PRIORITY_TIME_CRITICAL);
            CloseHandle(handle);
        }
        hook.stop();
    }

    #[test]
    fn raw_browser_keys_filter_and_dedup_injected_vs_hardware() {
        assert_eq!(raw_browser_key_event(VK_BROWSER_BACK, 0), Some((0xA6, true)));
        assert_eq!(
            raw_browser_key_event(VK_BROWSER_FORWARD, RI_KEY_BREAK as u16),
            Some((0xA7, false))
        );
        assert_eq!(raw_browser_key_event(b'A' as u16, 0), None);

        // Normal keys always go through WH_KEYBOARD_LL even when raw keyboard sink is active.
        assert!(should_submit_browser_key_from_hook(true, b'A' as u32, 0));
        // Hardware VK_BROWSER_BACK/FORWARD (including LLKHF_EXTENDED = 1) skipped on WH_KEYBOARD_LL
        // when raw sink is active, while injected events (LLKHF_INJECTED = 16) and inactive fallback pass.
        assert!(!should_submit_browser_key_from_hook(true, 0xA6, 0));
        assert!(!should_submit_browser_key_from_hook(true, 0xA6, 1));
        assert!(should_submit_browser_key_from_hook(true, 0xA6, LLKHF_INJECTED));
        assert!(should_submit_browser_key_from_hook(false, 0xA7, 0));
    }

    #[test]
    fn prune_stale_keys_drops_stuck_non_modifier_so_alt_alone_cannot_fire() {
        const ALT: u32 = 164;
        const KEY_C: u32 = 67;
        let (entry, log) = entry(vec![
            [crate::matcher::KEYBOARD_MODIFIER_KEY, ALT, 1],
            [KEYBOARD_KEY, KEY_C, 1],
        ]);
        // Simulate a missed key-up on C (`KEY_C` remains in `matcher.keys`, while OS reports it up).
        entry.keyboard(WM_KEYDOWN, KEY_C);
        entry.prune_stale_keys_with(Some(ALT), modifier_mask(|vk| vk == ALT).into(), |_| false);
        entry.keyboard(WM_KEYDOWN, ALT);
        assert!(log.lock().unwrap().is_empty());
        assert_eq!(entry.state.lock().unwrap().matcher.held_keys(), &[ALT]);
    }

    #[test]
    fn altgr_synthetic_lctrl_is_filtered_while_physical_lctrl_passes() {
        assert!(is_altgr_synthetic_lctrl(VK_LCONTROL, 0x021D));
        assert!(!is_altgr_synthetic_lctrl(VK_LCONTROL, 0x001D));
        assert!(!is_altgr_synthetic_lctrl(VK_LCONTROL, 0x0000));
        assert!(!is_altgr_synthetic_lctrl(VK_RCONTROL, 0x021D));
        assert!(!is_altgr_synthetic_lctrl(VK_RMENU, 0x0238));

        // AltGr pressed alone: synthetic VK_LCONTROL is dropped and masked from async/queued reads.
        let state = AltGrState::new();
        assert!(!state.observe_hook_key(VK_LCONTROL, 0x021D, true, true));
        assert!(state.observe_hook_key(VK_RMENU, 0x0038, true, true));
        let os_altgr_down = |vk| matches!(vk, VK_CONTROL | VK_LCONTROL | 18 | VK_RMENU);
        assert!(!state.effective_vk_down(VK_LCONTROL, os_altgr_down));
        assert!(!state.effective_vk_down(VK_CONTROL, os_altgr_down));
        assert!(state.effective_vk_down(VK_RMENU, os_altgr_down));
        assert!(state.lctrl_suppressed_queued(true));

        // Release AltGr: queued read for the just-dispatched AltGr keystroke still suppresses LCtrl.
        assert!(!state.observe_hook_key(VK_LCONTROL, 0x021D, false, false));
        assert!(state.observe_hook_key(VK_RMENU, 0x0038, false, false));
        assert!(!state.lctrl_suppressed_async());
        assert!(state.lctrl_suppressed_queued(true));
        assert!(!state.lctrl_suppressed_queued(false));

        // Real physical Left Ctrl + AltGr: both keys pass and stay active.
        assert!(state.observe_hook_key(VK_LCONTROL, 0x001D, true, true));
        assert!(!state.observe_hook_key(VK_LCONTROL, 0x021D, true, true));
        assert!(state.observe_hook_key(VK_RMENU, 0x0038, true, true));
        assert!(state.effective_vk_down(VK_LCONTROL, os_altgr_down));
        assert!(state.effective_vk_down(VK_CONTROL, os_altgr_down));
        assert!(state.effective_vk_down(VK_RMENU, os_altgr_down));
        assert!(!state.lctrl_suppressed_queued(true));

        // Releasing physical Left Ctrl while still holding AltGr suppresses the remaining synthetic LCtrl.
        assert!(state.observe_hook_key(VK_LCONTROL, 0x001D, false, true));
        assert!(!state.effective_vk_down(VK_LCONTROL, os_altgr_down));
        assert!(state.lctrl_suppressed_queued(true));
        // Right Ctrl pressed alongside AltGr keeps generic VK_CONTROL active.
        assert!(state.effective_vk_down(VK_CONTROL, |vk| vk == VK_RCONTROL || os_altgr_down(vk)));

        // AltGr first, then physical Left Ctrl pressed while AltGr is held.
        state.reset();
        assert!(!state.observe_hook_key(VK_LCONTROL, 0x021D, true, true));
        assert!(state.observe_hook_key(VK_RMENU, 0x0038, true, true));
        assert!(!state.effective_vk_down(VK_LCONTROL, os_altgr_down));
        assert!(state.observe_hook_key(VK_LCONTROL, 0x001D, true, true));
        assert!(state.effective_vk_down(VK_LCONTROL, os_altgr_down));

        // Stale physical/synthetic state clears when OS reports VK_LCONTROL is no longer down.
        assert!(state.observe_hook_key(65, 0x001E, true, false));
        assert!(!state.lctrl_suppressed_async());
    }

    #[test]
    fn resolve_side_modifiers_distinguishes_sides_and_suppresses_altgr() {
        // Right Ctrl + Right Shift.
        assert_eq!(
            resolve_side_modifiers(
                true,
                true,
                false,
                false,
                |vk| matches!(vk, VK_RCONTROL | VK_RSHIFT),
                false,
            ),
            vec![VK_RCONTROL, VK_RSHIFT]
        );
        // Both shifts held at once.
        assert_eq!(
            resolve_side_modifiers(
                false,
                true,
                false,
                false,
                |vk| matches!(vk, VK_LSHIFT | VK_RSHIFT),
                false,
            ),
            vec![VK_LSHIFT, VK_RSHIFT]
        );
        // Right Win.
        assert_eq!(
            resolve_side_modifiers(false, false, false, true, |vk| vk == VK_RWIN, false),
            vec![VK_RWIN]
        );
        // AltGr: control=true from synthetic VK_LCONTROL is suppressed, leaving only VK_RMENU.
        assert_eq!(
            resolve_side_modifiers(
                true,
                false,
                true,
                false,
                |vk| matches!(vk, VK_LCONTROL | VK_RMENU),
                true,
            ),
            vec![VK_RMENU]
        );
        // Synthetic generic modifiers with no side key down fall back to left codes.
        assert_eq!(
            resolve_side_modifiers(true, true, true, true, |_| false, false),
            vec![VK_LCONTROL, VK_LSHIFT, VK_LMENU, VK_LWIN]
        );
    }

    #[test]
    fn modifier_tap_dedups_repeats_tracks_both_sides_and_prunes_stale() {
        let log = Arc::new(Mutex::new(Vec::new()));
        let sink = log.clone();
        let tap = ModifierTapEntry::new(Box::new(move |code, down| {
            sink.lock().unwrap().push((code, down));
        }));

        let lshift = modifier_bit(VK_LSHIFT).unwrap();
        let rshift = modifier_bit(VK_RSHIFT).unwrap();
        tap.dispatch_key(VK_LSHIFT, true, lshift);
        // Auto-repeat is suppressed.
        tap.dispatch_key(VK_LSHIFT, true, lshift);
        // Pressing Right Shift while Left Shift stays held is forwarded.
        tap.dispatch_key(VK_RSHIFT, true, lshift | rshift);
        // Releasing Left Shift while Right Shift stays held.
        tap.dispatch_key(VK_LSHIFT, false, rshift);
        // Missed release of Right Shift is pruned on the next key event.
        tap.dispatch_key(65, true, 0);
        // Release without a prior down is still forwarded so pre-recorded modifiers finalize cleanly.
        tap.dispatch_key(VK_RCONTROL, false, 0);

        assert_eq!(
            *log.lock().unwrap(),
            vec![
                (VK_LSHIFT, true),
                (VK_RSHIFT, true),
                (VK_LSHIFT, false),
                (VK_RSHIFT, false),
                (VK_RCONTROL, false),
            ]
        );

        // Overflow releases all currently held modifiers.
        log.lock().unwrap().clear();
        tap.dispatch_key(VK_RCONTROL, true, modifier_bit(VK_RCONTROL).unwrap());
        tap.release_all();
        assert_eq!(
            *log.lock().unwrap(),
            vec![(VK_RCONTROL, true), (VK_RCONTROL, false)]
        );
    }

    #[test]
    fn watch_modifiers_runs_without_installing_mouse_hook() {
        let _guard = TEST_SERVICE_LOCK.lock().unwrap();
        assert!(!WANT_MODIFIER_TAP.load(Ordering::Acquire));
        let tap = watch_modifiers(|_, _| {}).expect("modifier tap starts");
        assert!(WANT_MODIFIER_TAP.load(Ordering::Acquire));
        assert!(!MOUSE_INSTALLED.load(Ordering::Acquire));
        assert!(!RAW_MOUSE_ACTIVE.load(Ordering::Acquire));
        tap.stop();
        assert!(!WANT_MODIFIER_TAP.load(Ordering::Acquire));
        assert!(lock(&SERVICE).is_none());
    }

    #[test]
    fn raw_modifier_key_event_maps_sides_and_filters_fake_packets() {
        let shift_map = |code| if code == 0x36 { VK_RSHIFT } else { VK_LSHIFT };
        assert_eq!(
            raw_modifier_key_event(16, 0x2A, 0, shift_map),
            Some((VK_LSHIFT, true))
        );
        assert_eq!(
            raw_modifier_key_event(16, 0x36, 0, shift_map),
            Some((VK_RSHIFT, true))
        );
        assert_eq!(
            raw_modifier_key_event(16, 0x36, RI_KEY_BREAK as u16, shift_map),
            Some((VK_RSHIFT, false))
        );
        assert_eq!(
            raw_modifier_key_event(17, 0x1D, 0, shift_map),
            Some((VK_LCONTROL, true))
        );
        assert_eq!(
            raw_modifier_key_event(17, 0x1D, RI_KEY_E0 as u16, shift_map),
            Some((VK_RCONTROL, true))
        );
        assert_eq!(
            raw_modifier_key_event(18, 0x38, 0, shift_map),
            Some((VK_LMENU, true))
        );
        assert_eq!(
            raw_modifier_key_event(18, 0x38, (RI_KEY_E0 | RI_KEY_BREAK) as u16, shift_map),
            Some((VK_RMENU, false))
        );
        assert_eq!(
            raw_modifier_key_event(91, 0x5B, RI_KEY_E0 as u16, shift_map),
            Some((VK_LWIN, true))
        );
        assert_eq!(
            raw_modifier_key_event(92, 0x5C, RI_KEY_E0 as u16, shift_map),
            Some((VK_RWIN, true))
        );
        // Already side-specific VKs pass through.
        assert_eq!(
            raw_modifier_key_event(165, 0x38, RI_KEY_E0 as u16, shift_map),
            Some((VK_RMENU, true))
        );
        // Fake NumLock shift prefix, Pause E1 prefix, synthetic AltGr scan code, and normal keys are ignored.
        assert_eq!(raw_modifier_key_event(0xFF, 0x2A, 0, shift_map), None);
        assert_eq!(
            raw_modifier_key_event(17, 0x1D, RI_KEY_E1 as u16, shift_map),
            None
        );
        assert_eq!(raw_modifier_key_event(17, 0x021D, 0, shift_map), None);
        assert_eq!(raw_modifier_key_event(b'A' as u16, 0x1E, 0, shift_map), None);
    }

    #[test]
    fn raw_modifier_ring_encoding_does_not_collide_with_full_modifier_mask() {
        let ring = Ring::new();
        let samples = [
            Input::Key {
                code: VK_RSHIFT,
                down: true,
                modifiers: u16::MAX,
            },
            Input::RawModifier {
                code: VK_RSHIFT,
                down: true,
            },
            Input::RawModifier {
                code: VK_RCONTROL,
                down: false,
            },
            Input::Button {
                code: 3,
                down: true,
            },
        ];
        for item in samples {
            assert!(ring.push(item));
        }
        for item in samples {
            assert_eq!(ring.pop(), Some(item));
        }
        assert_eq!(ring.pop(), None);
    }

    #[test]
    fn raw_modifier_tap_works_without_hook_dedups_with_hook_and_skips_remapped() {
        let log = Arc::new(Mutex::new(Vec::new()));
        let sink = log.clone();
        let tap = ModifierTapEntry::new(Box::new(move |code, down| {
            sink.lock().unwrap().push((code, down));
        }));

        // Pure Raw Input delivery (e.g. WH_KEYBOARD_LL blocked/evicted), including simultaneous both shifts.
        tap.dispatch_raw_modifier(VK_LSHIFT, true, |vk| vk == VK_LSHIFT);
        tap.dispatch_raw_modifier(VK_LSHIFT, true, |vk| vk == VK_LSHIFT);
        tap.dispatch_raw_modifier(VK_RSHIFT, true, |vk| matches!(vk, VK_LSHIFT | VK_RSHIFT));
        // Duplicate WH_KEYBOARD_LL notification for an already-down Raw Input key is ignored.
        let both = modifier_bit(VK_LSHIFT).unwrap() | modifier_bit(VK_RSHIFT).unwrap();
        tap.dispatch_key(VK_RSHIFT, true, both);
        // Hook release clears the bit so the following Raw Input release does not emit a duplicate.
        tap.dispatch_key(VK_LSHIFT, false, modifier_bit(VK_RSHIFT).unwrap());
        tap.dispatch_raw_modifier(VK_LSHIFT, false, |_| false);
        tap.dispatch_raw_modifier(VK_RSHIFT, false, |_| false);
        // Swallowed/remapped or lagging down is skipped, while its release fires once so a window-recorded
        // modifier cannot stick.
        tap.dispatch_raw_modifier(VK_RCONTROL, true, |_| false);
        tap.dispatch_raw_modifier(VK_RCONTROL, false, |_| false);
        tap.dispatch_raw_modifier(VK_RCONTROL, false, |_| false);

        assert_eq!(
            *log.lock().unwrap(),
            vec![
                (VK_LSHIFT, true),
                (VK_RSHIFT, true),
                (VK_LSHIFT, false),
                (VK_RSHIFT, false),
                (VK_RCONTROL, false),
            ]
        );
    }

    #[test]
    fn generic_modifier_injection_is_not_prematurely_pruned() {
        let log = Arc::new(Mutex::new(Vec::new()));
        let sink = log.clone();
        let tap = ModifierTapEntry::new(Box::new(move |code, down| {
            sink.lock().unwrap().push((code, down));
        }));

        let generic_shift = modifier_bit(VK_SHIFT).unwrap();
        tap.dispatch_key(VK_SHIFT, true, 0);
        // Next key sees only generic VK_SHIFT bit (no side-specific VK_LSHIFT bit): keep VK_LSHIFT held.
        tap.dispatch_key(65, true, generic_shift);
        // If only VK_RSHIFT is down alongside generic VK_SHIFT, stale VK_LSHIFT is pruned.
        tap.dispatch_key(
            65,
            false,
            generic_shift | modifier_bit(VK_RSHIFT).unwrap(),
        );
        assert_eq!(
            *log.lock().unwrap(),
            vec![(VK_LSHIFT, true), (VK_LSHIFT, false)]
        );
    }

    #[test]
    fn modifier_tap_forwards_caps_lock_without_marking_it_a_modifier() {
        assert!(!is_modifier_vk(VK_CAPITAL));
        assert_eq!(record_modifier_vk(VK_CAPITAL), Some(VK_CAPITAL));
        assert_eq!(
            raw_modifier_key_event(VK_CAPITAL as u16, 0x3A, 0, |_| VK_LSHIFT),
            Some((VK_CAPITAL, true))
        );
        assert_eq!(
            raw_modifier_key_event(VK_CAPITAL as u16, 0x3A, RI_KEY_BREAK as u16, |_| VK_LSHIFT),
            Some((VK_CAPITAL, false))
        );

        let log = Arc::new(Mutex::new(Vec::new()));
        let sink = log.clone();
        let tap = ModifierTapEntry::new(Box::new(move |code, down| {
            sink.lock().unwrap().push((code, down));
        }));

        // Raw Input + duplicate WH_KEYBOARD_LL press deduplicate cleanly.
        tap.dispatch_raw_modifier(VK_CAPITAL, true, |vk| vk == VK_CAPITAL);
        tap.dispatch_key(VK_CAPITAL, true, 0);
        // Pressing another non-modifier key while Caps Lock is held does not falsely prune Caps Lock.
        tap.dispatch_key(65, true, 0);
        tap.dispatch_key(VK_CAPITAL, false, 0);
        tap.dispatch_raw_modifier(VK_CAPITAL, false, |_| false);

        // Overflow release_all also releases a held Caps Lock.
        tap.dispatch_key(VK_CAPITAL, true, 0);
        tap.release_all();

        assert_eq!(
            *log.lock().unwrap(),
            vec![
                (VK_CAPITAL, true),
                (VK_CAPITAL, false),
                (VK_CAPITAL, true),
                (VK_CAPITAL, false),
            ]
        );
    }

    #[test]
    fn queued_altgr_state_filters_synthetic_lctrl_when_hook_is_silent() {
        assert!(is_queued_altgr_rmenu_message(
            WM_SYSKEYDOWN,
            VK_MENU,
            LPARAM_EXTENDED_KEY_BIT,
            1234,
            1234,
        ));
        assert!(is_queued_altgr_rmenu_message(
            WM_KEYDOWN,
            VK_RMENU,
            LPARAM_EXTENDED_KEY_BIT,
            1234,
            1234,
        ));
        assert!(!is_queued_altgr_rmenu_message(
            WM_SYSKEYDOWN,
            VK_MENU,
            0,
            1234,
            1234,
        ));
        assert!(!is_queued_altgr_rmenu_message(
            WM_SYSKEYDOWN,
            VK_MENU,
            LPARAM_EXTENDED_KEY_BIT,
            1235,
            1234,
        ));
        assert!(!is_queued_altgr_rmenu_message(
            WM_KEYUP,
            VK_MENU,
            LPARAM_EXTENDED_KEY_BIT,
            1234,
            1234,
        ));

        let mut queued = QueuedAltGrState::default();
        // AltGr down without WH_KEYBOARD_LL: paired extended VK_MENU queued at the same timestamp.
        assert!(queued.observe(true, true, false, false, false, || true));
        assert!(queued.observe(true, true, true, false, false, || false));
        // Reverse release (VK_MENU up before VK_CONTROL up) does not flash Ctrl.
        assert!(queued.observe(true, true, false, false, false, || false));
        // Full release clears state.
        assert!(!queued.observe(false, false, false, false, false, || false));

        // Physical Left Ctrl first, then AltGr: Ctrl remains unsuppressed.
        assert!(!queued.observe(true, true, false, false, false, || false));
        assert!(!queued.observe(true, true, true, false, false, || true));
        assert!(!queued.observe(false, false, false, false, false, || false));
    }
}
