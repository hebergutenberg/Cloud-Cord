//! EcoQoS, process priority class, and per-thread power policy while the client is in the background.
//!
//! When no window of the client is focused:
//! - Idle background (no voice call, no voice message playback, no visible/audible video, no Picture-in-Picture):
//!   enables process EcoQoS (`SetProcessInformation(ProcessPowerThrottling)` `{1, 1, 1}`) and lowers the process to
//!   `IDLE_PRIORITY_CLASS` (`0x40`).
//! - Background media (voice call, voice message playback including `VoiceMessagesInBackground`, or active video
//!   including `PictureInPicture`): enables process EcoQoS (`{1, 1, 1}`) while keeping `NORMAL_PRIORITY_CLASS`
//!   (`0x20`), opts real-time audio and video threads out (`{1, 1, 0}`), opts background worker threads in
//!   (`{1, 1, 1}` + `THREAD_PRIORITY_BELOW_NORMAL`), and rescans every `1,000 ms` to catch newly spawned threads.
//! - Focused (`Full`): restores `NORMAL_PRIORITY_CLASS` (`0x20`), resets process throttling (`{1, 0, 0}`), stops the
//!   rescan timer, and resets any modified threads back to `{1, 0, 0}` and their saved original priority.
//!
//! Before writing, the current process priority class and throttling mask are probed. If an external tool (such as
//! Task Manager or Process Lasso) changed them away from what was last applied, or a write does not stick, automatic
//! changes latch off permanently and log once so the client never fights the user.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

/// Win32 `NORMAL_PRIORITY_CLASS`.
const NORMAL_PRIORITY_CLASS_RAW: u32 = 0x20;
/// Win32 `IDLE_PRIORITY_CLASS`.
const IDLE_PRIORITY_CLASS_RAW: u32 = 0x40;
/// Win32 `PROCESS_POWER_THROTTLING_EXECUTION_SPEED` / `THREAD_POWER_THROTTLING_EXECUTION_SPEED`.
const EXECUTION_SPEED_MASK: u32 = 0x1;

/// Win32 `THREAD_PRIORITY_BELOW_NORMAL`.
const PRIO_BELOW_NORMAL: i32 = -1;
/// Win32 `THREAD_PRIORITY_NORMAL`.
const PRIO_NORMAL: i32 = 0;
/// Win32 `THREAD_PRIORITY_ABOVE_NORMAL`.
const PRIO_ABOVE_NORMAL: i32 = 1;
/// Win32 `THREAD_PRIORITY_TIME_CRITICAL`.
#[cfg(test)]
const PRIO_TIME_CRITICAL: i32 = 15;

/// Thread rescan period while in [`Mode::BackgroundMedia`].
#[cfg(any(windows, test))]
const RESCAN_INTERVAL_MS: u64 = 1_000;

/// Power policy mode derived from window focus and active real-time media.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    /// Window is focused: normal priority class, process throttling reset, thread overrides cleared.
    Full,
    /// Unfocused with no active voice call or real-time media: EcoQoS and `IDLE_PRIORITY_CLASS`.
    IdleBackground,
    /// Unfocused with an active voice call, voice message, or video/PiP: EcoQoS with `NORMAL_PRIORITY_CLASS` and
    /// per-thread opt-out for real-time audio/video threads.
    BackgroundMedia,
}

impl Mode {
    const fn process_state(self) -> (u32, ThrottlingState) {
        match self {
            Self::Full => (NORMAL_PRIORITY_CLASS_RAW, ThrottlingState::RESET),
            Self::IdleBackground => (IDLE_PRIORITY_CLASS_RAW, ThrottlingState::ECO),
            Self::BackgroundMedia => (NORMAL_PRIORITY_CLASS_RAW, ThrottlingState::ECO),
        }
    }
}

/// The mode for the client's state.
pub(crate) fn mode(focused: bool, voice_connected: bool, media_playing: bool) -> Mode {
    if focused {
        Mode::Full
    } else if voice_connected || media_playing {
        Mode::BackgroundMedia
    } else {
        Mode::IdleBackground
    }
}

/// Thread classification used for per-thread EcoQoS and priority adjustments in [`Mode::BackgroundMedia`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ThreadRole {
    /// Real-time audio capture, playout, clock, denoise, voice message, or recorder thread: opt out of EcoQoS.
    Audio,
    /// Real-time video capture, stream session, decode, segmentation, or VOD/PiP worker: opt out of EcoQoS.
    Video,
    /// Non-real-time background worker: explicitly opt into EcoQoS and lower to below-normal priority.
    Background,
}

/// Exact thread names classified as [`ThreadRole::Audio`].
const AUDIO_EXACT: &[&str] = &[
    "dc-voice",
    "dc-voice-audio",
    "dc-voice-clock",
    "dc-voice-pacer",
    "dc-voice-denoise",
    "dc-voice-sound",
    "dc-voice-message",
    "dc-voice-recorder",
    "dc-voice-preview",
    "dc-media-audio",
    "dc-media-app-audio",
    "dc-media-app-audio-embedded",
];

/// Exact audio thread names that already manage their own priority via MMCSS (`dc_media::throttle::AudioPriority`).
const MMCSS_MANAGED_AUDIO: &[&str] = &[
    "dc-voice",
    "dc-voice-audio",
    "dc-voice-clock",
    "dc-voice-denoise",
    "dc-media-audio",
    "dc-media-app-audio",
];

/// Exact thread names classified as [`ThreadRole::Video`].
const VIDEO_EXACT: &[&str] = &[
    "dc-media-screen",
    "dc-media-camera",
    "dc-voice-decode",
    "dc-voice-stream",
    "dc-media-background-clip",
    "dc-media-segment",
    "dc-video-vod",
];

/// Thread name prefixes classified as [`ThreadRole::Video`] (requires at least one suffix byte).
const VIDEO_PREFIXES: &[&str] = &["dc-media-band-"];

/// Exact thread names classified as [`ThreadRole::Background`].
const BACKGROUND_EXACT: &[&str] = &["malloc-trim", "game-scan", "storage-writer", "gif-stream"];

/// Thread name prefixes classified as [`ThreadRole::Background`] (requires at least one suffix byte).
const BACKGROUND_PREFIXES: &[&str] = &["detectables-", "lottie-"];

/// Prefix rule requiring at least one suffix byte (`len > prefix.len()`).
fn matches_prefix(name: &str, prefix: &str) -> bool {
    name.len() > prefix.len() && name.starts_with(prefix)
}

/// Classifies a thread's name into its EcoQoS role, or `None` to leave it unmanaged.
pub(crate) fn classify_thread(name: &str) -> Option<ThreadRole> {
    if AUDIO_EXACT.contains(&name) {
        return Some(ThreadRole::Audio);
    }
    if VIDEO_EXACT.contains(&name) || VIDEO_PREFIXES.iter().any(|p| matches_prefix(name, p)) {
        return Some(ThreadRole::Video);
    }
    if BACKGROUND_EXACT.contains(&name)
        || BACKGROUND_PREFIXES.iter().any(|p| matches_prefix(name, p))
    {
        return Some(ThreadRole::Background);
    }
    None
}

fn is_mmcss_managed(name: &str) -> bool {
    MMCSS_MANAGED_AUDIO.contains(&name)
}

fn is_self_lowered_video(name: &str) -> bool {
    matches_prefix(name, "dc-media-band-")
}

/// Desired `ProcessPowerThrottling` execution-speed masks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ThrottlingState {
    control_mask: u32,
    state_mask: u32,
}

impl ThrottlingState {
    /// `{Version: 1, ControlMask: 0, StateMask: 0}` — reset to OS default.
    const RESET: Self = Self {
        control_mask: 0,
        state_mask: 0,
    };
    /// `{Version: 1, ControlMask: 1, StateMask: 1}` — enable EcoQoS execution-speed throttling.
    const ECO: Self = Self {
        control_mask: EXECUTION_SPEED_MASK,
        state_mask: EXECUTION_SPEED_MASK,
    };
}

/// Observed or last-applied process priority class and throttling state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ProcessState {
    priority_class: u32,
    throttling: Option<ThrottlingState>,
}

impl ProcessState {
    const DEFAULT_BASELINE: Self = Self {
        priority_class: NORMAL_PRIORITY_CLASS_RAW,
        throttling: Some(ThrottlingState::RESET),
    };
}

/// Desired `ThreadPowerThrottling` action.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ThreadThrottling {
    /// `{Version: 1, ControlMask: 1, StateMask: 0}` — explicit EcoQoS opt-out.
    OptOut,
    /// `{Version: 1, ControlMask: 1, StateMask: 1}` — explicit EcoQoS opt-in.
    OptIn,
    /// `{Version: 1, ControlMask: 0, StateMask: 0}` — reset to process/OS default.
    Reset,
}

#[cfg(any(windows, test))]
impl ThreadThrottling {
    const fn masks(self) -> (u32, u32) {
        match self {
            Self::OptOut => (EXECUTION_SPEED_MASK, 0),
            Self::OptIn => (EXECUTION_SPEED_MASK, EXECUTION_SPEED_MASK),
            Self::Reset => (0, 0),
        }
    }
}

/// Per-thread target computed for [`Mode::BackgroundMedia`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ThreadTarget {
    throttling: ThreadThrottling,
    priority: Option<i32>,
}

/// Computes the throttling mask and optional priority change for a classified thread.
fn thread_target(role: ThreadRole, name: &str, current_priority: Option<i32>) -> ThreadTarget {
    match role {
        ThreadRole::Audio => {
            let priority = if is_mmcss_managed(name) {
                None
            } else {
                current_priority.and_then(|cur| {
                    // `PRIO_ABOVE_NORMAL` (1) < `PRIO_TIME_CRITICAL` (15), so already-elevated or
                    // `TIME_CRITICAL` threads are never modified.
                    (PRIO_NORMAL..PRIO_ABOVE_NORMAL)
                        .contains(&cur)
                        .then_some(PRIO_ABOVE_NORMAL)
                })
            };
            ThreadTarget {
                throttling: ThreadThrottling::OptOut,
                priority,
            }
        }
        ThreadRole::Video => {
            let priority = if is_self_lowered_video(name) {
                None
            } else {
                current_priority.and_then(|cur| {
                    (PRIO_NORMAL..PRIO_ABOVE_NORMAL)
                        .contains(&cur)
                        .then_some(PRIO_ABOVE_NORMAL)
                })
            };
            ThreadTarget {
                throttling: ThreadThrottling::OptOut,
                priority,
            }
        }
        ThreadRole::Background => {
            let priority = current_priority
                .and_then(|cur| (cur > PRIO_BELOW_NORMAL).then_some(PRIO_BELOW_NORMAL));
            ThreadTarget {
                throttling: ThreadThrottling::OptIn,
                priority,
            }
        }
    }
}

/// Compares `EXECUTION_SPEED` bits while ignoring unrelated flags such as `IGNORE_TIMER_RESOLUTION`.
///
/// When `expected.control_mask` is `0`, the OS owns the state bit, so only an external caller taking explicit control
/// (`observed.control_mask & 1 != 0`) counts as a mismatch.
fn throttling_matches(observed: ThrottlingState, expected: ThrottlingState) -> bool {
    let obs_ctrl = observed.control_mask & EXECUTION_SPEED_MASK;
    let exp_ctrl = expected.control_mask & EXECUTION_SPEED_MASK;
    if exp_ctrl == 0 {
        obs_ctrl == 0
    } else {
        obs_ctrl == exp_ctrl
            && (observed.state_mask & EXECUTION_SPEED_MASK)
                == (expected.state_mask & EXECUTION_SPEED_MASK)
    }
}

/// Returns `true` when `observed` differs from `last_applied` (or the default normal startup state before first apply).
fn is_externally_overridden(last_applied: Option<ProcessState>, observed: ProcessState) -> bool {
    let expected = last_applied.unwrap_or(ProcessState::DEFAULT_BASELINE);
    if observed.priority_class != 0 && observed.priority_class != expected.priority_class {
        return true;
    }
    if let (Some(exp_t), Some(obs_t)) = (expected.throttling, observed.throttling)
        && !throttling_matches(obs_t, exp_t)
    {
        return true;
    }
    false
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ThreadInfo {
    tid: u32,
    name: String,
    creation_time: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SavedThread {
    role: ThreadRole,
    creation_time: Option<u64>,
    throttling_modified: bool,
    original_priority: Option<i32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ApplyOutcome {
    Unchanged,
    Applied(Mode),
    LatchedOff,
}

trait PlatformOps {
    fn read_process_state(&mut self) -> ProcessState;
    fn set_process_throttling(&mut self, state: ThrottlingState) -> bool;
    fn set_priority_class(&mut self, priority_class: u32) -> bool;
    fn list_threads(&mut self) -> Vec<ThreadInfo>;
    fn get_thread_priority(&mut self, tid: u32) -> Option<i32>;
    fn set_thread_throttling(&mut self, tid: u32, mode: ThreadThrottling) -> bool;
    fn set_thread_priority(&mut self, tid: u32, priority: i32) -> bool;
    fn restore_thread(
        &mut self,
        tid: u32,
        expected_creation_time: Option<u64>,
        reset_throttling: bool,
        original_priority: Option<i32>,
    );
}

#[derive(Debug, Default)]
struct Controller {
    applied: Option<Mode>,
    last_process: Option<ProcessState>,
    externally_overridden: bool,
    tracked: HashMap<u32, SavedThread>,
}

impl Controller {
    fn apply(&mut self, desired: Mode, ops: &mut impl PlatformOps) -> ApplyOutcome {
        if self.externally_overridden {
            return ApplyOutcome::LatchedOff;
        }
        if self.applied == Some(desired) {
            return ApplyOutcome::Unchanged;
        }

        let observed = ops.read_process_state();
        if is_externally_overridden(self.last_process, observed) {
            self.latch_off(ops, self.last_process, observed, "external change");
            return ApplyOutcome::LatchedOff;
        }

        let (target_prio, target_throttling) = desired.process_state();
        let recorded = match desired {
            Mode::BackgroundMedia => {
                let (wrote_prio, expected_prio) = write_priority(ops, observed, target_prio);
                // Opt real-time audio/video threads out before enabling process-level EcoQoS.
                self.sync_threads(ops);
                let (wrote_throttle, expected_throttle) =
                    write_throttling(ops, observed, target_throttling);
                self.verify_writes(
                    ops,
                    wrote_prio,
                    expected_prio,
                    wrote_throttle,
                    expected_throttle,
                )
            }
            Mode::IdleBackground => {
                self.restore_all_threads(ops);
                let (wrote_throttle, expected_throttle) =
                    write_throttling(ops, observed, target_throttling);
                let (wrote_prio, expected_prio) = write_priority(ops, observed, target_prio);
                self.verify_writes(
                    ops,
                    wrote_prio,
                    expected_prio,
                    wrote_throttle,
                    expected_throttle,
                )
            }
            Mode::Full => {
                // Raise process priority and clear process EcoQoS before dropping thread opt-outs.
                let (wrote_prio, expected_prio) = write_priority(ops, observed, target_prio);
                let (wrote_throttle, expected_throttle) =
                    write_throttling(ops, observed, target_throttling);
                let verified = self.verify_writes(
                    ops,
                    wrote_prio,
                    expected_prio,
                    wrote_throttle,
                    expected_throttle,
                );
                if verified.is_some() {
                    self.restore_all_threads(ops);
                }
                verified
            }
        };

        let Some(recorded) = recorded else {
            return ApplyOutcome::LatchedOff;
        };
        self.last_process = Some(recorded);
        self.applied = Some(desired);
        ApplyOutcome::Applied(desired)
    }

    /// Re-enumerates threads while [`Mode::BackgroundMedia`] is active. Returns `false` when the timer should stop.
    fn rescan(&mut self, ops: &mut impl PlatformOps) -> bool {
        if self.externally_overridden || self.applied != Some(Mode::BackgroundMedia) {
            return false;
        }
        let observed = ops.read_process_state();
        if is_externally_overridden(self.last_process, observed) {
            self.latch_off(
                ops,
                self.last_process,
                observed,
                "external change during rescan",
            );
            return false;
        }
        self.sync_threads(ops);
        true
    }

    fn verify_writes(
        &mut self,
        ops: &mut impl PlatformOps,
        wrote_prio: bool,
        expected_prio: u32,
        wrote_throttle: bool,
        expected_throttle: Option<ThrottlingState>,
    ) -> Option<ProcessState> {
        let recorded = ProcessState {
            priority_class: expected_prio,
            throttling: expected_throttle,
        };
        if !wrote_prio && !wrote_throttle {
            return Some(recorded);
        }
        let after = ops.read_process_state();
        let prio_ok =
            !wrote_prio || after.priority_class == 0 || after.priority_class == expected_prio;
        let throttle_ok = !wrote_throttle
            || match (expected_throttle, after.throttling) {
                (Some(exp), Some(obs)) => throttling_matches(obs, exp),
                _ => true,
            };
        if !prio_ok || !throttle_ok {
            self.latch_off(ops, Some(recorded), after, "write did not stick");
            return None;
        }
        Some(recorded)
    }

    fn latch_off(
        &mut self,
        ops: &mut impl PlatformOps,
        expected: Option<ProcessState>,
        observed: ProcessState,
        reason: &'static str,
    ) {
        if self.externally_overridden {
            return;
        }
        self.externally_overridden = true;
        self.restore_all_threads(ops);
        tracing::info!(
            reason,
            expected = ?expected,
            observed_priority_class = format_args!("0x{:x}", observed.priority_class),
            observed_throttling = ?observed.throttling,
            "power: external priority/throttling override detected; latching off automatic EcoQoS"
        );
    }

    fn sync_threads(&mut self, ops: &mut impl PlatformOps) {
        let snapshot = ops.list_threads();
        let mut live_tids = HashSet::with_capacity(snapshot.len());
        for info in snapshot {
            live_tids.insert(info.tid);
            let new_role = classify_thread(&info.name);
            if let Some(existing) = self.tracked.get(&info.tid).copied() {
                if existing.creation_time != info.creation_time {
                    // Thread exited and the OS reused its TID; never restore old settings onto the new thread.
                    self.tracked.remove(&info.tid);
                } else if new_role == Some(existing.role) {
                    continue;
                } else {
                    self.reconfigure_thread(ops, &info, existing, new_role);
                    continue;
                }
            }
            if let Some(role) = new_role {
                self.apply_new_thread(ops, &info, role);
            }
        }
        self.tracked.retain(|tid, _| live_tids.contains(tid));
    }

    fn apply_new_thread(
        &mut self,
        ops: &mut impl PlatformOps,
        info: &ThreadInfo,
        role: ThreadRole,
    ) {
        let current_prio = ops.get_thread_priority(info.tid);
        let target = thread_target(role, &info.name, current_prio);
        let throttling_modified = ops.set_thread_throttling(info.tid, target.throttling);
        let original_priority = if let Some(prio) = target.priority
            && let Some(cur) = current_prio
            && ops.set_thread_priority(info.tid, prio)
        {
            Some(cur)
        } else {
            None
        };
        if throttling_modified || original_priority.is_some() {
            self.tracked.insert(
                info.tid,
                SavedThread {
                    role,
                    creation_time: info.creation_time,
                    throttling_modified,
                    original_priority,
                },
            );
        }
    }

    fn reconfigure_thread(
        &mut self,
        ops: &mut impl PlatformOps,
        info: &ThreadInfo,
        existing: SavedThread,
        new_role: Option<ThreadRole>,
    ) {
        let Some(role) = new_role else {
            ops.restore_thread(
                info.tid,
                existing.creation_time,
                existing.throttling_modified,
                existing.original_priority,
            );
            self.tracked.remove(&info.tid);
            return;
        };
        let base_prio = existing
            .original_priority
            .or_else(|| ops.get_thread_priority(info.tid));
        let target = thread_target(role, &info.name, base_prio);
        let throttling_modified =
            ops.set_thread_throttling(info.tid, target.throttling) || existing.throttling_modified;
        let original_priority = match (target.priority, existing.original_priority) {
            (Some(prio), Some(orig)) => {
                let _ = ops.set_thread_priority(info.tid, prio);
                Some(orig)
            }
            (Some(prio), None) => {
                if let Some(cur) = base_prio
                    && ops.set_thread_priority(info.tid, prio)
                {
                    Some(cur)
                } else {
                    None
                }
            }
            (None, Some(orig)) => {
                let _ = ops.set_thread_priority(info.tid, orig);
                None
            }
            (None, None) => None,
        };
        if throttling_modified || original_priority.is_some() {
            self.tracked.insert(
                info.tid,
                SavedThread {
                    role,
                    creation_time: info.creation_time,
                    throttling_modified,
                    original_priority,
                },
            );
        } else {
            self.tracked.remove(&info.tid);
        }
    }

    fn restore_all_threads(&mut self, ops: &mut impl PlatformOps) {
        for (tid, saved) in self.tracked.drain() {
            ops.restore_thread(
                tid,
                saved.creation_time,
                saved.throttling_modified,
                saved.original_priority,
            );
        }
    }
}

fn write_priority(ops: &mut impl PlatformOps, observed: ProcessState, target: u32) -> (bool, u32) {
    if observed.priority_class == target {
        return (false, target);
    }
    if ops.set_priority_class(target) {
        (true, target)
    } else {
        (false, observed.priority_class)
    }
}

fn write_throttling(
    ops: &mut impl PlatformOps,
    observed: ProcessState,
    target: ThrottlingState,
) -> (bool, Option<ThrottlingState>) {
    if observed
        .throttling
        .is_some_and(|obs| throttling_matches(obs, target))
    {
        return (false, Some(target));
    }
    if ops.set_process_throttling(target) {
        (true, Some(target))
    } else {
        (false, None)
    }
}

/// Latched `true` once an external priority or throttling override is detected.
static EXTERNALLY_OVERRIDDEN: AtomicBool = AtomicBool::new(false);

fn controller() -> &'static Mutex<Controller> {
    static CONTROLLER: OnceLock<Mutex<Controller>> = OnceLock::new();
    CONTROLLER.get_or_init(|| Mutex::new(Controller::default()))
}

fn should_skip(capture: bool, legacy_eco: bool) -> bool {
    capture || legacy_eco
}

fn skipped() -> bool {
    let legacy_eco = {
        #[cfg(feature = "capture")]
        {
            crate::perf::legacy("eco")
        }
        #[cfg(not(feature = "capture"))]
        {
            false
        }
    };
    cfg!(test) || should_skip(crate::storage::is_capture_run(), legacy_eco)
}

#[cfg(windows)]
static RESCAN_GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

#[cfg(windows)]
thread_local! {
    static RESCAN_TASK: std::cell::RefCell<Option<gpui::Task<()>>> = const { std::cell::RefCell::new(None) };
}

#[cfg(windows)]
fn stop_rescan_timer() {
    RESCAN_GENERATION.fetch_add(1, Ordering::AcqRel);
    RESCAN_TASK.with(|slot| {
        *slot.borrow_mut() = None;
    });
}

#[cfg(windows)]
fn start_rescan_timer(cx: &gpui::App) {
    let generation = RESCAN_GENERATION.fetch_add(1, Ordering::AcqRel) + 1;
    let executor = cx.background_executor().clone();
    let timer_executor = executor.clone();
    let interval = std::time::Duration::from_millis(RESCAN_INTERVAL_MS);
    let task = executor.spawn(async move {
        loop {
            timer_executor.timer(interval).await;
            if RESCAN_GENERATION.load(Ordering::Acquire) != generation
                || EXTERNALLY_OVERRIDDEN.load(Ordering::Acquire)
            {
                break;
            }
            let keep_running = {
                let mut guard = controller().lock().unwrap_or_else(|e| e.into_inner());
                let mut ops = windows_impl::WinOps;
                let keep = guard.rescan(&mut ops);
                if guard.externally_overridden {
                    EXTERNALLY_OVERRIDDEN.store(true, Ordering::Release);
                }
                keep
            };
            if !keep_running {
                break;
            }
        }
    });
    RESCAN_TASK.with(|slot| {
        *slot.borrow_mut() = Some(task);
    });
}

/// Applies `mode` to the process unless it already is (or latched off). Called on the UI thread.
pub(crate) fn apply(mode: Mode, cx: &gpui::App) {
    if skipped() || EXTERNALLY_OVERRIDDEN.load(Ordering::Acquire) {
        return;
    }
    #[cfg(windows)]
    {
        let outcome = {
            let mut guard = controller().lock().unwrap_or_else(|e| e.into_inner());
            let mut ops = windows_impl::WinOps;
            let outcome = guard.apply(mode, &mut ops);
            if guard.externally_overridden {
                EXTERNALLY_OVERRIDDEN.store(true, Ordering::Release);
            }
            outcome
        };
        match outcome {
            ApplyOutcome::Applied(Mode::BackgroundMedia) => start_rescan_timer(cx),
            ApplyOutcome::Applied(Mode::Full | Mode::IdleBackground) | ApplyOutcome::LatchedOff => {
                stop_rescan_timer();
            }
            ApplyOutcome::Unchanged => {}
        }
    }
    #[cfg(not(windows))]
    {
        let _ = cx;
        let mut guard = controller().lock().unwrap_or_else(|e| e.into_inner());
        guard.applied = Some(mode);
    }
}

/// The mode last applied, override latch state, and Windows throttling/priority state for the perf harness.
#[cfg_attr(not(feature = "capture"), allow(dead_code))]
pub(crate) fn describe() -> String {
    let (applied, overridden, tracked) = {
        let guard = controller().lock().unwrap_or_else(|e| e.into_inner());
        (
            guard.applied,
            guard.externally_overridden,
            guard.tracked.len(),
        )
    };
    #[cfg(windows)]
    {
        let observed = windows_impl::read_process_state();
        let (read_ok, control_mask, state_mask) = match observed.throttling {
            Some(state) => (true, state.control_mask, state.state_mask),
            None => (false, 0, 0),
        };
        format!(
            "applied={applied:?} overridden={overridden} tracked={tracked} priority_class=0x{:x} read_ok={read_ok} control_mask={control_mask} state_mask={state_mask}",
            observed.priority_class,
        )
    }
    #[cfg(not(windows))]
    format!("applied={applied:?} overridden={overridden} tracked={tracked}")
}

#[cfg(windows)]
mod windows_impl {
    use super::{PlatformOps, ProcessState, ThreadInfo, ThreadThrottling, ThrottlingState};
    use windows::Win32::Foundation::{CloseHandle, FILETIME, HANDLE, HLOCAL, LocalFree};
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
    };
    use windows::Win32::System::Threading::{
        GetCurrentProcess, GetCurrentProcessId, GetPriorityClass, GetProcessInformation,
        GetThreadDescription, GetThreadPriority, GetThreadTimes, OpenThread,
        PROCESS_CREATION_FLAGS, PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        PROCESS_POWER_THROTTLING_STATE, ProcessPowerThrottling, SetPriorityClass,
        SetProcessInformation, SetThreadInformation, SetThreadPriority,
        THREAD_POWER_THROTTLING_CURRENT_VERSION, THREAD_POWER_THROTTLING_STATE, THREAD_PRIORITY,
        THREAD_QUERY_LIMITED_INFORMATION, THREAD_SET_LIMITED_INFORMATION, ThreadPowerThrottling,
    };

    struct HandleGuard(HANDLE);

    impl Drop for HandleGuard {
        fn drop(&mut self) {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }

    pub(super) struct WinOps;

    pub(super) fn read_process_state() -> ProcessState {
        let process = unsafe { GetCurrentProcess() };
        let priority_class = unsafe { GetPriorityClass(process) };
        let mut state = PROCESS_POWER_THROTTLING_STATE {
            Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
            ..Default::default()
        };
        let throttling = unsafe {
            GetProcessInformation(
                process,
                ProcessPowerThrottling,
                std::ptr::from_mut(&mut state).cast(),
                std::mem::size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
            )
        }
        .ok()
        .map(|()| ThrottlingState {
            control_mask: state.ControlMask,
            state_mask: state.StateMask,
        });
        ProcessState {
            priority_class,
            throttling,
        }
    }

    fn read_thread_creation_time(handle: HANDLE) -> Option<u64> {
        let (mut created, mut exit, mut kernel, mut user) = (
            FILETIME::default(),
            FILETIME::default(),
            FILETIME::default(),
            FILETIME::default(),
        );
        unsafe { GetThreadTimes(handle, &mut created, &mut exit, &mut kernel, &mut user) }
            .ok()
            .map(|()| (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime))
    }

    fn read_thread_name(handle: HANDLE) -> String {
        let Ok(text) = (unsafe { GetThreadDescription(handle) }) else {
            return String::new();
        };
        if text.0.is_null() {
            return String::new();
        }
        let name = if unsafe { *text.0 } == 0 {
            String::new()
        } else {
            unsafe { text.to_string() }.unwrap_or_default()
        };
        unsafe {
            let _ = LocalFree(Some(HLOCAL(text.0.cast())));
        }
        name
    }

    fn set_thread_throttling_handle(handle: HANDLE, mode: ThreadThrottling) -> bool {
        let (control_mask, state_mask) = mode.masks();
        let state = THREAD_POWER_THROTTLING_STATE {
            Version: THREAD_POWER_THROTTLING_CURRENT_VERSION,
            ControlMask: control_mask,
            StateMask: state_mask,
        };
        unsafe {
            SetThreadInformation(
                handle,
                ThreadPowerThrottling,
                std::ptr::from_ref(&state).cast(),
                std::mem::size_of::<THREAD_POWER_THROTTLING_STATE>() as u32,
            )
        }
        .is_ok()
    }

    impl PlatformOps for WinOps {
        fn read_process_state(&mut self) -> ProcessState {
            read_process_state()
        }

        fn set_process_throttling(&mut self, throttling: ThrottlingState) -> bool {
            let state = PROCESS_POWER_THROTTLING_STATE {
                Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
                ControlMask: throttling.control_mask,
                StateMask: throttling.state_mask,
            };
            let result = unsafe {
                SetProcessInformation(
                    GetCurrentProcess(),
                    ProcessPowerThrottling,
                    std::ptr::from_ref(&state).cast(),
                    std::mem::size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
                )
            };
            if let Err(error) = &result {
                tracing::debug!(?throttling, %error, "power: SetProcessInformation(ProcessPowerThrottling) failed");
            }
            result.is_ok()
        }

        fn set_priority_class(&mut self, priority_class: u32) -> bool {
            let result = unsafe {
                SetPriorityClass(GetCurrentProcess(), PROCESS_CREATION_FLAGS(priority_class))
            };
            if let Err(error) = &result {
                tracing::debug!(
                    priority_class = format_args!("0x{priority_class:x}"),
                    %error,
                    "power: SetPriorityClass failed"
                );
            }
            result.is_ok()
        }

        fn list_threads(&mut self) -> Vec<ThreadInfo> {
            let mut out = Vec::new();
            let own_pid = unsafe { GetCurrentProcessId() };
            let Ok(snapshot) = (unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) }) else {
                return out;
            };
            let snapshot = HandleGuard(snapshot);
            let mut entry = THREADENTRY32 {
                dwSize: std::mem::size_of::<THREADENTRY32>() as u32,
                ..Default::default()
            };
            let mut more = unsafe { Thread32First(snapshot.0, &mut entry) }.is_ok();
            while more {
                if entry.th32OwnerProcessID == own_pid
                    && let Ok(handle) = unsafe {
                        OpenThread(THREAD_QUERY_LIMITED_INFORMATION, false, entry.th32ThreadID)
                    }
                {
                    let handle = HandleGuard(handle);
                    let name = read_thread_name(handle.0);
                    let creation_time = read_thread_creation_time(handle.0);
                    out.push(ThreadInfo {
                        tid: entry.th32ThreadID,
                        name,
                        creation_time,
                    });
                }
                more = unsafe { Thread32Next(snapshot.0, &mut entry) }.is_ok();
            }
            out
        }

        fn get_thread_priority(&mut self, tid: u32) -> Option<i32> {
            let handle =
                unsafe { OpenThread(THREAD_QUERY_LIMITED_INFORMATION, false, tid) }.ok()?;
            let handle = HandleGuard(handle);
            let prio = unsafe { GetThreadPriority(handle.0) };
            (prio != i32::MAX).then_some(prio)
        }

        fn set_thread_throttling(&mut self, tid: u32, mode: ThreadThrottling) -> bool {
            let Ok(handle) = (unsafe { OpenThread(THREAD_SET_LIMITED_INFORMATION, false, tid) })
            else {
                return false;
            };
            let handle = HandleGuard(handle);
            set_thread_throttling_handle(handle.0, mode)
        }

        fn set_thread_priority(&mut self, tid: u32, priority: i32) -> bool {
            let Ok(handle) = (unsafe { OpenThread(THREAD_SET_LIMITED_INFORMATION, false, tid) })
            else {
                return false;
            };
            let handle = HandleGuard(handle);
            unsafe { SetThreadPriority(handle.0, THREAD_PRIORITY(priority)) }.is_ok()
        }

        fn restore_thread(
            &mut self,
            tid: u32,
            expected_creation_time: Option<u64>,
            reset_throttling: bool,
            original_priority: Option<i32>,
        ) {
            let Ok(handle) = (unsafe {
                OpenThread(
                    THREAD_SET_LIMITED_INFORMATION | THREAD_QUERY_LIMITED_INFORMATION,
                    false,
                    tid,
                )
            }) else {
                return;
            };
            let handle = HandleGuard(handle);
            if let Some(expected) = expected_creation_time
                && read_thread_creation_time(handle.0) != Some(expected)
            {
                return;
            }
            if reset_throttling {
                let _ = set_thread_throttling_handle(handle.0, ThreadThrottling::Reset);
            }
            if let Some(orig) = original_priority {
                let _ = unsafe { SetThreadPriority(handle.0, THREAD_PRIORITY(orig)) };
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Debug, PartialEq, Eq)]
    enum Event {
        SetProcessThrottling(ThrottlingState),
        SetPriorityClass(u32),
        SetThreadThrottling(u32, ThreadThrottling),
        SetThreadPriority(u32, i32),
        RestoreThread(u32, bool, Option<i32>),
    }

    #[derive(Clone, Debug)]
    struct FakeThread {
        name: String,
        creation_time: Option<u64>,
        priority: Option<i32>,
        throttling: ThreadThrottling,
    }

    struct FakeOps {
        process: ProcessState,
        threads: HashMap<u32, FakeThread>,
        allow_process_throttling: bool,
        allow_priority_class: bool,
        stick_process_throttling: bool,
        stick_priority_class: bool,
        events: Vec<Event>,
    }

    impl Default for FakeOps {
        fn default() -> Self {
            Self {
                process: ProcessState::DEFAULT_BASELINE,
                threads: HashMap::new(),
                allow_process_throttling: true,
                allow_priority_class: true,
                stick_process_throttling: true,
                stick_priority_class: true,
                events: Vec::new(),
            }
        }
    }

    impl FakeOps {
        fn add_thread(&mut self, tid: u32, name: &str, creation_time: u64, priority: i32) {
            self.threads.insert(
                tid,
                FakeThread {
                    name: name.to_owned(),
                    creation_time: Some(creation_time),
                    priority: Some(priority),
                    throttling: ThreadThrottling::Reset,
                },
            );
        }
    }

    impl PlatformOps for FakeOps {
        fn read_process_state(&mut self) -> ProcessState {
            self.process
        }

        fn set_process_throttling(&mut self, state: ThrottlingState) -> bool {
            self.events.push(Event::SetProcessThrottling(state));
            if !self.allow_process_throttling {
                return false;
            }
            if self.stick_process_throttling {
                let extra_ctrl = self
                    .process
                    .throttling
                    .map_or(0, |prev| prev.control_mask & !EXECUTION_SPEED_MASK);
                let extra_state = self
                    .process
                    .throttling
                    .map_or(0, |prev| prev.state_mask & !EXECUTION_SPEED_MASK);
                self.process.throttling = Some(ThrottlingState {
                    control_mask: extra_ctrl | (state.control_mask & EXECUTION_SPEED_MASK),
                    state_mask: extra_state | (state.state_mask & EXECUTION_SPEED_MASK),
                });
            }
            true
        }

        fn set_priority_class(&mut self, priority_class: u32) -> bool {
            self.events.push(Event::SetPriorityClass(priority_class));
            if !self.allow_priority_class {
                return false;
            }
            if self.stick_priority_class {
                self.process.priority_class = priority_class;
            }
            true
        }

        fn list_threads(&mut self) -> Vec<ThreadInfo> {
            let mut list: Vec<_> = self
                .threads
                .iter()
                .map(|(&tid, thread)| ThreadInfo {
                    tid,
                    name: thread.name.clone(),
                    creation_time: thread.creation_time,
                })
                .collect();
            list.sort_by_key(|info| info.tid);
            list
        }

        fn get_thread_priority(&mut self, tid: u32) -> Option<i32> {
            self.threads.get(&tid).and_then(|thread| thread.priority)
        }

        fn set_thread_throttling(&mut self, tid: u32, mode: ThreadThrottling) -> bool {
            self.events.push(Event::SetThreadThrottling(tid, mode));
            let Some(thread) = self.threads.get_mut(&tid) else {
                return false;
            };
            thread.throttling = mode;
            true
        }

        fn set_thread_priority(&mut self, tid: u32, priority: i32) -> bool {
            self.events.push(Event::SetThreadPriority(tid, priority));
            let Some(thread) = self.threads.get_mut(&tid) else {
                return false;
            };
            thread.priority = Some(priority);
            true
        }

        fn restore_thread(
            &mut self,
            tid: u32,
            expected_creation_time: Option<u64>,
            reset_throttling: bool,
            original_priority: Option<i32>,
        ) {
            let Some(thread) = self.threads.get_mut(&tid) else {
                return;
            };
            if let Some(expected) = expected_creation_time
                && thread.creation_time != Some(expected)
            {
                return;
            }
            self.events.push(Event::RestoreThread(
                tid,
                reset_throttling,
                original_priority,
            ));
            if reset_throttling {
                thread.throttling = ThreadThrottling::Reset;
            }
            if let Some(orig) = original_priority {
                thread.priority = Some(orig);
            }
        }
    }

    #[test]
    fn mode_selects_full_background_media_or_idle_background() {
        assert_eq!(mode(true, false, false), Mode::Full);
        assert_eq!(mode(true, true, false), Mode::Full);
        assert_eq!(mode(true, false, true), Mode::Full);
        assert_eq!(mode(true, true, true), Mode::Full);
        assert_eq!(mode(false, false, false), Mode::IdleBackground);
        assert_eq!(mode(false, true, false), Mode::BackgroundMedia);
        assert_eq!(mode(false, false, true), Mode::BackgroundMedia);
        assert_eq!(mode(false, true, true), Mode::BackgroundMedia);
    }

    #[test]
    fn classifies_all_verified_audio_video_and_background_threads() {
        for name in [
            "dc-voice",
            "dc-voice-audio",
            "dc-voice-clock",
            "dc-voice-pacer",
            "dc-voice-denoise",
            "dc-voice-sound",
            "dc-voice-message",
            "dc-voice-recorder",
            "dc-voice-preview",
            "dc-media-audio",
            "dc-media-app-audio",
            "dc-media-app-audio-embedded",
        ] {
            assert_eq!(classify_thread(name), Some(ThreadRole::Audio), "{name}");
        }

        for name in [
            "dc-media-screen",
            "dc-media-camera",
            "dc-voice-decode",
            "dc-voice-stream",
            "dc-media-background-clip",
            "dc-media-segment",
            "dc-video-vod",
            "dc-media-band-0",
            "dc-media-band-7",
        ] {
            assert_eq!(classify_thread(name), Some(ThreadRole::Video), "{name}");
        }

        for name in [
            "malloc-trim",
            "game-scan",
            "storage-writer",
            "gif-stream",
            "detectables-load",
            "detectables-meta",
            "detectables-save",
            "detectables-cdn-save",
            "lottie-0",
            "lottie-12",
        ] {
            assert_eq!(
                classify_thread(name),
                Some(ThreadRole::Background),
                "{name}"
            );
        }

        for name in [
            "",
            "cloudcord-net",
            "dc-hotkey",
            "dc-hotkey-keys",
            "dc-voice-devices",
            "dc-voice-fetch",
            "memory-monitor",
            "health-watch",
            "spellcheck",
            "clip-player",
        ] {
            assert_eq!(classify_thread(name), None, "{name}");
        }
    }

    #[test]
    fn prefix_rules_require_at_least_one_suffix_byte() {
        assert_eq!(classify_thread("dc-media-band"), None);
        assert_eq!(classify_thread("dc-media-band-"), None);
        assert_eq!(classify_thread("dc-media-band-0"), Some(ThreadRole::Video));

        assert_eq!(classify_thread("detectables"), None);
        assert_eq!(classify_thread("detectables-"), None);
        assert_eq!(
            classify_thread("detectables-x"),
            Some(ThreadRole::Background)
        );

        assert_eq!(classify_thread("lottie"), None);
        assert_eq!(classify_thread("lottie-"), None);
        assert_eq!(classify_thread("lottie-0"), Some(ThreadRole::Background));

        // Exact entries never match longer suffixes.
        assert_eq!(classify_thread("dc-voice-audio-2"), None);
        assert_eq!(classify_thread("dc-video-vod-2"), None);
        assert_eq!(classify_thread("malloc-trim-2"), None);
    }

    #[test]
    fn thread_targets_respect_mmcss_time_critical_and_self_lowered_priorities() {
        // MMCSS-managed audio threads keep their OS-managed priority while opting out of EcoQoS.
        for name in MMCSS_MANAGED_AUDIO {
            for prio in [None, Some(0), Some(1), Some(2), Some(PRIO_TIME_CRITICAL)] {
                assert_eq!(
                    thread_target(ThreadRole::Audio, name, prio),
                    ThreadTarget {
                        throttling: ThreadThrottling::OptOut,
                        priority: None,
                    },
                    "{name} @ {prio:?}"
                );
            }
        }

        // Non-MMCSS audio threads (e.g. dc-voice-message) are opted out and raised from normal to above-normal.
        assert_eq!(
            thread_target(ThreadRole::Audio, "dc-voice-message", Some(PRIO_NORMAL)),
            ThreadTarget {
                throttling: ThreadThrottling::OptOut,
                priority: Some(PRIO_ABOVE_NORMAL),
            }
        );
        assert_eq!(
            thread_target(
                ThreadRole::Audio,
                "dc-voice-message",
                Some(PRIO_ABOVE_NORMAL)
            ),
            ThreadTarget {
                throttling: ThreadThrottling::OptOut,
                priority: None,
            }
        );
        assert_eq!(
            thread_target(
                ThreadRole::Audio,
                "dc-voice-message",
                Some(PRIO_TIME_CRITICAL)
            ),
            ThreadTarget {
                throttling: ThreadThrottling::OptOut,
                priority: None,
            }
        );

        // Video threads opt out and bump normal priority, except dc-media-band-* or already lowered/elevated threads.
        assert_eq!(
            thread_target(ThreadRole::Video, "dc-video-vod", Some(PRIO_NORMAL)),
            ThreadTarget {
                throttling: ThreadThrottling::OptOut,
                priority: Some(PRIO_ABOVE_NORMAL),
            }
        );
        assert_eq!(
            thread_target(
                ThreadRole::Video,
                "dc-media-screen",
                Some(PRIO_BELOW_NORMAL)
            ),
            ThreadTarget {
                throttling: ThreadThrottling::OptOut,
                priority: None,
            }
        );
        assert_eq!(
            thread_target(ThreadRole::Video, "dc-media-band-0", Some(PRIO_NORMAL)),
            ThreadTarget {
                throttling: ThreadThrottling::OptOut,
                priority: None,
            }
        );

        // Background workers opt into EcoQoS and drop to below-normal only if currently higher.
        assert_eq!(
            thread_target(ThreadRole::Background, "game-scan", Some(PRIO_NORMAL)),
            ThreadTarget {
                throttling: ThreadThrottling::OptIn,
                priority: Some(PRIO_BELOW_NORMAL),
            }
        );
        assert_eq!(
            thread_target(
                ThreadRole::Background,
                "malloc-trim",
                Some(PRIO_BELOW_NORMAL)
            ),
            ThreadTarget {
                throttling: ThreadThrottling::OptIn,
                priority: None,
            }
        );
        assert_eq!(
            thread_target(ThreadRole::Background, "lottie-0", Some(-2)),
            ThreadTarget {
                throttling: ThreadThrottling::OptIn,
                priority: None,
            }
        );

        assert_eq!(ThreadThrottling::OptOut.masks(), (1, 0));
        assert_eq!(ThreadThrottling::OptIn.masks(), (1, 1));
        assert_eq!(ThreadThrottling::Reset.masks(), (0, 0));
    }

    #[test]
    fn throttling_matching_masks_to_execution_speed_bit() {
        let with_timer_bit = ThrottlingState {
            control_mask: 0x4,
            state_mask: 0x4,
        };
        assert!(throttling_matches(with_timer_bit, ThrottlingState::RESET));
        assert!(!throttling_matches(with_timer_bit, ThrottlingState::ECO));

        // OS-automatic throttling leaves control bit 0.
        let os_auto = ThrottlingState {
            control_mask: 0,
            state_mask: 1,
        };
        assert!(throttling_matches(os_auto, ThrottlingState::RESET));

        // Explicit external control bit 1 triggers mismatch against RESET.
        let external_opt_out = ThrottlingState {
            control_mask: 1,
            state_mask: 0,
        };
        assert!(!throttling_matches(
            external_opt_out,
            ThrottlingState::RESET
        ));
        assert!(!throttling_matches(external_opt_out, ThrottlingState::ECO));

        let eco_with_timer_bit = ThrottlingState {
            control_mask: 0x5,
            state_mask: 0x5,
        };
        assert!(throttling_matches(eco_with_timer_bit, ThrottlingState::ECO));
    }

    #[test]
    fn transitions_between_full_idle_background_and_background_media() {
        let mut ops = FakeOps::default();
        // Simulate unrelated Windows 11 IGNORE_TIMER_RESOLUTION bit already set.
        ops.process.throttling = Some(ThrottlingState {
            control_mask: 0x4,
            state_mask: 0x4,
        });
        ops.add_thread(1, "dc-voice-audio", 100, PRIO_TIME_CRITICAL);
        ops.add_thread(2, "dc-voice-message", 101, PRIO_NORMAL);
        ops.add_thread(3, "dc-video-vod", 102, PRIO_NORMAL);
        ops.add_thread(4, "dc-media-band-0", 103, PRIO_BELOW_NORMAL);
        ops.add_thread(5, "malloc-trim", 104, PRIO_BELOW_NORMAL);
        ops.add_thread(6, "game-scan", 105, PRIO_NORMAL);
        ops.add_thread(7, "dc-hotkey", 106, PRIO_TIME_CRITICAL);

        let mut ctrl = Controller::default();

        // Initial Full requires zero writes when already normal/reset.
        assert_eq!(
            ctrl.apply(Mode::Full, &mut ops),
            ApplyOutcome::Applied(Mode::Full)
        );
        assert!(ops.events.is_empty());
        assert_eq!(ctrl.apply(Mode::Full, &mut ops), ApplyOutcome::Unchanged);

        // Full -> IdleBackground enables process EcoQoS and IDLE_PRIORITY_CLASS without touching threads.
        assert_eq!(
            ctrl.apply(Mode::IdleBackground, &mut ops),
            ApplyOutcome::Applied(Mode::IdleBackground)
        );
        assert_eq!(ops.process.priority_class, IDLE_PRIORITY_CLASS_RAW);
        assert!(throttling_matches(
            ops.process.throttling.unwrap(),
            ThrottlingState::ECO
        ));
        assert!(ctrl.tracked.is_empty());

        // IdleBackground -> BackgroundMedia restores NORMAL_PRIORITY_CLASS and applies per-thread roles.
        ops.events.clear();
        assert_eq!(
            ctrl.apply(Mode::BackgroundMedia, &mut ops),
            ApplyOutcome::Applied(Mode::BackgroundMedia)
        );
        assert_eq!(ops.process.priority_class, NORMAL_PRIORITY_CLASS_RAW);
        assert_eq!(ops.threads[&1].throttling, ThreadThrottling::OptOut);
        assert_eq!(ops.threads[&1].priority, Some(PRIO_TIME_CRITICAL));
        assert!(
            !ops.events
                .iter()
                .any(|event| matches!(event, Event::SetThreadPriority(1 | 4 | 5 | 7, _)))
        );
        assert_eq!(ops.threads[&2].throttling, ThreadThrottling::OptOut);
        assert_eq!(ops.threads[&2].priority, Some(PRIO_ABOVE_NORMAL));
        assert_eq!(ops.threads[&3].throttling, ThreadThrottling::OptOut);
        assert_eq!(ops.threads[&3].priority, Some(PRIO_ABOVE_NORMAL));
        assert_eq!(ops.threads[&4].throttling, ThreadThrottling::OptOut);
        assert_eq!(ops.threads[&4].priority, Some(PRIO_BELOW_NORMAL));
        assert_eq!(ops.threads[&5].throttling, ThreadThrottling::OptIn);
        assert_eq!(ops.threads[&5].priority, Some(PRIO_BELOW_NORMAL));
        assert_eq!(ops.threads[&6].throttling, ThreadThrottling::OptIn);
        assert_eq!(ops.threads[&6].priority, Some(PRIO_BELOW_NORMAL));
        assert_eq!(ops.threads[&7].throttling, ThreadThrottling::Reset);

        // BackgroundMedia -> Full resets process EcoQoS BEFORE resetting thread masks and restores saved priorities.
        ops.events.clear();
        assert_eq!(
            ctrl.apply(Mode::Full, &mut ops),
            ApplyOutcome::Applied(Mode::Full)
        );
        let process_reset_idx = ops
            .events
            .iter()
            .position(|event| *event == Event::SetProcessThrottling(ThrottlingState::RESET))
            .expect("process throttling reset");
        let first_thread_restore_idx = ops
            .events
            .iter()
            .position(|event| matches!(event, Event::RestoreThread(..)))
            .expect("thread restore");
        assert!(process_reset_idx < first_thread_restore_idx);
        assert_eq!(ops.threads[&2].priority, Some(PRIO_NORMAL));
        assert_eq!(ops.threads[&3].priority, Some(PRIO_NORMAL));
        assert_eq!(ops.threads[&6].priority, Some(PRIO_NORMAL));
        assert_eq!(ops.threads[&2].throttling, ThreadThrottling::Reset);
        assert_eq!(ops.threads[&6].throttling, ThreadThrottling::Reset);
        assert!(ctrl.tracked.is_empty());

        // Full -> BackgroundMedia opts real-time threads OUT before setting process EcoQoS.
        ops.events.clear();
        assert_eq!(
            ctrl.apply(Mode::BackgroundMedia, &mut ops),
            ApplyOutcome::Applied(Mode::BackgroundMedia)
        );
        let audio_opt_out_idx = ops
            .events
            .iter()
            .position(|event| *event == Event::SetThreadThrottling(2, ThreadThrottling::OptOut))
            .expect("audio opt-out");
        let process_eco_idx = ops
            .events
            .iter()
            .position(|event| *event == Event::SetProcessThrottling(ThrottlingState::ECO))
            .expect("process eco");
        assert!(audio_opt_out_idx < process_eco_idx);

        // BackgroundMedia -> IdleBackground restores tracked threads before dropping to IDLE_PRIORITY_CLASS.
        ops.events.clear();
        assert_eq!(
            ctrl.apply(Mode::IdleBackground, &mut ops),
            ApplyOutcome::Applied(Mode::IdleBackground)
        );
        let last_restore_idx = ops
            .events
            .iter()
            .rposition(|event| matches!(event, Event::RestoreThread(..)))
            .expect("thread restore");
        let idle_prio_idx = ops
            .events
            .iter()
            .position(|event| *event == Event::SetPriorityClass(IDLE_PRIORITY_CLASS_RAW))
            .expect("idle priority");
        assert!(last_restore_idx < idle_prio_idx);
        assert_eq!(ops.threads[&2].priority, Some(PRIO_NORMAL));
        assert!(ctrl.tracked.is_empty());
    }

    #[test]
    fn rescan_picks_up_new_threads_prunes_exited_and_guards_recycled_tids() {
        let mut ops = FakeOps::default();
        ops.add_thread(10, "dc-voice-decode", 1, PRIO_NORMAL);
        ops.add_thread(11, "", 2, PRIO_NORMAL);

        let mut ctrl = Controller::default();
        assert!(!ctrl.rescan(&mut ops));

        assert_eq!(
            ctrl.apply(Mode::BackgroundMedia, &mut ops),
            ApplyOutcome::Applied(Mode::BackgroundMedia)
        );
        assert_eq!(ops.threads[&10].priority, Some(PRIO_ABOVE_NORMAL));
        assert!(!ctrl.tracked.contains_key(&11));

        // Steady-state rescan issues zero thread writes.
        ops.events.clear();
        assert!(ctrl.rescan(&mut ops));
        assert!(ops.events.is_empty());

        // Spawn a new worker, finish naming thread 11, and recycle TID 10 with a newer creation time.
        ops.add_thread(12, "lottie-1", 3, PRIO_NORMAL);
        ops.threads.get_mut(&11).unwrap().name = "dc-video-vod".to_owned();
        ops.add_thread(10, "unrelated-worker", 99, 2);

        assert!(ctrl.rescan(&mut ops));
        // Recycled TID 10 must NOT have the old thread's priority restored onto it.
        assert_eq!(ops.threads[&10].priority, Some(2));
        assert!(!ctrl.tracked.contains_key(&10));
        // Newly named thread 11 and spawned thread 12 are configured.
        assert_eq!(ops.threads[&11].throttling, ThreadThrottling::OptOut);
        assert_eq!(ops.threads[&11].priority, Some(PRIO_ABOVE_NORMAL));
        assert_eq!(ops.threads[&12].throttling, ThreadThrottling::OptIn);
        assert_eq!(ops.threads[&12].priority, Some(PRIO_BELOW_NORMAL));

        // Exiting thread 12 is pruned cleanly on the next rescan.
        ops.threads.remove(&12);
        assert!(ctrl.rescan(&mut ops));
        assert!(!ctrl.tracked.contains_key(&12));

        // If thread 11 gets recycled before leaving BackgroundMedia, restore skips it safely.
        ops.add_thread(11, "fresh-thread", 500, -2);
        assert_eq!(
            ctrl.apply(Mode::Full, &mut ops),
            ApplyOutcome::Applied(Mode::Full)
        );
        assert_eq!(ops.threads[&11].priority, Some(-2));
        assert!(!ctrl.rescan(&mut ops));
    }

    #[test]
    fn external_priority_and_throttling_overrides_latch_off_permanently() {
        // 1. Custom startup priority class (e.g. `start /high` or Process Lasso) latches immediately.
        let mut startup_ops = FakeOps::default();
        startup_ops.process.priority_class = 0x80; // HIGH_PRIORITY_CLASS
        let mut startup_ctrl = Controller::default();
        assert_eq!(
            startup_ctrl.apply(Mode::IdleBackground, &mut startup_ops),
            ApplyOutcome::LatchedOff
        );
        assert_eq!(startup_ops.process.priority_class, 0x80);
        assert!(startup_ops.events.is_empty());

        // 2. External priority change after applying IdleBackground latches on focus return.
        let mut ops = FakeOps::default();
        let mut ctrl = Controller::default();
        assert_eq!(
            ctrl.apply(Mode::IdleBackground, &mut ops),
            ApplyOutcome::Applied(Mode::IdleBackground)
        );
        ops.process.priority_class = 0x80;
        ops.events.clear();
        assert_eq!(ctrl.apply(Mode::Full, &mut ops), ApplyOutcome::LatchedOff);
        assert_eq!(ops.process.priority_class, 0x80);
        assert!(ops.events.is_empty());
        assert_eq!(
            ctrl.apply(Mode::BackgroundMedia, &mut ops),
            ApplyOutcome::LatchedOff
        );
        assert!(ops.events.is_empty());

        // 3. External Task Manager EcoQoS while focused latches before next transition.
        let mut eco_ops = FakeOps::default();
        let mut eco_ctrl = Controller::default();
        assert_eq!(
            eco_ctrl.apply(Mode::Full, &mut eco_ops),
            ApplyOutcome::Applied(Mode::Full)
        );
        eco_ops.process.throttling = Some(ThrottlingState::ECO);
        assert_eq!(
            eco_ctrl.apply(Mode::IdleBackground, &mut eco_ops),
            ApplyOutcome::LatchedOff
        );
        assert!(eco_ops.events.is_empty());

        // 4. External priority change during BackgroundMedia rescan restores threads and stops timer.
        let mut rescan_ops = FakeOps::default();
        rescan_ops.add_thread(20, "dc-voice-message", 1, PRIO_NORMAL);
        let mut rescan_ctrl = Controller::default();
        assert_eq!(
            rescan_ctrl.apply(Mode::BackgroundMedia, &mut rescan_ops),
            ApplyOutcome::Applied(Mode::BackgroundMedia)
        );
        assert_eq!(rescan_ops.threads[&20].priority, Some(PRIO_ABOVE_NORMAL));
        rescan_ops.process.priority_class = 0x8000; // ABOVE_NORMAL_PRIORITY_CLASS
        assert!(!rescan_ctrl.rescan(&mut rescan_ops));
        assert!(rescan_ctrl.externally_overridden);
        assert_eq!(rescan_ops.process.priority_class, 0x8000);
        assert_eq!(rescan_ops.threads[&20].priority, Some(PRIO_NORMAL));
        assert_eq!(rescan_ops.threads[&20].throttling, ThreadThrottling::Reset);

        // 5. Post-write verification failure (write did not stick) latches and restores threads.
        let mut sticky_ops = FakeOps {
            stick_process_throttling: false,
            ..FakeOps::default()
        };
        sticky_ops.add_thread(30, "dc-video-vod", 1, PRIO_NORMAL);
        let mut sticky_ctrl = Controller::default();
        assert_eq!(
            sticky_ctrl.apply(Mode::BackgroundMedia, &mut sticky_ops),
            ApplyOutcome::LatchedOff
        );
        assert!(sticky_ctrl.externally_overridden);
        assert_eq!(sticky_ops.threads[&30].priority, Some(PRIO_NORMAL));
        assert_eq!(sticky_ops.threads[&30].throttling, ThreadThrottling::Reset);
    }

    #[test]
    fn unsupported_process_throttling_does_not_falsely_latch() {
        let mut ops = FakeOps {
            allow_process_throttling: false,
            ..FakeOps::default()
        };
        ops.process.throttling = None;
        let mut ctrl = Controller::default();

        assert_eq!(
            ctrl.apply(Mode::IdleBackground, &mut ops),
            ApplyOutcome::Applied(Mode::IdleBackground)
        );
        assert!(!ctrl.externally_overridden);
        assert_eq!(ops.process.priority_class, IDLE_PRIORITY_CLASS_RAW);

        assert_eq!(
            ctrl.apply(Mode::Full, &mut ops),
            ApplyOutcome::Applied(Mode::Full)
        );
        assert!(!ctrl.externally_overridden);
        assert_eq!(ops.process.priority_class, NORMAL_PRIORITY_CLASS_RAW);
    }

    #[test]
    fn skip_gate_blocks_capture_and_legacy_eco() {
        assert!(!should_skip(false, false));
        assert!(should_skip(true, false));
        assert!(should_skip(false, true));
        assert!(should_skip(true, true));
        assert_eq!(RESCAN_INTERVAL_MS, 1_000);
    }

    #[cfg(windows)]
    #[test]
    fn windows_constants_match_win32_definitions() {
        use windows::Win32::System::Threading::{
            IDLE_PRIORITY_CLASS, NORMAL_PRIORITY_CLASS, PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
            PROCESS_POWER_THROTTLING_STATE, THREAD_POWER_THROTTLING_EXECUTION_SPEED,
            THREAD_POWER_THROTTLING_STATE, THREAD_PRIORITY_ABOVE_NORMAL,
            THREAD_PRIORITY_BELOW_NORMAL, THREAD_PRIORITY_NORMAL, THREAD_PRIORITY_TIME_CRITICAL,
        };
        assert_eq!(NORMAL_PRIORITY_CLASS.0, NORMAL_PRIORITY_CLASS_RAW);
        assert_eq!(IDLE_PRIORITY_CLASS.0, IDLE_PRIORITY_CLASS_RAW);
        assert_eq!(
            PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
            EXECUTION_SPEED_MASK
        );
        assert_eq!(
            THREAD_POWER_THROTTLING_EXECUTION_SPEED,
            EXECUTION_SPEED_MASK
        );
        assert_eq!(THREAD_PRIORITY_BELOW_NORMAL.0, PRIO_BELOW_NORMAL);
        assert_eq!(THREAD_PRIORITY_NORMAL.0, PRIO_NORMAL);
        assert_eq!(THREAD_PRIORITY_ABOVE_NORMAL.0, PRIO_ABOVE_NORMAL);
        assert_eq!(THREAD_PRIORITY_TIME_CRITICAL.0, PRIO_TIME_CRITICAL);
        assert_eq!(std::mem::size_of::<PROCESS_POWER_THROTTLING_STATE>(), 12);
        assert_eq!(std::mem::size_of::<THREAD_POWER_THROTTLING_STATE>(), 12);
    }
}
