//! Whether the client is still drawing, written into the log so a report of a window frozen on one frame can be
//! explained from the log alone.
//!
//! - Every minute, at debug level, one health line: frames requested, drawn and presented since the last line, draw
//!   failures and device recoveries, whether the main window is focused, visible, minimized or covered and has a frame
//!   pending, private bytes, threads, handles, GDI and USER objects, the gateway's state and the uptime.
//! - Every five seconds the stall watchdog looks at the same counters. While the main window is shown it warns, once a
//!   minute at most, when a frame has been pending for ten seconds without one being presented, when draws are made
//!   but none reaches the screen, or when the vsync thread or the frame requests have stopped.
//! - A thread of its own warns when the UI thread has not run this module's task for fifteen seconds: a blocked or
//!   busy UI thread, which the counters alone cannot tell from a stopped renderer.
//!
//! Nothing here names a user, a channel or a message. The counters are atomics kept by the platform
//! (`gpui_platform::render_health`); the per-minute process counters are read on a background thread.

use gpui::{AnyWindowHandle, App};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// How often the watchdog looks.
const WATCH: Duration = Duration::from_secs(5);
/// Health lines are written every this many looks (a minute).
const LINE_EVERY: u64 = 12;
/// A shown window that has had nothing presented for this long while it had a frame to show has stalled.
const STALL: Duration = Duration::from_secs(10);
/// A stall is warned about again after this long while it lasts.
const STALL_REPEAT: Duration = Duration::from_secs(60);
/// The UI thread counts as stuck when this module's task has not run for this long.
const UI_STUCK: Duration = Duration::from_secs(15);

/// When the UI task last ran, in milliseconds since [`start`]; read by the watch thread.
static UI_BEAT_MS: AtomicU64 = AtomicU64::new(0);

/// The main window as the health line describes it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct WindowState {
    pub focused: bool,
    pub visible: bool,
    pub minimized: bool,
    pub occluded: bool,
    /// Changes not yet drawn, or a drawn frame not yet presented.
    pub pending_frame: bool,
}

impl WindowState {
    fn shown(&self) -> bool {
        self.visible && !self.minimized && !self.occluded
    }
}

pub(crate) fn window_state(window: AnyWindowHandle, cx: &mut App) -> Option<WindowState> {
    window
        .update(cx, |_, window, _| {
            let hwnd = super::voice_video::raw_hwnd_of(window);
            let visible = window.is_visible() && hwnd_visible(hwnd);
            let minimized = hwnd_minimized(hwnd);
            let occluded = visible
                && !minimized
                && (!super::memory_release::window_effectively_visible(window)
                    || super::voice_video::main_window_video_occluded(hwnd));
            WindowState {
                focused: window.is_window_active(),
                visible,
                minimized,
                occluded,
                pending_frame: window.has_pending_frame(),
            }
        })
        .ok()
}

#[allow(unsafe_code)]
fn hwnd_visible(hwnd: usize) -> bool {
    use windows::Win32::{Foundation::HWND, UI::WindowsAndMessaging::IsWindowVisible};
    // SAFETY: a read-only query; a stale handle only answers false.
    hwnd != 0 && unsafe { IsWindowVisible(HWND(hwnd as *mut _)) }.as_bool()
}

#[allow(unsafe_code)]
fn hwnd_minimized(hwnd: usize) -> bool {
    use windows::Win32::{Foundation::HWND, UI::WindowsAndMessaging::IsIconic};
    // SAFETY: as above.
    hwnd != 0 && unsafe { IsIconic(HWND(hwnd as *mut _)) }.as_bool()
}

/// The process counters of the health line, read on a background thread (the thread count walks a system snapshot).
#[derive(Clone, Copy, Debug, Default)]
struct ProcessCounters {
    private_bytes: u64,
    threads: u32,
    handles: u32,
    gdi_objects: u32,
    user_objects: u32,
}

#[allow(unsafe_code)]
fn process_counters() -> ProcessCounters {
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
    };
    use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
    use windows::Win32::System::Threading::{
        GR_GDIOBJECTS, GR_USEROBJECTS, GetCurrentProcess, GetCurrentProcessId, GetGuiResources,
        GetProcessHandleCount,
    };

    let mut out = ProcessCounters::default();
    // SAFETY: queries about this process into locals sized as the calls require.
    unsafe {
        let process = GetCurrentProcess();
        let mut memory = PROCESS_MEMORY_COUNTERS {
            cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
            ..Default::default()
        };
        if GetProcessMemoryInfo(process, &mut memory, memory.cb).is_ok() {
            // The pagefile usage of a process is its private (committed) bytes.
            out.private_bytes = memory.PagefileUsage as u64;
        }
        let mut handles = 0;
        if GetProcessHandleCount(process, &mut handles).is_ok() {
            out.handles = handles;
        }
        out.gdi_objects = GetGuiResources(process, GR_GDIOBJECTS);
        out.user_objects = GetGuiResources(process, GR_USEROBJECTS);
        let own = GetCurrentProcessId();
        if let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) {
            let mut entry = THREADENTRY32 {
                dwSize: std::mem::size_of::<THREADENTRY32>() as u32,
                ..Default::default()
            };
            let mut more = Thread32First(snapshot, &mut entry).is_ok();
            while more {
                if entry.th32OwnerProcessID == own {
                    out.threads += 1;
                }
                more = Thread32Next(snapshot, &mut entry).is_ok();
            }
            let _ = CloseHandle(HANDLE(snapshot.0));
        }
    }
    out
}

fn gateway_state() -> &'static str {
    match crate::net::GATEWAY_STATE.load(Ordering::Relaxed) {
        1 => "connected",
        2 => "reconnecting",
        _ => "not yet connected",
    }
}

fn secs(duration: Option<Duration>) -> String {
    duration.map_or_else(
        || "never".to_owned(),
        |d| format!("{:.1}s", d.as_secs_f32()),
    )
}

/// Decides when a stall is warned about, from successive looks.
#[derive(Default)]
pub(crate) struct Watchdog {
    /// Since when the main window has been shown with a frame pending and nothing presented.
    pending_since: Option<Instant>,
    /// The counters at the previous look.
    previous: Option<gpui_platform::RenderHealth>,
    /// Since when draws have been made with none presented.
    failing_since: Option<Instant>,
    /// Whether the previous look saw the window hidden, minimized, or occluded.
    was_suppressed: bool,
    /// When the window last returned from hidden/minimized/occluded, giving `since_request` one `STALL` grace window.
    resumed_at: Option<Instant>,
    last_warning: Option<Instant>,
}

impl Watchdog {
    /// The stall to warn about now, if any: what stopped, in words.
    pub(crate) fn look(
        &mut self,
        now: Instant,
        health: &gpui_platform::RenderHealth,
        window: Option<WindowState>,
    ) -> Option<String> {
        let previous = self.previous.replace(health.clone());
        let Some(window) = window.filter(WindowState::shown) else {
            self.pending_since = None;
            self.failing_since = None;
            self.was_suppressed = true;
            self.resumed_at = None;
            return None;
        };
        if self.was_suppressed {
            self.was_suppressed = false;
            self.resumed_at = Some(now);
        }
        let in_resume_grace = self
            .resumed_at
            .is_some_and(|at| now.saturating_duration_since(at) < STALL);
        let presented = previous
            .as_ref()
            .is_none_or(|previous| health.frames_presented > previous.frames_presented);
        let drew = previous
            .as_ref()
            .is_some_and(|previous| health.draws > previous.draws);

        if window.pending_frame && !presented {
            self.pending_since.get_or_insert(now);
        } else {
            self.pending_since = None;
        }
        if drew && !presented {
            self.failing_since.get_or_insert(now);
        } else if presented {
            self.failing_since = None;
        }

        let stalled_for = |since: Option<Instant>| since.filter(|since| now - *since >= STALL);
        let mut causes = Vec::new();
        if let Some(since) = stalled_for(self.pending_since) {
            causes.push(format!(
                "a frame has been pending for {:.0}s with none presented",
                (now - since).as_secs_f32()
            ));
        }
        if let Some(since) = stalled_for(self.failing_since) {
            causes.push(format!(
                "draws for {:.0}s reached the screen none of the time",
                (now - since).as_secs_f32()
            ));
        }
        if health.since_vsync_tick.is_some_and(|since| since >= STALL) {
            causes.push(format!(
                "the vsync thread last ticked {} ago",
                secs(health.since_vsync_tick)
            ));
        }
        if !in_resume_grace && health.since_request.is_some_and(|since| since >= STALL) {
            causes.push(format!(
                "no frame was requested for {}",
                secs(health.since_request)
            ));
        }
        if causes.is_empty() {
            return None;
        }
        if self
            .last_warning
            .is_some_and(|last| now - last < STALL_REPEAT)
        {
            return None;
        }
        self.last_warning = Some(now);
        Some(format!(
            "window stalled: {}; window focused={} occluded={}; {}",
            causes.join("; "),
            window.focused,
            window.occluded,
            describe(health)
        ))
    }
}

/// The platform's counters as one part of a line.
pub(crate) fn describe(health: &gpui_platform::RenderHealth) -> String {
    format!(
        "requested={} draws={} presented={} failures={} skipped_device_lost={} no_callback={} deferred={} \
         device_losses={} recoveries={} recovery_failures={} vsync_restarts={} since_present={} since_request={} \
         since_vsync={} since_wake={} last_error={}",
        health.frames_requested,
        health.draws,
        health.frames_presented,
        health.draw_failures,
        health.draws_skipped_device_lost,
        health.missing_frame_callback,
        health.reentrant_draws_deferred,
        health.device_losses,
        health.device_recoveries,
        health.device_recovery_failures,
        health.vsync_restarts,
        secs(health.since_present),
        secs(health.since_request),
        secs(health.since_vsync_tick),
        secs(health.since_wake),
        health.last_error.as_deref().unwrap_or("none"),
    )
}

/// Starts the health line and the watchdogs for the main `window`.
pub(crate) fn start(window: AnyWindowHandle, cx: &mut App) {
    let started = Instant::now();
    spawn_ui_watch(started);
    cx.spawn(async move |cx| {
        let mut watchdog = Watchdog::default();
        let mut line_from = gpui_platform::render_health();
        let mut dispatches_from = crate::net::GATEWAY_DISPATCHES.load(Ordering::Relaxed);
        let mut looks = 0u64;
        loop {
            cx.background_executor().timer(WATCH).await;
            UI_BEAT_MS.store(started.elapsed().as_millis() as u64 + 1, Ordering::Relaxed);
            let health = gpui_platform::render_health();
            let state = cx.update(|cx| window_state(window, cx));
            if let Some(warning) = watchdog.look(Instant::now(), &health, state) {
                tracing::warn!(target: "cloudcord::health", "{warning}");
            }
            looks += 1;
            if !looks.is_multiple_of(LINE_EVERY) {
                continue;
            }
            let process = cx
                .background_executor()
                .spawn(async { process_counters() })
                .await;
            let dispatches = crate::net::GATEWAY_DISPATCHES.load(Ordering::Relaxed);
            let state = state.unwrap_or_default();
            tracing::debug!(
                target: "cloudcord::health",
                "health: frames requested={} drawn={} presented={} failed={} in the last minute; \
                 window focused={} visible={} minimized={} occluded={} pending_frame={}; \
                 private={} MiB threads={} handles={} gdi={} user={}; gateway {} dispatches={}; uptime={}s; {}",
                health.frames_requested - line_from.frames_requested,
                health.draws - line_from.draws,
                health.frames_presented - line_from.frames_presented,
                health.draw_failures - line_from.draw_failures,
                state.focused,
                state.visible,
                state.minimized,
                state.occluded,
                state.pending_frame,
                process.private_bytes / (1024 * 1024),
                process.threads,
                process.handles,
                process.gdi_objects,
                process.user_objects,
                gateway_state(),
                dispatches - dispatches_from,
                started.elapsed().as_secs(),
                describe(&health),
            );
            line_from = health;
            dispatches_from = dispatches;
        }
    })
    .detach();
}

/// Warns from a thread of its own when the UI task above has stopped running.
fn spawn_ui_watch(started: Instant) {
    let _ = std::thread::Builder::new()
        .name("health-watch".to_owned())
        .spawn(move || {
            let mut warned_at: Option<Instant> = None;
            loop {
                std::thread::sleep(WATCH);
                let beat = UI_BEAT_MS.load(Ordering::Relaxed);
                if beat == 0 {
                    continue;
                }
                let now_ms = started.elapsed().as_millis() as u64 + 1;
                let stuck = Duration::from_millis(now_ms.saturating_sub(beat));
                if stuck < UI_STUCK {
                    warned_at = None;
                    continue;
                }
                if warned_at.is_some_and(|at| at.elapsed() < STALL_REPEAT) {
                    continue;
                }
                warned_at = Some(Instant::now());
                tracing::warn!(
                    target: "cloudcord::health",
                    "the UI thread has not run its health task for {:.0}s; {}",
                    stuck.as_secs_f32(),
                    describe(&gpui_platform::render_health())
                );
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(pending_frame: bool) -> Option<WindowState> {
        Some(WindowState {
            focused: true,
            visible: true,
            minimized: false,
            occluded: false,
            pending_frame,
        })
    }

    fn health(draws: u64, presented: u64) -> gpui_platform::RenderHealth {
        gpui_platform::RenderHealth {
            draws,
            frames_presented: presented,
            since_vsync_tick: Some(Duration::from_millis(5)),
            since_request: Some(Duration::from_millis(5)),
            ..Default::default()
        }
    }

    #[test]
    fn a_pending_frame_that_is_never_presented_is_warned_about_once_a_minute() {
        let mut watchdog = Watchdog::default();
        let start = Instant::now();
        assert_eq!(watchdog.look(start, &health(10, 10), shown(true)), None);
        // Nothing presented from here on while a frame stays pending.
        assert_eq!(
            watchdog.look(start + WATCH, &health(10, 10), shown(true)),
            None
        );
        let warning = watchdog
            .look(start + WATCH * 3, &health(10, 10), shown(true))
            .expect("a stall after ten seconds");
        assert!(warning.contains("pending"), "{warning}");
        assert_eq!(
            watchdog.look(start + WATCH * 4, &health(10, 10), shown(true)),
            None,
            "not again within the minute"
        );
    }

    #[test]
    fn draws_that_never_reach_the_screen_are_a_stall() {
        let mut watchdog = Watchdog::default();
        let start = Instant::now();
        watchdog.look(start, &health(10, 10), shown(false));
        watchdog.look(start + WATCH, &health(20, 10), shown(false));
        let warning = watchdog
            .look(start + WATCH * 3, &health(30, 10), shown(false))
            .expect("failing draws");
        assert!(warning.contains("reached the screen none"), "{warning}");
    }

    #[test]
    fn an_idle_window_and_a_hidden_one_are_not_stalls() {
        let mut watchdog = Watchdog::default();
        let start = Instant::now();
        for look in 0..10 {
            // Idle: nothing pending, nothing drawn.
            assert_eq!(
                watchdog.look(start + WATCH * look, &health(10, 10), shown(false)),
                None
            );
        }
        let minimized = Some(WindowState {
            minimized: true,
            pending_frame: true,
            ..shown(true).unwrap()
        });
        for look in 10..20 {
            assert_eq!(
                watchdog.look(start + WATCH * look, &health(10, 10), minimized),
                None
            );
        }
    }

    #[test]
    fn a_stopped_vsync_thread_is_a_stall() {
        let mut watchdog = Watchdog::default();
        let mut stopped = health(10, 10);
        stopped.since_vsync_tick = Some(Duration::from_secs(30));
        let warning = watchdog
            .look(Instant::now(), &stopped, shown(false))
            .expect("vsync stopped");
        assert!(warning.contains("vsync"), "{warning}");
    }

    #[test]
    fn an_occluded_window_with_deferred_frames_does_not_warn_or_trip_on_resume() {
        let mut watchdog = Watchdog::default();
        let start = Instant::now();
        let occluded = Some(WindowState {
            focused: false,
            visible: true,
            minimized: false,
            occluded: true,
            pending_frame: true,
        });
        let mut quiet = health(10, 10);
        quiet.since_request = Some(Duration::from_secs(60));
        for look in 0..6 {
            assert_eq!(watchdog.look(start + WATCH * look, &quiet, occluded), None);
        }
        // Immediately upon uncovering, stale `since_request` from occlusion gets one grace window.
        assert_eq!(
            watchdog.look(start + WATCH * 6, &quiet, shown(true)),
            None
        );
    }
}
