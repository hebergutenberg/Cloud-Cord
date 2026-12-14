//! Selected taskbar overlays. Owned handles stay on the notification worker.
//!
//! Desktop core 6820 (`appBadge`) maps the web count (596339 `Ni`) to one of eleven files of `app/images/badges`:
//! -1 is `badge-11.ico` (a white dot in the red circle: unread messages, nothing counted), 0 clears the overlay,
//! 1..9 are `badge-1.ico`..`badge-9.ico` and anything from 10 up is `badge-10.ico` ("9+"). It writes each ICO to the
//! user-data folder and hands `nativeImage.createFromPath(...)` to `win.setOverlayIcon`.
//!
//! What Electron gives the shell for such an image is not in the snapshot; it is read from Electron's and Chromium's
//! source (`NativeImage(isolate, hicon_path)`, `TaskbarHost::SetOverlayIcon`, `IconUtil`): an ICO path keeps, as its
//! picture, `LoadImage(path, IMAGE_ICON, 256, 256, LR_LOADFROMFILE)` (the 48 px frame stretched by Windows), turned
//! into a bitmap with `DrawIconEx` and back into an icon with the bitmap's bytes unchanged. The taskbar then scales
//! that 256 px icon to its overlay size for the display's DPI. [`official_overlay`] repeats those calls, so the shell
//! receives the same icon and scales it the same way. Handing it the 16 px frame instead (what this file did before)
//! shows the coarser hand-made 16 px drawing at 100 % and an enlarged blurry one above it.
use std::path::{Path, PathBuf};
use windows::{
    Win32::{
        Foundation::{E_FAIL, HWND, NO_ERROR, SetLastError},
        Graphics::Gdi::{
            BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection,
            DIB_RGB_COLORS, DeleteDC, DeleteObject, GdiFlush, HBITMAP, HDC, HGDIOBJ, SelectObject,
        },
        System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance},
        UI::{
            Shell::{ITaskbarList3, TaskbarList},
            WindowsAndMessaging::{
                DI_MASK, DI_NORMAL, DestroyIcon, DrawIconEx, FLASHW_ALL, FLASHW_STOP, FLASHWINFO,
                FlashWindowEx, GetForegroundWindow, GetWindowThreadProcessId, HICON, IMAGE_ICON,
                LR_LOADFROMFILE, LoadImageW,
            },
        },
    },
    core::{Error, HSTRING, Result},
};

/// 6820: -1 is the eleventh picture, 0 none, and 1.. the first ten with "9+" for ten and more.
pub(crate) fn badge_index(count: i64) -> Option<usize> {
    match count {
        ..=-1 => Some(10),
        0 => None,
        count => Some((count.clamp(1, 10) - 1) as usize),
    }
}

/// The overlay's accessible description, exactly as 6820 builds it: "Unread messages", "No Notifications", or the
/// zero-based picture index followed by " notifications" (one notification reads "0 notifications", ten or more read
/// "9 notifications").
fn badge_description(count: i64) -> String {
    if count <= -1 {
        return "Unread messages".to_owned();
    }
    match badge_index(count) {
        None => "No Notifications".to_owned(),
        Some(index) => format!("{index} notifications"),
    }
}

/// The official badge file for a picture index. Both icon sets use these (see `branding::badge_at`).
fn badge_file(index: usize) -> Option<PathBuf> {
    if index >= 11 {
        return None;
    }
    Some(crate::find_assets()?.join(format!("branding/original/badges/badge-{}.ico", index + 1)))
}

/// The size Electron loads an ICO path at (`GetHICON(256)`).
pub(crate) const OVERLAY_SIZE: i32 = 256;

fn stage_error(stage: &str, err: Error) -> Error {
    let code = if err.code().is_ok() {
        E_FAIL
    } else {
        err.code()
    };
    let message = err.message();
    if message.is_empty() {
        Error::new(code, stage)
    } else {
        Error::new(code, format!("{stage}: {message}"))
    }
}

fn last_error_or_fail(stage: &str) -> Error {
    let err = Error::from_thread();
    if err.code().is_ok() {
        Error::new(E_FAIL, format!("{stage}: GDI returned invalid handle"))
    } else {
        stage_error(stage, err)
    }
}

struct Icon(HICON);
impl Icon {
    fn load(path: &Path, size: i32) -> Result<Self> {
        let wide = HSTRING::from(path.as_os_str());
        // Clear any stale thread-local error (e.g. ERROR_INVALID_HANDLE from prior pipe queries) so
        // `Error::from_thread()` only reflects this call.
        let handle = unsafe {
            SetLastError(NO_ERROR);
            LoadImageW(None, &wide, IMAGE_ICON, size, size, LR_LOADFROMFILE)
                .map_err(|err| stage_error("LoadImageW", err))?
        };
        Ok(Self(HICON(handle.0)))
    }
}
impl Drop for Icon {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = DestroyIcon(self.0);
            }
        }
    }
}

struct MemoryDc(HDC);
impl MemoryDc {
    fn create() -> Result<Self> {
        let dc = unsafe {
            SetLastError(NO_ERROR);
            CreateCompatibleDC(None)
        };
        if dc.is_invalid() {
            return Err(last_error_or_fail("CreateCompatibleDC"));
        }
        Ok(Self(dc))
    }
}
impl Drop for MemoryDc {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = DeleteDC(self.0);
            }
        }
    }
}

struct Bitmap(HBITMAP);
impl Bitmap {
    fn dib_32(dc: HDC, size: i32) -> Result<(Self, *mut u8)> {
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: size,
                biHeight: -size,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let handle = unsafe {
            SetLastError(NO_ERROR);
            CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0)
                .map_err(|err| stage_error("CreateDIBSection", err))?
        };
        let bitmap = Self(handle);
        if bits.is_null() {
            return Err(Error::new(
                E_FAIL,
                "CreateDIBSection: overlay bitmap buffer unavailable",
            ));
        }
        Ok((bitmap, bits.cast::<u8>()))
    }
}
impl Drop for Bitmap {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = DeleteObject(HGDIOBJ(self.0.0));
            }
        }
    }
}

struct SelectedObject {
    dc: HDC,
    previous: HGDIOBJ,
}
impl SelectedObject {
    fn select(dc: HDC, bitmap: HBITMAP) -> Result<Self> {
        let previous = unsafe {
            SetLastError(NO_ERROR);
            SelectObject(dc, HGDIOBJ(bitmap.0))
        };
        // `is_invalid` rejects both NULL and HGDI_ERROR (-1).
        if previous.is_invalid() {
            return Err(last_error_or_fail("SelectObject"));
        }
        Ok(Self { dc, previous })
    }
}
impl Drop for SelectedObject {
    fn drop(&mut self) {
        unsafe {
            let _ = SelectObject(self.dc, self.previous);
        }
    }
}

/// Chromium `IconUtil::CreateSkBitmapFromHICON` over `LoadImage(path, 256, 256, LR_LOADFROMFILE)`: top-down RGBA rows
/// as the bitmap holds them (premultiplied by `DrawIconEx`). `native_icon::create` stores them unchanged as the icon's
/// colour, as `CreateHICONFromSkBitmap` does. Memory bitmaps only: no window or desktop surface is used.
pub(crate) fn official_overlay(path: &Path) -> Result<Vec<u8>> {
    let size = OVERLAY_SIZE;
    // Declaration order guarantees reverse cleanup: unselect bitmap -> delete bitmap -> delete DC -> destroy icon.
    let icon = Icon::load(path, size)?;
    let dc = MemoryDc::create()?;
    let (bitmap, bits) = Bitmap::dib_32(dc.0, size)?;
    let _selected = SelectedObject::select(dc.0, bitmap.0)?;
    let length = (size as usize) * (size as usize) * 4;
    // First the AND mask, kept for a picture without alpha; then the picture itself over cleared pixels.
    // Keep DIB byte borrows strictly outside `DrawIconEx` and call `GdiFlush` before reading pixels back.
    unsafe {
        std::ptr::write_bytes(bits, 0, length);
        SetLastError(NO_ERROR);
        DrawIconEx(dc.0, 0, 0, icon.0, size, size, 0, None, DI_MASK)
            .map_err(|err| stage_error("DrawIconEx(DI_MASK)", err))?;
        let _ = GdiFlush();
    }
    let opaque: Vec<bool> = {
        // SAFETY: `bits` spans `length` bytes of the live 32 bpp DIB, and GDI finished writing before `GdiFlush`.
        let pixels = unsafe { std::slice::from_raw_parts(bits, length) };
        pixels
            .as_chunks::<4>()
            .0
            .iter()
            .map(|p| *p == [0; 4])
            .collect()
    };
    unsafe {
        std::ptr::write_bytes(bits, 0, length);
        SetLastError(NO_ERROR);
        DrawIconEx(dc.0, 0, 0, icon.0, size, size, 0, None, DI_NORMAL)
            .map_err(|err| stage_error("DrawIconEx(DI_NORMAL)", err))?;
        let _ = GdiFlush();
    }
    let mut rgba = {
        // SAFETY: `bits` spans `length` bytes of the live 32 bpp DIB, and GDI finished writing before `GdiFlush`.
        let pixels = unsafe { std::slice::from_raw_parts(bits, length) };
        pixels.to_vec()
    };
    if rgba.as_chunks::<4>().0.iter().all(|p| p[3] == 0) {
        for (pixel, opaque) in rgba.as_chunks_mut::<4>().0.iter_mut().zip(opaque) {
            pixel[3] = if opaque { 255 } else { 0 };
        }
    }
    for pixel in rgba.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    Ok(rgba)
}

/// The pixels the overlay for `count` holds (None when it is cleared), for capture renders.
pub(crate) fn overlay_pixels(count: i64) -> Option<Result<Vec<u8>>> {
    let index = badge_index(count)?;
    Some(
        badge_file(index)
            .ok_or_else(|| Error::new(E_FAIL, "badge file unavailable"))
            .and_then(|path| official_overlay(&path)),
    )
}

pub(super) struct Taskbar {
    hwnd: HWND,
    api: Option<ITaskbarList3>,
    toolbar: super::call_toolbar::Toolbar,
    icons: [Option<HICON>; 11],
    applied: Option<(Option<usize>, String)>,
    count: i64,
    icon_set: crate::branding::IconSet,
}
impl Taskbar {
    pub fn new(handle: usize) -> Self {
        Self {
            hwnd: HWND(handle as *mut _),
            api: None,
            toolbar: Default::default(),
            icons: [None; 11],
            applied: None,
            count: 0,
            icon_set: crate::branding::selected(),
        }
    }
    pub fn ready(&mut self) -> Result<()> {
        let api: ITaskbarList3 =
            unsafe { CoCreateInstance(&TaskbarList, None, CLSCTX_INPROC_SERVER)? };
        unsafe {
            api.HrInit()?;
        }
        self.api = Some(api);
        self.toolbar = Default::default();
        self.applied = None;
        self.badge(self.count)
    }
    pub(super) fn call_buttons(&mut self, state: super::call_toolbar::Buttons) -> Result<()> {
        if let Some(api) = &self.api {
            self.toolbar.apply(api, self.hwnd, state)?;
        }
        Ok(())
    }
    pub fn badge(&mut self, count: i64) -> Result<()> {
        self.count = count;
        let index = badge_index(count);
        let description = badge_description(count);
        if self.applied.as_ref() == Some(&(index, description.clone())) {
            return Ok(());
        }
        let Some(api) = &self.api else {
            return Ok(());
        };
        let icon = if let Some(index) = index {
            if self.icons[index].is_none() {
                let pixels = overlay_pixels(count)
                    .unwrap_or_else(|| Err(Error::new(E_FAIL, "badge image unavailable")))?;
                self.icons[index] = Some(super::native_icon::create(OVERLAY_SIZE, &pixels)?);
            }
            self.icons[index].unwrap_or_default()
        } else {
            HICON::default()
        };
        unsafe {
            api.SetOverlayIcon(self.hwnd, icon, &HSTRING::from(description.as_str()))?;
        }
        self.applied = Some((index, description));
        Ok(())
    }
    pub fn set_badge(&mut self, count: i64, set: crate::branding::IconSet) -> Result<()> {
        if self.icon_set != set {
            if let Some(api) = &self.api {
                unsafe {
                    api.SetOverlayIcon(
                        self.hwnd,
                        HICON::default(),
                        &HSTRING::from("No Notifications"),
                    )?;
                }
            }
            for icon in &mut self.icons {
                if let Some(icon) = icon.take() {
                    unsafe {
                        let _ = DestroyIcon(icon);
                    }
                }
            }
            self.icon_set = set;
            self.applied = None;
        }
        self.badge(count)
    }
    pub fn flash(&self, enabled: bool) {
        let mut owner = 0;
        unsafe {
            GetWindowThreadProcessId(self.hwnd, Some(&mut owner));
        }
        if owner != std::process::id() {
            return;
        }
        let enabled = enabled && unsafe { GetForegroundWindow() } != self.hwnd;
        // Chromium's HWNDMessageHandler::FlashFrame uses four flashes at the system's default interval.
        let info = FLASHWINFO {
            cbSize: std::mem::size_of::<FLASHWINFO>() as u32,
            hwnd: self.hwnd,
            dwFlags: if enabled { FLASHW_ALL } else { FLASHW_STOP },
            uCount: if enabled { 4 } else { 0 },
            dwTimeout: 0,
        };
        unsafe {
            let _ = FlashWindowEx(&info);
        }
    }
}
impl Drop for Taskbar {
    fn drop(&mut self) {
        self.flash(false);
        let _ = self.call_buttons(Default::default());
        let _ = self.badge(0);
        for icon in self.icons.iter().flatten() {
            unsafe {
                let _ = DestroyIcon(*icon);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn desktop_badges_separate_unreads_counts_and_overflow() {
        assert_eq!(badge_index(-1), Some(10));
        assert_eq!(badge_index(0), None);
        assert_eq!(badge_index(1), Some(0));
        assert_eq!(badge_index(9), Some(8));
        assert_eq!(badge_index(10), Some(9));
        assert_eq!(badge_index(1000), Some(9));
    }

    #[test]
    fn the_overlay_description_uses_the_official_zero_based_index() {
        assert_eq!(badge_description(0), "No Notifications");
        assert_eq!(badge_description(-1), "Unread messages");
        assert_eq!(badge_description(1), "0 notifications");
        assert_eq!(badge_description(9), "8 notifications");
        assert_eq!(badge_description(10), "9 notifications");
        assert_eq!(badge_description(250), "9 notifications");
    }

    fn overlay(index: usize) -> Vec<u8> {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!(
            "assets/branding/original/badges/badge-{}.ico",
            index + 1
        ));
        official_overlay(&path).expect("official badge loads at 256")
    }

    #[test]
    fn the_overlay_is_the_stretched_large_frame_at_256_with_premultiplied_colour() {
        for index in 0..11 {
            let pixels = overlay(index);
            assert_eq!(pixels.len(), 256 * 256 * 4);
            let rows = pixels.as_chunks::<4>().0;
            // Corners are outside the circle (the files keep white at alpha 1 there), the centre row holds the red
            // disc and its white mark.
            assert!(rows[0][3] <= 1 && rows[256 * 256 - 1][3] <= 1);
            let middle = &rows[128 * 256..129 * 256];
            assert!(
                middle
                    .iter()
                    .any(|p| p[3] >= 250 && p[0] > 200 && p[1] < 120)
            );
            assert!(
                middle
                    .iter()
                    .any(|p| p[3] >= 250 && p[..3].iter().all(|c| *c > 240))
            );
            // Premultiplied: no channel exceeds its alpha.
            assert!(rows.iter().all(|p| p[..3].iter().all(|c| *c <= p[3])));
            // Stretched from 48 px: soft edges, many partly covered pixels on the rim.
            assert!(rows.iter().filter(|p| p[3] > 0 && p[3] < 255).count() > 200);
        }
        // The dot and "9+" are different pictures.
        assert_ne!(overlay(9), overlay(10));
    }

    #[test]
    fn official_overlay_parallel_calls_match_reference_without_handle_leaks() {
        use std::sync::{Arc, Barrier};
        use windows::Win32::System::Threading::{
            GR_GDIOBJECTS, GR_USEROBJECTS, GetCurrentProcess, GetGuiResources,
        };

        let expected: Arc<Vec<Vec<u8>>> = Arc::new((0..11).map(overlay).collect());
        let process = unsafe { GetCurrentProcess() };
        let gdi_before = unsafe { GetGuiResources(process, GR_GDIOBJECTS) };
        let user_before = unsafe { GetGuiResources(process, GR_USEROBJECTS) };

        let threads = 8;
        let rounds = 4;
        let barrier = Arc::new(Barrier::new(threads));
        std::thread::scope(|scope| {
            for worker in 0..threads {
                let expected = Arc::clone(&expected);
                let barrier = Arc::clone(&barrier);
                scope.spawn(move || {
                    barrier.wait();
                    for round in 0..rounds {
                        for step in 0..11 {
                            let index = (worker + round + step) % 11;
                            let pixels = overlay(index);
                            assert_eq!(
                                pixels, expected[index],
                                "worker {worker} round {round} badge {index} differed"
                            );
                        }
                    }
                });
            }
        });

        // 8 * 4 * 11 = 352 calls; leaking even 1 DC, bitmap, or HICON per call would exceed this headroom.
        let gdi_after = unsafe { GetGuiResources(process, GR_GDIOBJECTS) };
        let user_after = unsafe { GetGuiResources(process, GR_USEROBJECTS) };
        assert!(
            gdi_after <= gdi_before + 64,
            "GDI object count grew sharply: {gdi_before} -> {gdi_after}"
        );
        assert!(
            user_after <= user_before + 64,
            "USER object count grew sharply: {user_before} -> {user_after}"
        );
    }

    #[test]
    fn official_overlay_clears_stale_last_error_and_reports_failing_stage() {
        use windows::Win32::Foundation::ERROR_INVALID_HANDLE;

        let missing = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("assets/branding/original/badges/badge-does-not-exist.ico");
        unsafe {
            SetLastError(ERROR_INVALID_HANDLE);
        }
        let err = official_overlay(&missing).expect_err("missing badge must fail");
        assert!(
            err.message().contains("LoadImageW"),
            "unexpected error message: {}",
            err.message()
        );
        assert_ne!(
            err.code(),
            ERROR_INVALID_HANDLE.to_hresult(),
            "stale ERROR_INVALID_HANDLE leaked into failure"
        );
    }
}
