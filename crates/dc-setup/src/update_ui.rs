//! Lightweight frameless updater splash shown during in-place app updates (`--silent --launch`).
//! Opens in a few milliseconds before `payload::load` unpacks the zstd archive, shows live phases
//! and progress, surfaces when the user clicks `cloudcord.exe` again mid-update, and offers clear
//! Retry / Open / Copy / Close actions if an install cannot complete.
#![allow(unsafe_code)]

use crate::draw::{self, ButtonView, Face, Fonts, Palette, Scale};
use crate::install;
use crate::paths::{self, Options};
use crate::payload;
use crate::{winsys, wording};
use image::{AnimationDecoder, codecs::webp::WebPDecoder};
use std::ffi::c_void;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

const WM_STATE: u32 = WM_APP + 1;
const WM_FINISHED: u32 = WM_APP + 2;
const WM_BRING_FRONT: u32 = WM_APP + 3;
const TIMER_ANIM: usize = 1;
const TIMER_COPIED: usize = 2;

/// Matches `app/src/ui/update_splash.rs` (`300 x 350` frameless centered card).
const WIDTH: i32 = 300;
const HEIGHT: i32 = 350;
/// Sentinel progress value indicating an indeterminate sliding bar.
const INDETERMINATE: u32 = u32::MAX;
/// `--account-grey` (`0x282b30`) matching `update_splash.rs`.
const SPLASH_BG: (u8, u8, u8) = (0x28, 0x2b, 0x30);
const SPLASH_BORDER: (u8, u8, u8) = (0x3a, 0x3e, 0x45);
const SPLASH_TRACK: (u8, u8, u8) = (0x3c, 0x40, 0x46);
const SPLASH_MUTED: (u8, u8, u8) = (0xb5, 0xba, 0xc1);

/// Embedded 200 x 200 @ 60 fps CloudCord soil-gravestone loop shared with `app/src/spinner.rs`.
const SPINNER_WEBP: &[u8] = include_bytes!("../../../app/assets/branding/gravecord/spinner.webp");
const SPINNER_FPS: f32 = 60.0;
const SPINNER_SLOT: i32 = 200;

/// Decoded animation frames pre-composited over [`SPLASH_BG`] as 32-bit top-down BGRX DIBs so
/// `StretchDIBits` paints any DPI cleanly with zero per-frame allocation.
struct SpinnerClip {
    width: u32,
    height: u32,
    frames: Vec<Vec<u8>>,
}

impl SpinnerClip {
    fn decode() -> Option<Self> {
        let decoder = WebPDecoder::new(Cursor::new(SPINNER_WEBP)).ok()?;
        let decoded = decoder.into_frames().collect_frames().ok()?;
        let first = decoded.first()?;
        let (width, height) = first.buffer().dimensions();
        if width == 0 || height == 0 {
            return None;
        }
        let (bg_r, bg_g, bg_b) = (
            SPLASH_BG.0 as u32,
            SPLASH_BG.1 as u32,
            SPLASH_BG.2 as u32,
        );
        let mut frames = Vec::with_capacity(decoded.len());
        for frame in decoded {
            let (num, den) = frame.delay().numer_denom_ms();
            let ms = if den == 0 {
                0.0
            } else {
                num as f32 / den as f32
            };
            let repeats = ((ms * SPINNER_FPS / 1000.0).round() as usize).max(1);
            let raw = frame.into_buffer().into_raw();
            let mut bgrx = Vec::with_capacity(raw.len());
            for &[r, g, b, a] in raw.as_chunks::<4>().0 {
                let alpha = a as u32;
                let inv = 255 - alpha;
                let out_r = ((r as u32 * alpha + bg_r * inv + 127) / 255) as u8;
                let out_g = ((g as u32 * alpha + bg_g * inv + 127) / 255) as u8;
                let out_b = ((b as u32 * alpha + bg_b * inv + 127) / 255) as u8;
                bgrx.extend_from_slice(&[out_b, out_g, out_r, 0]);
            }
            for _ in 1..repeats {
                frames.push(bgrx.clone());
            }
            frames.push(bgrx);
        }
        (!frames.is_empty()).then_some(Self {
            width,
            height,
            frames,
        })
    }

    unsafe fn draw(&self, hdc: HDC, frame_index: usize, left: i32, top: i32, size: i32) {
        let pixels = &self.frames[frame_index % self.frames.len()];
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: self.width as i32,
                biHeight: -(self.height as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        unsafe {
            let prev_mode = SetStretchBltMode(hdc, HALFTONE);
            let _ = SetBrushOrgEx(hdc, 0, 0, None);
            let _ = StretchDIBits(
                hdc,
                left,
                top,
                size,
                size,
                0,
                0,
                self.width as i32,
                self.height as i32,
                Some(pixels.as_ptr() as *const c_void),
                &info,
                DIB_RGB_COLORS,
                SRCCOPY,
            );
            SetStretchBltMode(hdc, STRETCH_BLT_MODE(prev_mode));
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Button {
    Retry,
    LaunchOld,
    Copy,
    Close,
}

struct Shared {
    permille: AtomicU32,
    status: Mutex<String>,
    detail: Mutex<String>,
    version: Mutex<Option<String>>,
    failed: Mutex<Option<String>>,
    busy: AtomicBool,
    close_hint: AtomicBool,
    exit_code: AtomicU32,
    lock: Mutex<Option<winsys::SetupLock>>,
}

impl Default for Shared {
    fn default() -> Self {
        Self {
            permille: AtomicU32::new(INDETERMINATE),
            status: Mutex::new("Installing update\u{2026}".into()),
            detail: Mutex::new("Checking update package\u{2026}".into()),
            version: Mutex::new(None),
            failed: Mutex::new(None),
            busy: AtomicBool::new(true),
            close_hint: AtomicBool::new(false),
            exit_code: AtomicU32::new(0),
            lock: Mutex::new(None),
        }
    }
}

impl Shared {
    fn set_stage(&self, hwnd: HWND, permille: u32, status: &str, detail: &str) {
        self.permille.store(permille, Ordering::Relaxed);
        if let Ok(mut s) = self.status.lock() {
            *s = status.to_owned();
        }
        if let Ok(mut d) = self.detail.lock() {
            *d = detail.to_owned();
        }
        post(hwnd, WM_STATE);
    }

    fn set_version(&self, version: &str) {
        if let Some(label) = wording::version_label(version)
            && let Ok(mut slot) = self.version.lock()
        {
            *slot = Some(label);
        }
    }
}

fn post(hwnd: HWND, msg: u32) {
    if !hwnd.0.is_null() {
        unsafe {
            let _ = PostMessageW(Some(hwnd), msg, WPARAM(0), LPARAM(0));
        }
    }
}

struct SplashApp {
    hwnd: HWND,
    scale: Scale,
    fonts: Fonts,
    exe: PathBuf,
    dir: PathBuf,
    options: Options,
    shared: Arc<Shared>,
    spinner: Arc<OnceLock<SpinnerClip>>,
    started: Instant,
    fixed_frame: Option<usize>,
    hover: Option<Button>,
    pressed: Option<Button>,
    tracking: bool,
    copied: Option<bool>,
}

impl SplashApp {
    fn px(&self, value: i32) -> i32 {
        self.scale.px(value)
    }

    fn rect(&self, left: i32, top: i32, right: i32, bottom: i32) -> RECT {
        self.scale.rect(left, top, right, bottom)
    }

    fn is_failed(&self) -> bool {
        self.shared.failed.lock().ok().is_some_and(|f| f.is_some())
    }

    fn can_launch_existing(&self) -> bool {
        self.dir.join("cloudcord.exe").is_file()
    }

    fn buttons(&self) -> Vec<(Button, RECT)> {
        if !self.is_failed() {
            return Vec::new();
        }
        let mut out = vec![(Button::Retry, self.rect(24, 248, 276, 282))];
        if self.can_launch_existing() {
            out.push((Button::LaunchOld, self.rect(24, 290, 146, 322)));
            out.push((Button::Copy, self.rect(154, 290, 218, 322)));
            out.push((Button::Close, self.rect(224, 290, 276, 322)));
        } else {
            out.push((Button::Copy, self.rect(24, 290, 146, 322)));
            out.push((Button::Close, self.rect(154, 290, 276, 322)));
        }
        out
    }

    fn hit(&self, x: i32, y: i32) -> Option<Button> {
        self.buttons().into_iter().find_map(|(button, rect)| {
            (x >= rect.left && x < rect.right && y >= rect.top && y < rect.bottom).then_some(button)
        })
    }

    fn face(&self, id: Button) -> Face {
        Face {
            hover: self.hover == Some(id),
            pressed: self.pressed == Some(id),
            focus: false,
        }
    }

    fn repaint(&self) {
        if !self.hwnd.0.is_null() {
            unsafe {
                let _ = InvalidateRect(Some(self.hwnd), None, false);
            }
        }
    }

    fn start_worker(&mut self) {
        if let Ok(mut failed) = self.shared.failed.lock() {
            *failed = None;
        }
        self.shared.busy.store(true, Ordering::Release);
        self.shared.close_hint.store(false, Ordering::Relaxed);
        self.shared.exit_code.store(0, Ordering::Relaxed);
        self.hover = None;
        self.pressed = None;
        self.copied = None;
        self.shared.set_stage(
            self.hwnd,
            INDETERMINATE,
            "Installing update\u{2026}",
            "Checking update package\u{2026}",
        );
        let hwnd_raw = self.hwnd.0 as isize;
        let exe = self.exe.clone();
        let dir = self.dir.clone();
        let options = clone_options(&self.options);
        let shared = self.shared.clone();
        std::thread::spawn(move || {
            let hwnd = HWND(hwnd_raw as *mut c_void);
            match run_install_steps(&exe, &dir, &options, &shared, hwnd) {
                Ok(()) => {
                    shared.busy.store(false, Ordering::Release);
                    shared.exit_code.store(0, Ordering::Relaxed);
                    post(hwnd, WM_FINISHED);
                }
                Err(error) => {
                    let message = format!("{error:#}");
                    crate::log_failure(&message);
                    if let Ok(mut slot) = shared.failed.lock() {
                        *slot = Some(message);
                    }
                    shared.busy.store(false, Ordering::Release);
                    shared.exit_code.store(1, Ordering::Relaxed);
                    post(hwnd, WM_FINISHED);
                }
            }
        });
    }

    fn click(&mut self, button: Button) {
        match button {
            Button::Retry => {
                // Re-acquire setup claim if it was released before failure.
                let needs_lock = self.shared.lock.lock().ok().is_some_and(|l| l.is_none());
                if needs_lock {
                    let hwnd_raw = self.hwnd.0 as isize;
                    let lock = winsys::SetupLock::try_claim(&self.dir, move || {
                        post(HWND(hwnd_raw as *mut c_void), WM_BRING_FRONT);
                    });
                    if lock.is_none() {
                        unsafe {
                            let _ = DestroyWindow(self.hwnd);
                        }
                        return;
                    }
                    if let Ok(mut slot) = self.shared.lock.lock() {
                        *slot = lock;
                    }
                }
                self.start_worker();
            }
            Button::LaunchOld => {
                if let Ok(mut slot) = self.shared.lock.lock() {
                    *slot = None;
                }
                winsys::launch(&self.dir.join("cloudcord.exe"), &self.dir);
                unsafe {
                    let _ = DestroyWindow(self.hwnd);
                }
            }
            Button::Copy => {
                let err = self
                    .shared
                    .failed
                    .lock()
                    .ok()
                    .and_then(|f| f.clone())
                    .unwrap_or_default();
                let ver = self
                    .shared
                    .version
                    .lock()
                    .ok()
                    .and_then(|v| v.clone())
                    .map(|v| format!(" {v}"))
                    .unwrap_or_default();
                let details = format!(
                    "cloudcord updater{ver}\nInstall folder: {}\n\n{err}",
                    self.dir.display()
                );
                self.copied = Some(winsys::copy_text(self.hwnd, &details));
                unsafe {
                    SetTimer(Some(self.hwnd), TIMER_COPIED, 2200, None);
                }
                self.repaint();
            }
            Button::Close => unsafe {
                let _ = DestroyWindow(self.hwnd);
            },
        }
    }

    unsafe fn paint(&self, hdc: HDC, client_w: i32, client_h: i32) {
        let mut colors = draw::palette();
        colors.window = draw::rgb(SPLASH_BG);
        colors.track = draw::rgb(SPLASH_TRACK);
        colors.muted = draw::rgb(SPLASH_MUTED);
        unsafe {
            SetBkMode(hdc, TRANSPARENT);
            let outer = RECT {
                left: 0,
                top: 0,
                right: client_w,
                bottom: client_h,
            };
            draw::fill(hdc, outer, colors.window);
            let pen = CreatePen(PS_SOLID, 1, draw::rgb(SPLASH_BORDER));
            let old_pen = SelectObject(hdc, pen.into());
            let old_brush = SelectObject(hdc, GetStockObject(NULL_BRUSH));
            let _ = Rectangle(hdc, 0, 0, client_w, client_h);
            SelectObject(hdc, old_brush);
            SelectObject(hdc, old_pen);
            let _ = DeleteObject(pen.into());

            if let Some(error) = self.shared.failed.lock().ok().and_then(|f| f.clone()) {
                self.paint_failed(hdc, &colors, &error);
            } else {
                self.paint_progress(hdc, &colors);
            }
        }
    }

    unsafe fn paint_progress(&self, hdc: HDC, colors: &Palette) {
        let permille = self.shared.permille.load(Ordering::Relaxed);
        let status = self
            .shared
            .status
            .lock()
            .map(|s| s.clone())
            .unwrap_or_default();
        let detail = if self.shared.close_hint.load(Ordering::Relaxed) {
            "Finishing update \u{2014} please wait\u{2026}".to_owned()
        } else {
            self.shared
                .detail
                .lock()
                .map(|d| d.clone())
                .unwrap_or_default()
        };
        let version = self.shared.version.lock().ok().and_then(|v| v.clone());

        unsafe {
            let slot_size = self.px(SPINNER_SLOT);
            let slot_left = (self.px(WIDTH) - slot_size) / 2;
            let slot_top = self.px(14);
            let elapsed = self.started.elapsed().as_secs_f32();
            if let Some(clip) = self.spinner.get() {
                let frame = self
                    .fixed_frame
                    .unwrap_or_else(|| (elapsed * SPINNER_FPS) as usize % clip.frames.len());
                clip.draw(hdc, frame, slot_left, slot_top, slot_size);
            }

            draw::text(
                hdc,
                self.fonts.strong,
                colors.white,
                self.rect(20, 220, WIDTH - 20, 246),
                &status,
                DT_CENTER | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX | DT_END_ELLIPSIS,
            );

            // Progress bar: 180 x 8 centered (matches `app/src/ui/update_splash.rs`).
            let bar = self.rect(60, 256, 240, 264);
            let bar_w = bar.right - bar.left;
            let bar_h = bar.bottom - bar.top;
            draw::round(hdc, bar, bar_h / 2, colors.track);
            if permille == INDETERMINATE {
                let seg_w = (bar_w * 32 / 100).max(bar_h * 2);
                let cycle_secs = 1.45_f32;
                let phase = if self.fixed_frame.is_some() {
                    0.35
                } else {
                    (elapsed / cycle_secs).fract()
                };
                let travel = (bar_w + seg_w) as f32;
                let offset = (phase * travel).round() as i32 - seg_w;
                let left = (bar.left + offset).max(bar.left);
                let right = (bar.left + offset + seg_w).min(bar.right);
                if right > left + 1 {
                    draw::round(hdc, RECT { left, right, ..bar }, bar_h / 2, colors.brand);
                }
            } else {
                let clamped = permille.min(1000) as i32;
                if clamped > 0 {
                    let wide = (bar_w * clamped / 1000).max(bar_h);
                    draw::round(
                        hdc,
                        RECT {
                            right: bar.left + wide,
                            ..bar
                        },
                        bar_h / 2,
                        colors.brand,
                    );
                }
            }

            let sub = if permille != INDETERMINATE {
                format!("{detail} \u{2022} {}%", permille.min(1000) / 10)
            } else {
                detail
            };
            draw::text(
                hdc,
                self.fonts.caption,
                colors.muted,
                self.rect(20, 274, WIDTH - 20, 296),
                &sub,
                DT_CENTER | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX | DT_END_ELLIPSIS,
            );

            if let Some(ver) = version {
                draw::text(
                    hdc,
                    self.fonts.caption,
                    draw::rgb((0x7d, 0x82, 0x8c)),
                    self.rect(20, 318, WIDTH - 20, 338),
                    &format!("v{ver}"),
                    DT_CENTER | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX | DT_END_ELLIPSIS,
                );
            }
        }
    }

    unsafe fn paint_failed(&self, hdc: HDC, colors: &Palette, error: &str) {
        unsafe {
            let mark = self.rect(128, 36, 172, 80);
            draw::disc(hdc, mark, colors.danger);
            draw::text(
                hdc,
                self.fonts.title,
                colors.white,
                mark,
                "!",
                DT_CENTER | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX,
            );
            draw::text(
                hdc,
                self.fonts.strong,
                colors.white,
                self.rect(20, 94, WIDTH - 20, 120),
                "Update could not finish",
                DT_CENTER | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX,
            );
            let box_rect = self.rect(24, 130, WIDTH - 24, 232);
            draw::round(hdc, box_rect, self.px(8), colors.panel);
            let pad = self.px(10);
            draw::wrapped_centered(
                hdc,
                self.fonts.caption,
                colors.muted,
                RECT {
                    left: box_rect.left + pad,
                    top: box_rect.top + pad,
                    right: box_rect.right - pad,
                    bottom: box_rect.bottom - pad,
                },
                error,
            );
            let copy_label = match self.copied {
                Some(true) => "Copied",
                Some(false) => "Failed",
                None => "Copy",
            };
            for (button, rect) in self.buttons() {
                let (label, primary) = match button {
                    Button::Retry => ("Retry update", true),
                    Button::LaunchOld => ("Open cloudcord", false),
                    Button::Copy => (copy_label, false),
                    Button::Close => ("Close", false),
                };
                draw::button(
                    hdc,
                    &self.fonts,
                    colors,
                    self.scale,
                    &ButtonView {
                        rect,
                        label,
                        primary,
                        face: self.face(button),
                    },
                );
            }
        }
    }
}

fn clone_options(src: &Options) -> Options {
    Options {
        silent: src.silent,
        uninstall: src.uninstall,
        dir: src.dir.clone(),
        no_register: src.no_register,
        desktop: src.desktop,
        launch: src.launch,
        purge_data: src.purge_data,
        reg_key: src.reg_key.clone(),
        shortcut_name: src.shortcut_name.clone(),
        data_dir: src.data_dir.clone(),
        screenshot: None,
        screenshot_page: None,
        screenshot_progress: None,
        screenshot_dpi: None,
        screenshot_version: None,
        screenshot_button: None,
    }
}

fn run_install_steps(
    exe: &Path,
    dir: &Path,
    options: &Options,
    shared: &Shared,
    hwnd: HWND,
) -> anyhow::Result<()> {
    shared.set_stage(
        hwnd,
        INDETERMINATE,
        "Installing update\u{2026}",
        "Checking update package\u{2026}",
    );
    let payload::Loaded { archive, stub } = payload::load(exe)?;
    let archive = archive.ok_or_else(|| anyhow::anyhow!("this setup has no payload"))?;
    shared.set_version(&archive.version);

    let old = install::read_manifest(dir);
    let desktop = winsys::desktop_dir().ok();
    let plan = install::Plan::silent(dir.to_path_buf(), old.as_ref(), desktop.as_deref(), options);
    let app_exe = plan.dir.join("cloudcord.exe");

    shared.set_stage(
        hwnd,
        INDETERMINATE,
        "Installing update\u{2026}",
        "Closing cloudcord\u{2026}",
    );
    anyhow::ensure!(
        winsys::ask_to_close(&app_exe, Duration::from_secs(10)),
        "cloudcord is still running. Close it and click Retry update."
    );

    let mut last_pct = u32::MAX;
    let mut last_label = String::new();
    install::install(&archive, &stub, &plan, &mut |permille, label| {
        let pct = permille / 10;
        if pct != last_pct || label != last_label {
            last_pct = pct;
            last_label = label.to_owned();
            shared.set_stage(
                hwnd,
                permille,
                "Installing update\u{2026}",
                wording::step_words(label),
            );
        }
    })?;

    shared.set_stage(
        hwnd,
        1000,
        "Starting cloudcord\u{2026}",
        "Launching new version\u{2026}",
    );
    // Drop the installer lock before launching so the new `cloudcord.exe` never bounces back to us.
    if let Ok(mut slot) = shared.lock.lock() {
        *slot = None;
    }
    if options.launch {
        winsys::launch(&app_exe, &plan.dir);
        winsys::wait_for_app_start(&app_exe, Duration::from_secs(3));
    }
    Ok(())
}

fn lparam_point(lparam: LPARAM) -> (i32, i32) {
    let raw = lparam.0 as u32;
    ((raw & 0xffff) as i16 as i32, (raw >> 16) as i16 as i32)
}

unsafe extern "system" fn splash_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe {
        if message == WM_NCCREATE {
            let create = &*(lparam.0 as *const CREATESTRUCTW);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, create.lpCreateParams as isize);
            return DefWindowProcW(hwnd, message, wparam, lparam);
        }
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut SplashApp;
        if ptr.is_null() {
            return DefWindowProcW(hwnd, message, wparam, lparam);
        }
        let app = &mut *ptr;
        match message {
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let target = BeginPaint(hwnd, &mut ps);
                let mut client = RECT::default();
                let _ = GetClientRect(hwnd, &mut client);
                let w = client.right.max(app.px(WIDTH));
                let h = client.bottom.max(app.px(HEIGHT));
                let mem = CreateCompatibleDC(Some(target));
                let bmp = CreateCompatibleBitmap(target, w, h);
                let old = SelectObject(mem, bmp.into());
                app.paint(mem, w, h);
                let _ = BitBlt(target, 0, 0, w, h, Some(mem), 0, 0, SRCCOPY);
                SelectObject(mem, old);
                let _ = DeleteObject(bmp.into());
                let _ = DeleteDC(mem);
                let _ = EndPaint(hwnd, &ps);
                LRESULT(0)
            }
            WM_ERASEBKGND => LRESULT(1),
            WM_NCHITTEST => {
                let (sx, sy) = lparam_point(lparam);
                let mut pt = windows::Win32::Foundation::POINT { x: sx, y: sy };
                let _ = ScreenToClient(hwnd, &mut pt);
                if app.hit(pt.x, pt.y).is_some() {
                    LRESULT(HTCLIENT as isize)
                } else {
                    LRESULT(HTCAPTION as isize)
                }
            }
            WM_MOUSEMOVE => {
                if !app.tracking {
                    let mut tme = TRACKMOUSEEVENT {
                        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    let _ = TrackMouseEvent(&mut tme);
                    app.tracking = true;
                }
                let (x, y) = lparam_point(lparam);
                let over = app.hit(x, y);
                if app.hover != over {
                    app.hover = over;
                    app.repaint();
                }
                LRESULT(0)
            }
            draw::WM_MOUSELEAVE => {
                app.tracking = false;
                if app.hover.take().is_some() {
                    app.repaint();
                }
                LRESULT(0)
            }
            WM_LBUTTONDOWN => {
                let (x, y) = lparam_point(lparam);
                if let Some(button) = app.hit(x, y) {
                    app.pressed = Some(button);
                    SetCapture(hwnd);
                    app.repaint();
                }
                LRESULT(0)
            }
            WM_LBUTTONUP => {
                let (x, y) = lparam_point(lparam);
                let pressed = app.pressed.take();
                let _ = ReleaseCapture();
                app.repaint();
                if let (Some(pressed), Some(over)) = (pressed, app.hit(x, y))
                    && pressed == over
                {
                    app.click(over);
                }
                LRESULT(0)
            }
            WM_CAPTURECHANGED => {
                if app.pressed.take().is_some() {
                    app.repaint();
                }
                LRESULT(0)
            }
            WM_TIMER => {
                if wparam.0 == TIMER_ANIM {
                    if !app.is_failed() {
                        app.repaint();
                    }
                } else if wparam.0 == TIMER_COPIED {
                    let _ = KillTimer(Some(hwnd), TIMER_COPIED);
                    app.copied = None;
                    app.repaint();
                }
                LRESULT(0)
            }
            WM_STATE => {
                app.repaint();
                LRESULT(0)
            }
            WM_BRING_FRONT => {
                winsys::bring_to_front(hwnd);
                app.repaint();
                LRESULT(0)
            }
            WM_FINISHED => {
                if app.is_failed() {
                    let _ = KillTimer(Some(hwnd), TIMER_ANIM);
                    winsys::bring_to_front(hwnd);
                    app.repaint();
                } else {
                    let _ = DestroyWindow(hwnd);
                }
                LRESULT(0)
            }
            WM_CLOSE => {
                if app.shared.busy.load(Ordering::Acquire) {
                    app.shared.close_hint.store(true, Ordering::Relaxed);
                    app.repaint();
                } else {
                    let _ = DestroyWindow(hwnd);
                }
                LRESULT(0)
            }
            WM_DESTROY => {
                let _ = KillTimer(Some(hwnd), TIMER_ANIM);
                let _ = KillTimer(Some(hwnd), TIMER_COPIED);
                PostQuitMessage(0);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, message, wparam, lparam),
        }
    }
}

/// Runs an in-place app update (`--silent --launch`) behind an instant 300x350 dark Win32 splash.
/// Respects `CLOUDCORD_SETUP_SPLASH=0` (starts hidden until the user tries to open cloudcord again)
/// and `CLOUDCORD_SETUP_INACTIVE=1` (shown without stealing focus on autostart).
pub fn run_update(options: Options, exe: &Path, default_dir: PathBuf) -> anyhow::Result<i32> {
    let dir = match &options.dir {
        Some(chosen) => paths::resolve_from_disk(chosen).map_err(anyhow::Error::msg)?,
        None => default_dir,
    };
    let start_hidden = std::env::var_os("CLOUDCORD_SETUP_SPLASH").is_some_and(|v| v == "0");
    let start_inactive = std::env::var_os("CLOUDCORD_SETUP_INACTIVE").is_some_and(|v| v == "1");

    winsys::com_init();
    let shared = Arc::new(Shared::default());
    let hwnd_slot = Arc::new(std::sync::atomic::AtomicIsize::new(0));
    let wake_slot = hwnd_slot.clone();
    let Some(lock) = winsys::SetupLock::try_claim(&dir, move || {
        let raw = wake_slot.load(Ordering::Acquire);
        if raw != 0 {
            post(HWND(raw as *mut c_void), WM_BRING_FRONT);
        }
    }) else {
        // Another setup is already installing into `dir` and its window was just brought forward.
        return Ok(0);
    };
    if let Ok(mut slot) = shared.lock.lock() {
        *slot = Some(lock);
    }

    let spinner = Arc::new(OnceLock::new());
    let app = Box::new(SplashApp {
        hwnd: HWND::default(),
        scale: Scale(96),
        fonts: Fonts::new(Scale(96)),
        exe: exe.to_path_buf(),
        dir,
        options,
        shared: shared.clone(),
        spinner: spinner.clone(),
        started: Instant::now(),
        fixed_frame: None,
        hover: None,
        pressed: None,
        tracking: false,
        copied: None,
    });

    unsafe {
        let Ok(module) = GetModuleHandleW(None) else {
            return Ok(1);
        };
        let class = w!("CloudCordUpdaterSplash");
        let icon = LoadImageW(
            Some(module.into()),
            PCWSTR(std::ptr::without_provenance(1)),
            IMAGE_ICON,
            0,
            0,
            LR_DEFAULTSIZE,
        )
        .ok();
        let class_info = WNDCLASSW {
            lpfnWndProc: Some(splash_proc),
            hInstance: module.into(),
            lpszClassName: class,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hIcon: HICON(icon.map(|h| h.0).unwrap_or_default()),
            ..Default::default()
        };
        let _ = RegisterClassW(&class_info);
        let style = WS_POPUP;
        let app_ptr = Box::into_raw(app);
        let hwnd = match CreateWindowExW(
            WS_EX_APPWINDOW,
            class,
            w!("cloudcord Updater"),
            style,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            WIDTH,
            HEIGHT,
            None,
            None,
            Some(module.into()),
            Some(app_ptr as *const c_void),
        ) {
            Ok(hwnd) => hwnd,
            Err(_) => {
                drop(Box::from_raw(app_ptr));
                return Ok(1);
            }
        };
        let app = &mut *app_ptr;
        app.hwnd = hwnd;
        hwnd_slot.store(hwnd.0 as isize, Ordering::Release);
        let dpi = GetDpiForWindow(hwnd).max(96) as i32;
        app.scale = Scale(dpi);
        app.fonts = Fonts::new(app.scale);
        winsys::round_corners(hwnd);

        let w = app.px(WIDTH);
        let h = app.px(HEIGHT);
        let x = (GetSystemMetrics(SM_CXSCREEN) - w) / 2;
        let y = (GetSystemMetrics(SM_CYSCREEN) - h) / 2;
        let _ = SetWindowPos(
            hwnd,
            None,
            x.max(0),
            y.max(0),
            w,
            h,
            SWP_NOZORDER | SWP_NOACTIVATE,
        );

        if !start_hidden {
            let cmd = if start_inactive {
                SW_SHOWNOACTIVATE
            } else {
                SW_SHOW
            };
            let _ = ShowWindow(hwnd, cmd);
            if !start_inactive {
                let _ = SetForegroundWindow(hwnd);
            }
            let _ = UpdateWindow(hwnd);
        }

        let spinner_decode = spinner.clone();
        let decode_hwnd_raw = hwnd.0 as isize;
        std::thread::spawn(move || {
            if let Some(clip) = SpinnerClip::decode() {
                let _ = spinner_decode.set(clip);
                post(HWND(decode_hwnd_raw as *mut c_void), WM_STATE);
            }
        });

        let _ = SetTimer(Some(hwnd), TIMER_ANIM, 16, None);
        app.start_worker();

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        hwnd_slot.store(0, Ordering::Release);
        if let Ok(mut slot) = shared.lock.lock() {
            *slot = None;
        }
        drop(Box::from_raw(app_ptr));
    }

    Ok(shared.exit_code.load(Ordering::Relaxed) as i32)
}

/// Renders one preview frame of the updater splash to `path` (used for visual verification via
/// `--screenshot <path> --state update-splash | update-splash-error`).
pub fn screenshot(
    path: &Path,
    dpi: Option<u32>,
    progress: Option<u32>,
    version: Option<String>,
    error: Option<String>,
) -> bool {
    let shared = Arc::new(Shared::default());
    if let Some(ver) = version {
        shared.set_version(&ver);
    }
    if let Some(err) = error {
        if let Ok(mut slot) = shared.failed.lock() {
            *slot = Some(err);
        }
        shared.busy.store(false, Ordering::Relaxed);
    } else if let Some(permille) = progress {
        shared.permille.store(permille.min(1000), Ordering::Relaxed);
        if let Ok(mut d) = shared.detail.lock() {
            *d = "Copying files".into();
        }
    }
    let spinner = Arc::new(OnceLock::new());
    if let Some(clip) = SpinnerClip::decode() {
        let _ = spinner.set(clip);
    }
    let scale = Scale(dpi.unwrap_or(96) as i32);
    let app = SplashApp {
        hwnd: HWND::default(),
        scale,
        fonts: Fonts::new(scale),
        exe: PathBuf::new(),
        dir: std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(Path::to_path_buf))
            .unwrap_or_default(),
        options: Options::default(),
        shared,
        spinner,
        started: Instant::now(),
        fixed_frame: Some(72),
        hover: None,
        pressed: None,
        tracking: false,
        copied: None,
    };
    let w = scale.px(WIDTH);
    let h = scale.px(HEIGHT);
    unsafe {
        let screen = GetDC(None);
        let mem = CreateCompatibleDC(Some(screen));
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut c_void = std::ptr::null_mut();
        let Ok(dib) = CreateDIBSection(Some(screen), &info, DIB_RGB_COLORS, &mut bits, None, 0)
        else {
            let _ = DeleteDC(mem);
            ReleaseDC(None, screen);
            return false;
        };
        let old = SelectObject(mem, dib.into());
        app.paint(mem, w, h);
        let _ = GdiFlush();
        let len = (w as usize) * (h as usize) * 4;
        let bgra = std::slice::from_raw_parts(bits as *const u8, len);
        let mut rgba = Vec::with_capacity(len);
        for px in bgra.as_chunks::<4>().0 {
            rgba.extend_from_slice(&[px[2], px[1], px[0], 255]);
        }
        SelectObject(mem, old);
        let _ = DeleteObject(dib.into());
        let _ = DeleteDC(mem);
        ReleaseDC(None, screen);
        std::fs::write(path, crate::icon_gen::png(w as u32, h as u32, &rgba)).is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::{SPLASH_BG, SpinnerClip};

    #[test]
    fn spinner_clip_decodes_full_60fps_loop_over_splash_bg() {
        let clip = SpinnerClip::decode().expect("embedded spinner.webp decodes");
        assert_eq!(clip.width, 200);
        assert_eq!(clip.height, 200);
        assert_eq!(clip.frames.len(), 144);
        assert_eq!(clip.frames[0].len(), 200 * 200 * 4);
        // Top-left transparent corner is composited cleanly onto SPLASH_BG in BGRX order.
        assert_eq!(&clip.frames[0][0..4], &[SPLASH_BG.2, SPLASH_BG.1, SPLASH_BG.0, 0]);
        assert_ne!(clip.frames[0], clip.frames[72]);
    }
}
