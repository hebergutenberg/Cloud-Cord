//! Capture method selection, and DXGI Desktop Duplication for whole displays.
//!
//! The official client asks for Windows Graphics Capture only from Windows 11 (`useGraphicsCapture` is
//! `os.release >= 10.0.22000`, `nl()` in module 754712 with the range `yg` of module 55010, and the API level is 0
//! below it). Below that build its media engine falls back to its DXGI sources (`wumpus::sources::dxgi::display`,
//! `dxgi::duplication` in `discord_voice.node`, which references the `IDXGIOutput1` and `IDXGIOutput5` interfaces
//! that carry `DuplicateOutput` / `DuplicateOutput1`). Desktop duplication draws no capture border. Its pictures
//! carry no pointer, so the pointer is painted with GDI (`GetCursorInfo`, `GetIconInfo`, `DrawIconEx` on an
//! `IDXGISurface1` DC; the same functions and interface are imported by `discord_voice.node`).
#![allow(unsafe_code)]

use super::SourceId;
use std::sync::OnceLock;
use windows::{
    Win32::{
        Foundation::RECT,
        Graphics::{
            Direct3D11::{
                D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE,
                D3D11_RESOURCE_MISC_GDI_COMPATIBLE, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT,
                ID3D11Device, ID3D11Texture2D,
            },
            Dxgi::{
                Common::{
                    DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_MODE_ROTATION_IDENTITY,
                    DXGI_MODE_ROTATION_UNSPECIFIED, DXGI_SAMPLE_DESC,
                },
                CreateDXGIFactory1, DXGI_ERROR_ACCESS_LOST, DXGI_ERROR_WAIT_TIMEOUT,
                DXGI_OUTDUPL_FRAME_INFO, IDXGIAdapter1, IDXGIFactory1, IDXGIOutput1, IDXGIOutput5,
                IDXGIOutputDuplication, IDXGIResource, IDXGISurface1,
            },
            Gdi::{DeleteObject, HMONITOR},
        },
        System::SystemInformation::OSVERSIONINFOW,
        UI::WindowsAndMessaging::{
            CURSOR_SHOWING, CURSORINFO, DI_NORMAL, DrawIconEx, GetCursorInfo, GetIconInfo, HICON,
            ICONINFO,
        },
    },
    core::{HSTRING, Interface},
};

/// The first Windows build the official client captures through Windows Graphics Capture (`yg`, `>=10.0.22000`).
pub(crate) const GRAPHICS_CAPTURE_MIN_BUILD: u32 = 22_000;

/// How a source is captured.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Method {
    /// Windows Graphics Capture: a frame pool on a `GraphicsCaptureItem`.
    GraphicsCapture,
    /// DXGI Desktop Duplication of the display's output.
    Duplication,
}

/// Picks the capture method for `source` on Windows build `build`. `graphics_capture` says whether
/// `GraphicsCaptureSession::IsSupported` holds.
///
/// A display follows the official build gate: Windows Graphics Capture from build 22000 on, duplication below it (and
/// wherever Windows Graphics Capture is missing). A window keeps Windows Graphics Capture on every build: below 22000
/// the official client mixes a cropped display duplication with GDI `PrintWindow` / `BitBlt` fallbacks
/// (`dxgi_window_source`, `hybridGdi*Frames`), and a cropped duplication alone would stream whatever covers the
/// window.
pub(crate) fn method(build: u32, source: SourceId, graphics_capture: bool) -> Method {
    match source {
        SourceId::Window(_) => Method::GraphicsCapture,
        SourceId::Display(_) if graphics_capture && build >= GRAPHICS_CAPTURE_MIN_BUILD => {
            Method::GraphicsCapture
        }
        SourceId::Display(_) => Method::Duplication,
    }
}

/// Whether a Windows Graphics Capture session asks for borderless access and turns its border off: only where the
/// session has the `IsBorderRequired` property (UniversalApiContract 12).
pub(crate) fn hides_border(border_property: bool) -> bool {
    border_property
}

/// The running Windows build number, read with `RtlGetVersion` so no compatibility manifest can lower it.
pub(crate) fn os_build() -> u32 {
    static BUILD: OnceLock<u32> = OnceLock::new();
    *BUILD.get_or_init(|| {
        let mut info = OSVERSIONINFOW {
            dwOSVersionInfoSize: size_of::<OSVERSIONINFOW>() as u32,
            ..Default::default()
        };
        // SAFETY: `info` is a sized, initialized out-structure owned by this frame.
        let status = unsafe { windows::Wdk::System::SystemServices::RtlGetVersion(&mut info) };
        if status.is_ok() {
            info.dwBuildNumber
        } else {
            0
        }
    })
}

/// Whether `GraphicsCaptureSession` has the `IsBorderRequired` property on this system.
pub(crate) fn border_property_present() -> bool {
    static PRESENT: OnceLock<bool> = OnceLock::new();
    *PRESENT.get_or_init(|| {
        windows::Foundation::Metadata::ApiInformation::IsPropertyPresent(
            &HSTRING::from("Windows.Graphics.Capture.GraphicsCaptureSession"),
            &HSTRING::from("IsBorderRequired"),
        )
        .unwrap_or(false)
    })
}

/// The adapter and output that show `monitor`, with the output's desktop rectangle.
pub(crate) fn find_output(monitor: HMONITOR) -> Option<(IDXGIAdapter1, IDXGIOutput1, RECT)> {
    // SAFETY: read-only DXGI enumeration; every returned interface is reference counted.
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
        let mut adapter_index = 0;
        while let Ok(adapter) = factory.EnumAdapters1(adapter_index) {
            adapter_index += 1;
            let mut output_index = 0;
            while let Ok(output) = adapter.EnumOutputs(output_index) {
                output_index += 1;
                let Ok(desc) = output.GetDesc() else {
                    continue;
                };
                if desc.Monitor != monitor || !desc.AttachedToDesktop.as_bool() {
                    continue;
                }
                let output: IDXGIOutput1 = output.cast().ok()?;
                return Some((adapter, output, desc.DesktopCoordinates));
            }
        }
        None
    }
}

/// Why a duplication could not be made.
#[derive(Debug)]
pub(crate) enum Refused {
    /// The output is rotated: duplication hands over the unrotated scan-out picture.
    Rotated,
    /// DXGI refused (another desktop is active, the mode is changing, too many duplications, ...).
    Failed(windows::core::Error),
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Rotated => f.write_str("the display is rotated"),
            Self::Failed(err) => write!(f, "{err}"),
        }
    }
}

/// One acquisition attempt.
pub(crate) enum Acquired {
    /// A desktop picture, held until [`Duplicator::release`].
    Frame(ID3D11Texture2D),
    /// Nothing changed within the timeout: a still desktop.
    Timeout,
    /// The duplication is gone (mode change, desktop switch, secure desktop); make a new one.
    Lost,
}

/// A live desktop duplication of one output.
pub(crate) struct Duplicator {
    duplication: IDXGIOutputDuplication,
    /// Top-left corner of the output on the virtual desktop, for placing the pointer.
    pub(crate) origin: (i32, i32),
    held: bool,
}

impl Duplicator {
    /// Duplicates `output` on `device`, which must belong to the output's adapter. Asks for
    /// `DXGI_FORMAT_B8G8R8A8_UNORM` pictures, which DXGI converts to from an HDR desktop.
    pub(crate) fn new(
        device: &ID3D11Device,
        output: &IDXGIOutput1,
        desktop: RECT,
    ) -> Result<Self, Refused> {
        // SAFETY: plain COM calls on live interfaces; the format slice outlives the call.
        let duplication = unsafe {
            match output.cast::<IDXGIOutput5>() {
                Ok(output5) => output5
                    .DuplicateOutput1(device, 0, &[DXGI_FORMAT_B8G8R8A8_UNORM])
                    .or_else(|_| output.DuplicateOutput(device)),
                Err(_) => output.DuplicateOutput(device),
            }
        }
        .map_err(Refused::Failed)?;
        // SAFETY: read-only descriptor query.
        let desc = unsafe { duplication.GetDesc() };
        if desc.Rotation != DXGI_MODE_ROTATION_IDENTITY
            && desc.Rotation != DXGI_MODE_ROTATION_UNSPECIFIED
        {
            return Err(Refused::Rotated);
        }
        Ok(Self {
            duplication,
            origin: (desktop.left, desktop.top),
            held: false,
        })
    }

    /// Waits up to `timeout_ms` for a new desktop picture or pointer change.
    pub(crate) fn acquire(&mut self, timeout_ms: u32) -> Acquired {
        self.release();
        let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut resource: Option<IDXGIResource> = None;
        // SAFETY: out-pointers refer to initialized locals; the previous frame was released above.
        match unsafe {
            self.duplication
                .AcquireNextFrame(timeout_ms, &mut info, &mut resource)
        } {
            Ok(()) => {
                self.held = true;
                match resource.and_then(|resource| resource.cast::<ID3D11Texture2D>().ok()) {
                    Some(texture) => Acquired::Frame(texture),
                    None => Acquired::Lost,
                }
            }
            Err(err) if err.code() == DXGI_ERROR_WAIT_TIMEOUT => Acquired::Timeout,
            Err(err) => {
                if err.code() != DXGI_ERROR_ACCESS_LOST {
                    tracing::debug!("desktop duplication stopped: {err}");
                }
                Acquired::Lost
            }
        }
    }

    /// Hands the held desktop picture back to DXGI.
    pub(crate) fn release(&mut self) {
        if std::mem::take(&mut self.held) {
            // SAFETY: a frame is held by this duplication.
            unsafe {
                let _ = self.duplication.ReleaseFrame();
            }
        }
    }
}

impl Drop for Duplicator {
    fn drop(&mut self) {
        self.release();
    }
}

/// A `DXGI_FORMAT_B8G8R8A8_UNORM` texture the desktop picture is copied into and the pointer painted on: GDI
/// compatible for `IDXGISurface1::GetDC`, and readable by the NV12 converter.
pub(crate) fn composed_texture(
    device: &ID3D11Device,
    width: u32,
    height: u32,
) -> windows::core::Result<ID3D11Texture2D> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: width,
        Height: height,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
        CPUAccessFlags: 0,
        MiscFlags: D3D11_RESOURCE_MISC_GDI_COMPATIBLE.0 as u32,
    };
    let mut texture = None;
    // SAFETY: the descriptor and out-pointer refer to initialized locals.
    unsafe { device.CreateTexture2D(&desc, None, Some(&mut texture))? };
    texture.ok_or_else(|| {
        windows::core::Error::from_hresult(windows::core::HRESULT(0x8000_4005_u32 as i32))
    })
}

/// Where the pointer's top-left corner lands on an output whose top-left is `origin`, for a pointer at `position`
/// with its hot spot at `hotspot`.
pub(crate) fn pointer_origin(
    position: (i32, i32),
    hotspot: (u32, u32),
    origin: (i32, i32),
) -> (i32, i32) {
    (
        position.0 - hotspot.0 as i32 - origin.0,
        position.1 - hotspot.1 as i32 - origin.1,
    )
}

/// What [`draw_pointer`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Pointer {
    Painted,
    /// The system pointer is hidden.
    Hidden,
    /// The surface DC or the drawing call failed.
    Failed,
}

/// Paints the visible system pointer onto `texture` (made by [`composed_texture`]), placed for an output whose
/// top-left is `origin`.
///
/// # Safety
/// `texture` must not be bound to the pipeline, and the caller must serialize use of its device's immediate context.
pub(crate) unsafe fn draw_pointer(texture: &ID3D11Texture2D, origin: (i32, i32)) -> Pointer {
    let mut info = CURSORINFO {
        cbSize: size_of::<CURSORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: `info` is a sized out-structure; icon bitmaps returned by `GetIconInfo` are deleted below.
    unsafe {
        if GetCursorInfo(&mut info).is_err()
            || info.flags.0 & CURSOR_SHOWING.0 == 0
            || info.hCursor.is_invalid()
        {
            return Pointer::Hidden;
        }
        let icon = HICON(info.hCursor.0);
        let mut icon_info = ICONINFO::default();
        let hotspot = if GetIconInfo(icon, &mut icon_info).is_ok() {
            if !icon_info.hbmMask.is_invalid() {
                let _ = DeleteObject(icon_info.hbmMask.into());
            }
            if !icon_info.hbmColor.is_invalid() {
                let _ = DeleteObject(icon_info.hbmColor.into());
            }
            (icon_info.xHotspot, icon_info.yHotspot)
        } else {
            (0, 0)
        };
        let (x, y) = pointer_origin((info.ptScreenPos.x, info.ptScreenPos.y), hotspot, origin);
        let Ok(surface) = texture.cast::<IDXGISurface1>() else {
            return Pointer::Failed;
        };
        let Ok(dc) = surface.GetDC(false) else {
            return Pointer::Failed;
        };
        let drawn = DrawIconEx(dc, x, y, icon, 0, 0, 0, None, DI_NORMAL);
        let released = surface.ReleaseDC(None);
        if drawn.is_ok() && released.is_ok() {
            Pointer::Painted
        } else {
            Pointer::Failed
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DISPLAY: SourceId = SourceId::Display(1);
    const WINDOW: SourceId = SourceId::Window(1);

    #[test]
    fn windows_11_displays_use_graphics_capture() {
        for build in [22_000, 22_621, 26_100, 26_200] {
            assert_eq!(
                method(build, DISPLAY, true),
                Method::GraphicsCapture,
                "{build}"
            );
        }
    }

    #[test]
    fn windows_10_displays_use_duplication() {
        // 19041-19045 are Windows 10 2004-22H2; 20348 is Server 2022, which has `IsBorderRequired` but still sits
        // below the official gate.
        for build in [17_763, 19_041, 19_045, 20_348, 21_999] {
            assert_eq!(method(build, DISPLAY, true), Method::Duplication, "{build}");
        }
    }

    #[test]
    fn a_display_without_graphics_capture_uses_duplication() {
        assert_eq!(method(26_100, DISPLAY, false), Method::Duplication);
        assert_eq!(method(19_045, DISPLAY, false), Method::Duplication);
    }

    #[test]
    fn windows_use_graphics_capture_on_every_build() {
        for build in [17_763, 19_045, 20_348, 22_000, 26_100] {
            for supported in [true, false] {
                assert_eq!(
                    method(build, WINDOW, supported),
                    Method::GraphicsCapture,
                    "{build} {supported}"
                );
            }
        }
    }

    #[test]
    fn the_border_is_turned_off_only_where_the_property_exists() {
        assert!(hides_border(true));
        assert!(!hides_border(false));
    }

    #[test]
    fn the_pointer_is_placed_by_its_hot_spot_relative_to_the_output() {
        assert_eq!(pointer_origin((100, 50), (0, 0), (0, 0)), (100, 50));
        assert_eq!(pointer_origin((100, 50), (4, 6), (0, 0)), (96, 44));
        // A second display to the left of the primary one starts at a negative x.
        assert_eq!(pointer_origin((-1800, 300), (1, 1), (-1920, 0)), (119, 299));
        assert_eq!(pointer_origin((2000, 10), (0, 0), (1920, 0)), (80, 10));
    }

    /// The pointer goes onto the GDI DC of a composed texture: the surface hands out a DC and the drawing succeeds.
    #[test]
    fn the_pointer_is_painted_onto_a_composed_texture() {
        use windows::Win32::Foundation::HMODULE;
        use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
        use windows::Win32::Graphics::Direct3D11::{
            D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION, D3D11CreateDevice,
        };
        let mut device = None;
        // SAFETY: the out-pointer refers to an initialized local.
        let created = unsafe {
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                None,
            )
        };
        let (Ok(()), Some(device)) = (created, device) else {
            println!("POINTER_SKIP: no hardware D3D11 device");
            return;
        };
        let texture = composed_texture(&device, 256, 256).expect("composed texture");
        let mut info = CURSORINFO {
            cbSize: size_of::<CURSORINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: sized out-structure.
        let _ = unsafe { GetCursorInfo(&mut info) };
        // Put the output's corner just above and left of the pointer so it lands inside the texture.
        let origin = (info.ptScreenPos.x - 64, info.ptScreenPos.y - 64);
        // SAFETY: the texture is unbound and only this thread uses the device.
        let result = unsafe { draw_pointer(&texture, origin) };
        assert_ne!(result, Pointer::Failed);
        println!("POINTER {result:?}");
    }

    #[test]
    fn this_machine_reports_a_build() {
        assert!(os_build() > 0);
    }
}
