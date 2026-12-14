//! The captcha page and the relay against a real WebView2, on a hidden owner window. Ignored by default: it needs
//! WebView2 and the network, and it must run on the hidden desktop (`cargo xtask headless <test exe> --ignored`), never
//! on the visible one.
//!
//! No captcha is solved here. The widget is rendered with hCaptcha's published test sitekey and left alone (nothing
//! clicks it), and the relay is shown to pass a fake token that the test's own page posts.

#![cfg(windows)]

use dc_webhost::{CaptchaEvent, HostEvent, WebHost, captcha_event};
use raw_window_handle::{
    HandleError, HasWindowHandle, RawWindowHandle, Win32WindowHandle, WindowHandle,
};
use std::num::NonZeroIsize;
use std::time::{Duration, Instant};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, DispatchMessageW, MSG, PM_REMOVE, PeekMessageW,
    TranslateMessage, WS_OVERLAPPED, WS_VISIBLE,
};
use windows::core::w;

/// A desktop Chromium user agent for the captcha page.
const AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/152.0.0.0 Safari/537.36";

/// The owner window the surfaces need, shown on the hidden desktop the test runs on.
struct Owner(windows::Win32::Foundation::HWND);

impl Owner {
    fn new() -> Self {
        Self::sized(400, 300)
    }

    fn sized(width: i32, height: i32) -> Self {
        // SAFETY: a plain STATIC window on this thread.
        let hwnd = unsafe {
            CreateWindowExW(
                Default::default(),
                w!("STATIC"),
                w!("owner"),
                // Shown (on the hidden desktop this runs on): a surface owned by a hidden window stays hidden too.
                WS_OVERLAPPED | WS_VISIBLE,
                0,
                0,
                width,
                height,
                None,
                None,
                None,
                None,
            )
        }
        .expect("owner window");
        Self(hwnd)
    }
}

impl Drop for Owner {
    fn drop(&mut self) {
        // SAFETY: made on this thread.
        unsafe {
            let _ = DestroyWindow(self.0);
        }
    }
}

impl HasWindowHandle for Owner {
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
        let handle = Win32WindowHandle::new(NonZeroIsize::new(self.0.0 as isize).expect("handle"));
        // SAFETY: the window lives as long as the owner.
        Ok(unsafe { WindowHandle::borrow_raw(RawWindowHandle::Win32(handle)) })
    }
}

/// Progress lines go to the file named by `GRAVECORD_TEST_LOG` too: on the hidden desktop the console output is lost.
fn note(line: &str) {
    eprintln!("step: {line}");
    if let Some(path) = std::env::var_os("GRAVECORD_TEST_LOG") {
        use std::io::Write;
        if let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
        {
            let _ = writeln!(file, "{line}");
        }
    }
}

/// The crate's own debug lines go to the same log file.
fn log_steps() {
    let Some(path) = std::env::var_os("GRAVECORD_TEST_LOG") else {
        return;
    };
    let writer = move || {
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .expect("log file")
    };
    let _ = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::DEBUG)
        .with_ansi(false)
        .with_writer(writer)
        .try_init();
}

/// The owner's thread must keep pumping: the surface's popup is owned by this window, and showing it sends messages here.
fn pump_owner() {
    let mut message = MSG::default();
    // SAFETY: plain message loop calls on the thread that made the owner window.
    unsafe {
        while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
}

fn wait_for(
    host: &WebHost,
    within: Duration,
    want: impl Fn(&HostEvent) -> bool,
) -> Option<HostEvent> {
    let start = Instant::now();
    while start.elapsed() < within {
        pump_owner();
        for event in host.poll() {
            note(&format!("event: {event:?}"));
            if let HostEvent::Failed(why) = &event {
                panic!("the surface failed: {why}");
            }
            if want(&event) {
                return Some(event);
            }
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    None
}

#[test]
#[ignore = "needs WebView2 and network; run on the hidden desktop"]
fn the_captcha_page_loads_and_the_relay_passes_a_fake_token() {
    log_steps();
    let owner = Owner::new();
    note("owner window made");
    // WebView2's setup can wait on the owner's thread for good on a desktop it cannot use: end the run, never hang.
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_secs(120));
        note("watchdog: the surface never came up");
        std::process::exit(3);
    });
    let dir = std::env::temp_dir().join(format!("gravecord-webhost-test-{}", std::process::id()));

    // hCaptcha's public test sitekey. The widget renders; nobody clicks it.
    // `GRAVECORD_TEST_SITEKEY` and `GRAVECORD_TEST_DATA_DIR` reproduce a given challenge and profile; the default is
    // hCaptcha's test sitekey in a new folder.
    let sitekey = std::env::var("GRAVECORD_TEST_SITEKEY")
        .unwrap_or_else(|_| "10000000-ffff-ffff-ffff-000000000001".to_owned());
    let captcha_dir = std::env::var_os("GRAVECORD_TEST_DATA_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| dir.join("captcha"));
    note(&format!(
        "sitekey {sitekey}, data in {}",
        captcha_dir.display()
    ));
    let host = WebHost::captcha(
        &owner,
        captcha_dir,
        dc_webhost::Placement::whole(dc_webhost::Area::logical((0., 0., 302., 78.), 1.)),
        &sitekey,
        Some("test-rqdata"),
        false,
        Some(AGENT),
    )
    .expect("captcha surface");
    note("captcha surface made");
    note("waiting for the widget");
    let rendered = wait_for(&host, Duration::from_secs(40), |event| {
        captcha_event(event) == Some(CaptchaEvent::Rendered)
    });
    if rendered.is_none() {
        // The surface thread may still be inside WebView2's setup: dropping the host would wait for it.
        note("the widget did not report in time");
        std::mem::forget(host);
        std::process::exit(2);
    }
    assert!(
        rendered.is_some(),
        "the widget page did not report a rendered widget"
    );
    assert!(
        host.poll()
            .iter()
            .all(|event| !matches!(captcha_event(event), Some(CaptchaEvent::Solved(_)))),
        "nothing may solve it"
    );
    note("widget rendered");
    // A picture of the widget, for whoever runs this: the page draws it a moment after it says it rendered.
    if let Some(path) = std::env::var_os("GRAVECORD_TEST_PNG") {
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(4) {
            pump_owner();
            std::thread::sleep(Duration::from_millis(50));
        }
        host.capture();
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(10) {
            pump_owner();
            if let Some(png) = host.take_still() {
                std::fs::write(&path, png).expect("picture written");
                note("picture saved");
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
    drop(host);

    // The relay passes what a framed page posts, under that page's own origin, which is never the captcha origin.
    let relay = WebHost::new(
        &owner,
        dir.join("relay"),
        dc_webhost::Placement::whole(dc_webhost::Area::logical((0., 0., 300., 200.), 1.)),
    )
    .expect("relay surface");
    wait_for(&relay, Duration::from_secs(20), |event| {
        matches!(event, HostEvent::Ready)
    })
    .expect("relay ready");
    note("relay ready");
    relay
        .open("data:text/html,<script>parent.postMessage({token:'FAKE-RELAY-TOKEN'},'*')</script>");
    note("relay posted");
    let message = wait_for(&relay, Duration::from_secs(20), |event| {
        matches!(event, HostEvent::Message { .. })
    })
    .expect("the relay passed the message");
    let HostEvent::Message { data, .. } = &message else {
        unreachable!()
    };
    assert_eq!(data["token"], "FAKE-RELAY-TOKEN");
    assert_eq!(
        captcha_event(&message),
        None,
        "a framed page's message is not a captcha answer"
    );
    note("relay passed the fake token");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A runtime that cannot start must say so: run with `WEBVIEW2_BROWSER_EXECUTABLE_FOLDER` naming an empty folder, or
/// with `GRAVECORD_TEST_DATA_DIR` naming a folder that cannot be written. Exits 0 when the surface reported a failure,
/// 2 when the widget rendered after all, 3 when nothing was reported.
#[test]
#[ignore = "needs a broken WebView2 setup; run on the hidden desktop"]
fn a_runtime_that_cannot_start_reports_a_failure() {
    log_steps();
    let owner = Owner::new();
    note(&format!("runtime: {:?}", dc_webhost::runtime()));
    let dir = std::env::var_os("GRAVECORD_TEST_DATA_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            std::env::temp_dir().join(format!("gravecord-webhost-fail-{}", std::process::id()))
        });
    note(&format!("data dir: {}", dir.display()));
    let host = WebHost::captcha(
        &owner,
        dir,
        dc_webhost::Placement::whole(dc_webhost::Area::logical((0., 0., 302., 78.), 1.)),
        "10000000-ffff-ffff-ffff-000000000001",
        None,
        false,
        Some(AGENT),
    )
    .expect("the surface thread starts");
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(60) {
        pump_owner();
        for event in host.poll() {
            note(&format!("after {:?}: {event:?}", start.elapsed()));
            if let HostEvent::Failed(_) = event {
                std::mem::forget(host);
                std::process::exit(0);
            }
            if captcha_event(&event) == Some(CaptchaEvent::Rendered) {
                std::mem::forget(host);
                std::process::exit(2);
            }
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    note("nothing reported in 60 s");
    std::mem::forget(host);
    std::process::exit(3);
}

/// A page whose hCaptcha script never arrives (run with
/// `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=--host-resolver-rules=MAP js.hcaptcha.com 10.255.255.1`): the widget never
/// reports, and once the host is dropped its window leaves the screen at once. Exits 0 when the window went within
/// 2 s, 4 when it stayed.
#[test]
#[ignore = "needs a blocked hCaptcha host; run on the hidden desktop"]
fn a_stuck_page_leaves_the_screen_when_dropped() {
    use windows::Win32::UI::WindowsAndMessaging::{IsWindow, IsWindowVisible};
    log_steps();
    let owner = Owner::new();
    let dir = std::env::temp_dir().join(format!("gravecord-webhost-stuck-{}", std::process::id()));
    let host = WebHost::captcha(
        &owner,
        dir,
        dc_webhost::Placement::whole(dc_webhost::Area::logical((0., 0., 302., 78.), 1.)),
        "a9b5fb07-92ff-493f-86fe-352a2803b3df",
        None,
        false,
        Some(AGENT),
    )
    .expect("captcha surface");
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(8) {
        pump_owner();
        for event in host.poll() {
            note(&format!("event: {event:?}"));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let shown = host.shown();
    note(&format!("before drop: {shown:?}"));
    let window = windows::Win32::Foundation::HWND(shown.window as *mut std::ffi::c_void);
    drop(host);
    let dropped = Instant::now();
    while dropped.elapsed() < Duration::from_secs(10) {
        pump_owner();
        // SAFETY: reads of a window handle; a destroyed one reads as not a window.
        let (alive, visible) = unsafe {
            (
                IsWindow(Some(window)).as_bool(),
                IsWindowVisible(window).as_bool(),
            )
        };
        if !alive || !visible {
            note(&format!(
                "gone after {:?} (alive {alive})",
                dropped.elapsed()
            ));
            std::process::exit(if dropped.elapsed() < Duration::from_secs(2) {
                0
            } else {
                4
            });
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    note("the window stayed on screen for 10 s after the drop");
    std::process::exit(4);
}

/// The image challenge opens in a surface grown to hold it: the widget renders in the 302 x 78 slot, the test opens the
/// challenge (`hcaptcha.execute`, as a click on the checkbox does), the app's answer to `Challenge(true)` is to spread
/// the surface over the window with the checkbox kept in its slot, and the page centres the challenge and dims the rest. `GRAVECORD_TEST_PNG` names the picture
/// before; the one after has `-open` added. Nothing is solved.
#[test]
#[ignore = "needs WebView2 and network; run on the hidden desktop"]
fn the_challenge_opens_in_a_surface_grown_to_hold_it() {
    log_steps();
    let owner = Owner::sized(1000, 900);
    let sitekey = std::env::var("GRAVECORD_TEST_SITEKEY")
        .unwrap_or_else(|_| "10000000-ffff-ffff-ffff-000000000001".to_owned());
    let dir = std::env::temp_dir().join(format!(
        "gravecord-webhost-challenge-{}",
        std::process::id()
    ));
    let slot =
        dc_webhost::Placement::whole(dc_webhost::Area::logical((349., 528.5, 302., 78.), 1.));
    let host = WebHost::captcha(&owner, dir, slot, &sitekey, None, false, Some(AGENT))
        .expect("captcha surface");
    let picture = |host: &WebHost, suffix: &str| {
        let Some(path) = std::env::var_os("GRAVECORD_TEST_PNG") else {
            return;
        };
        let path = std::path::PathBuf::from(path);
        let path = path.with_file_name(format!(
            "{}{suffix}.png",
            path.file_stem().unwrap_or_default().to_string_lossy()
        ));
        host.capture();
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(10) {
            pump_owner();
            if let Some(png) = host.take_still() {
                std::fs::write(&path, png).expect("picture written");
                note(&format!("picture saved: {}", path.display()));
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    };
    let rendered = wait_for(&host, Duration::from_secs(40), |event| {
        captcha_event(event) == Some(CaptchaEvent::Rendered)
    });
    if rendered.is_none() {
        note("the widget did not report in time");
        std::mem::forget(host);
        std::process::exit(2);
    }
    std::thread::sleep(Duration::from_secs(2));
    picture(&host, "");
    host.evaluate("hcaptcha.execute(window.captchaId)");
    let mut opened = wait_for(&host, Duration::from_secs(15), |event| {
        matches!(
            captcha_event(event),
            Some(CaptchaEvent::Challenge(true) | CaptchaEvent::Solved(_))
        )
    });
    if opened
        .as_ref()
        .is_some_and(|event| matches!(captcha_event(event), Some(CaptchaEvent::Solved(_))))
    {
        // hCaptcha let this run pass without a challenge (test keys always do): a stand-in frame of the challenge's
        // shape, addressed as hCaptcha addresses it, shows how the page places it.
        note("passed without a challenge: a stand-in challenge frame is placed instead");
        host.evaluate(
            "const d=document.createElement('div');d.style.cssText='position:absolute;top:0;left:0';             const f=document.createElement('iframe');f.src='about:blank#frame=challenge';             f.style.cssText='width:400px;height:600px;border:0;background:#fff';             d.appendChild(f);document.body.appendChild(d);tell({challenge:true})",
        );
        opened = wait_for(&host, Duration::from_secs(15), |event| {
            captcha_event(event) == Some(CaptchaEvent::Challenge(true))
        });
    }
    if opened.is_none() {
        note("no challenge opened");
        std::mem::forget(host);
        std::process::exit(5);
    }
    // As the login dialog does: the surface spreads over the window and the checkbox keeps its slot.
    host.set_placement(dc_webhost::Placement::whole(dc_webhost::Area::logical(
        (0., 0., 1000., 900.),
        1.,
    )));
    host.evaluate("slotAt(349,528.5)");
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(5) {
        pump_owner();
        for event in host.poll() {
            note(&format!("event: {event:?}"));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    note(&format!("grown: {:?}", host.shown()));
    picture(&host, "-open");
    note("challenge shown");
    std::mem::forget(host);
    std::process::exit(0);
}
