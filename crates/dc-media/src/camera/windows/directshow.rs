//! Compatibility path for virtual cameras and devices registered only with DirectShow (OBS Virtual Camera is one).
//! Adapted from Serein's `crates/discord-voice/src/camera/windows/directshow.rs` (MIT OR Apache-2.0): the same
//! sample-grabber graph, accepting bounded modes up to 8K (NV12, I420, YUY2, RGB32, RGB24 and MJPEG) and scaling to
//! the requested RGBA target.
#![allow(unsafe_code)]
#![allow(non_snake_case)] // Custom COM interfaces preserve the Qedit.h method names.

use super::{TIMEOUT, UNAVAILABLE, reason};
use crate::camera::format::{self, Mode, PixelFormat, Target, valid_dimensions};
use crate::camera::frame::{self, CaptureFormat, MAX_SAMPLE_BYTES};
use crate::camera::{CameraDevice, DeviceRef};
use crate::{Error, Result};
use std::{
    ffi::c_void,
    mem::ManuallyDrop,
    sync::{Mutex, atomic::AtomicBool, atomic::Ordering, mpsc},
    time::{Duration, Instant},
};
use tracing::debug;
use windows::{
    Win32::{
        Media::{DirectShow::*, MediaFoundation::*},
        System::{
            Com::{StructuredStorage::IPropertyBag, *},
            Variant::{VARIANT, VT_BSTR, VariantClear},
        },
    },
    core::{BOOL, GUID, HRESULT, IUnknown, IUnknown_Vtbl, Interface, implement, interface, w},
};

type R<T> = std::result::Result<T, &'static str>;

const SAMPLE_GRABBER: GUID = GUID::from_u128(0xc1f400a0_3f08_11d3_9f0b_006008039e37);
const NULL_RENDERER: GUID = GUID::from_u128(0xc1f400a4_3f08_11d3_9f0b_006008039e37);
const NV12: GUID = GUID::from_u128(0x3231564e_0000_0010_8000_00aa00389b71);
const I420: GUID = GUID::from_u128(0x30323449_0000_0010_8000_00aa00389b71);
const IYUV: GUID = GUID::from_u128(0x56555949_0000_0010_8000_00aa00389b71);
const YUY2: GUID = GUID::from_u128(0x32595559_0000_0010_8000_00aa00389b71);
const MJPG: GUID = GUID::from_u128(0x47504a4d_0000_0010_8000_00aa00389b71);

// Qedit.h interfaces are absent from windows-rs metadata. Keep the SDK ABI order.
#[interface("6b652fff-11fe-4fce-92ad-0266b5d7c78f")]
unsafe trait ISampleGrabber: IUnknown {
    fn SetOneShot(&self, value: BOOL) -> HRESULT;
    fn SetMediaType(&self, media: *const AM_MEDIA_TYPE) -> HRESULT;
    fn GetConnectedMediaType(&self, media: *mut AM_MEDIA_TYPE) -> HRESULT;
    fn SetBufferSamples(&self, value: BOOL) -> HRESULT;
    fn GetCurrentBuffer(&self, length: *mut i32, buffer: *mut i32) -> HRESULT;
    fn GetCurrentSample(&self, sample: *mut *mut c_void) -> HRESULT;
    fn SetCallback(&self, callback: *mut c_void, method: i32) -> HRESULT;
}

#[interface("0579154a-2b53-4994-b0d0-e773148eff85")]
unsafe trait ISampleGrabberCB: IUnknown {
    fn SampleCB(&self, time: f64, sample: *mut c_void) -> HRESULT;
    fn BufferCB(&self, time: f64, buffer: *mut u8, length: i32) -> HRESULT;
}

#[implement(ISampleGrabberCB)]
struct Callback {
    send: mpsc::SyncSender<R<Vec<u8>>>,
    last: Mutex<(Instant, bool)>,
    frame_interval: Duration,
    min_bytes: usize,
    max_bytes: usize,
    format: CaptureFormat,
}

impl ISampleGrabberCB_Impl for Callback_Impl {
    unsafe fn SampleCB(&self, _: f64, sample: *mut c_void) -> HRESULT {
        let Ok(mut last) = self.last.try_lock() else {
            return HRESULT(0);
        };
        // SAFETY: the borrowed sample stays valid until this callback returns. Never retain COM samples or encode on
        // the native streaming thread.
        let result = unsafe {
            (|| {
                if last.1 {
                    return Err("Camera graph already reported an error");
                }
                let sample = IMediaSample::from_raw_borrowed(&sample)
                    .ok_or("Camera delivered a sample the graph could not read")?;
                let length = sample.GetActualDataLength();
                let capacity = sample.GetSize();
                if length <= 0
                    || capacity < length
                    || capacity as usize > self.max_bytes
                    || (length as usize) < self.min_bytes
                {
                    return Err("Camera sample size does not match the negotiated video format");
                }
                let changed = sample
                    .GetMediaType()
                    .map_err(|_| "Camera sample media type could not be read")?;
                if !changed.is_null() {
                    let media = Media::take(changed);
                    if frame_format(&media.0)? != self.format {
                        return Err("Camera changed its video format; restart the camera");
                    }
                }
                if last.0.elapsed() < self.frame_interval {
                    return Ok(None);
                }
                last.0 = Instant::now();
                let pointer = sample
                    .GetPointer()
                    .map_err(|_| "Camera sample data could not be mapped")?;
                if pointer.is_null() {
                    return Err("Camera sample has no data pointer");
                }
                Ok(Some(
                    std::slice::from_raw_parts(pointer, length as usize).to_vec(),
                ))
            })()
        };
        match result {
            Ok(Some(bytes)) => {
                let _ = self.send.try_send(Ok(bytes));
            }
            Ok(None) => {}
            Err(error) => {
                last.1 = true;
                let _ = self.send.try_send(Err(error));
            }
        }
        HRESULT(0)
    }

    unsafe fn BufferCB(&self, _: f64, _: *mut u8, _: i32) -> HRESULT {
        HRESULT(0)
    }
}

struct Media(AM_MEDIA_TYPE);
impl Media {
    unsafe fn take(pointer: *mut AM_MEDIA_TYPE) -> Self {
        // SAFETY: the caller obtained this owned CoTaskMem block from DirectShow.
        unsafe {
            let media = pointer.read();
            CoTaskMemFree(Some(pointer.cast()));
            Self(media)
        }
    }
}
impl Drop for Media {
    fn drop(&mut self) {
        // SAFETY: DirectShow transfers these two owned fields to the caller.
        unsafe {
            CoTaskMemFree(Some(self.0.pbFormat.cast()));
            ManuallyDrop::drop(&mut self.0.pUnk);
        }
    }
}

fn pixel_format_from_subtype(subtype: GUID) -> PixelFormat {
    if subtype == NV12 {
        PixelFormat::Nv12
    } else if subtype == I420 || subtype == IYUV {
        PixelFormat::I420
    } else if subtype == YUY2 {
        PixelFormat::Yuy2
    } else if subtype == MEDIASUBTYPE_RGB32 {
        PixelFormat::Rgb32
    } else if subtype == MEDIASUBTYPE_RGB24 {
        PixelFormat::Rgb24
    } else if subtype == MJPG {
        PixelFormat::Mjpeg
    } else {
        PixelFormat::Other
    }
}

fn monikers() -> R<Vec<(String, String, IMoniker)>> {
    // SAFETY: the caller initialized COM on this thread. Binding storage reads only registration metadata;
    // BindToObject is reserved for explicit capture below.
    unsafe {
        let system: ICreateDevEnum =
            CoCreateInstance(&CLSID_SystemDeviceEnum, None, CLSCTX_INPROC_SERVER).map_err(
                |error| {
                    debug!(?error, "CoCreateInstance(CLSID_SystemDeviceEnum) failed");
                    UNAVAILABLE
                },
            )?;
        let mut enumeration = None;
        system
            .CreateClassEnumerator(&CLSID_VideoInputDeviceCategory, &mut enumeration, 0)
            .map_err(|error| {
                debug!(?error, "DirectShow CreateClassEnumerator failed");
                UNAVAILABLE
            })?;
        let Some(enumeration) = enumeration else {
            return Ok(Vec::new());
        };
        let mut devices = Vec::new();
        for _ in 0..32 {
            let mut entry = [None];
            if enumeration.Next(&mut entry, None) != HRESULT(0) {
                break;
            }
            let Some(moniker) = entry[0].take() else {
                break;
            };
            let Ok(display) = moniker.GetDisplayName(None, None) else {
                continue;
            };
            let id = if display.is_null() {
                None
            } else {
                let mut length = 0;
                while length <= 4096 && *display.0.add(length) != 0 {
                    length += 1;
                }
                (length <= 4096).then(|| {
                    String::from_utf16_lossy(std::slice::from_raw_parts(display.0, length))
                })
            };
            CoTaskMemFree(Some(display.0.cast()));
            let Some(id) = id.filter(|id| !id.is_empty() && id.len() <= 4090) else {
                continue;
            };
            let Ok(bag) = moniker.BindToStorage::<_, _, IPropertyBag>(None, None) else {
                continue;
            };
            let mut value = VARIANT::default();
            let read = bag.Read(w!("FriendlyName"), &mut value, None);
            let name = if read.is_ok() && value.Anonymous.Anonymous.vt == VT_BSTR {
                let bstr = &value.Anonymous.Anonymous.Anonymous.bstrVal;
                (bstr.len() <= 256).then(|| bstr.to_string())
            } else {
                None
            };
            let _ = VariantClear(&mut value);
            let name = name
                .filter(|name| !name.is_empty() && name.len() <= 256 && !name.contains('\0'))
                .unwrap_or_else(|| "Windows camera".into());
            devices.push((format!("dshow:{id}"), name, moniker));
        }
        Ok(devices)
    }
}

pub(super) fn devices() -> R<Vec<CameraDevice>> {
    Ok(monikers()?
        .into_iter()
        .map(|(id, name, _)| CameraDevice { id, name })
        .collect())
}

fn bitmap_header(media: &AM_MEDIA_TYPE) -> R<windows::Win32::Graphics::Gdi::BITMAPINFOHEADER> {
    if media.majortype != MEDIATYPE_Video
        || media.pbFormat.is_null()
        || media.cbFormat as usize > 65536
    {
        return Err("Camera media type is not video or has no format block");
    }
    // SAFETY: validate the advertised format block size before reading its header; read_unaligned also handles filters
    // which do not align their format blocks.
    unsafe {
        if media.formattype == FORMAT_VideoInfo
            && media.cbFormat as usize >= size_of::<VIDEOINFOHEADER>()
        {
            Ok(media
                .pbFormat
                .cast::<VIDEOINFOHEADER>()
                .read_unaligned()
                .bmiHeader)
        } else if media.formattype == FORMAT_VideoInfo2
            && media.cbFormat as usize >= size_of::<VIDEOINFOHEADER2>()
        {
            Ok(media
                .pbFormat
                .cast::<VIDEOINFOHEADER2>()
                .read_unaligned()
                .bmiHeader)
        } else {
            Err("Camera video format header is neither VideoInfo nor VideoInfo2")
        }
    }
}

fn dimensions(media: &AM_MEDIA_TYPE) -> R<(usize, usize, bool)> {
    let bitmap = bitmap_header(media)?;
    if bitmap.biWidth <= 0 || bitmap.biHeight == 0 || bitmap.biHeight == i32::MIN {
        return Err("Camera frame dimensions are invalid");
    }
    let width = bitmap.biWidth as usize;
    let height = bitmap.biHeight.unsigned_abs() as usize;
    if !valid_dimensions(width, height) || bitmap.biSizeImage as usize > MAX_SAMPLE_BYTES {
        return Err("Camera frame size is outside the bounded capture dimensions");
    }
    Ok((width, height, bitmap.biHeight > 0))
}

/// The layout, dimensions and stride of a connected media type, whichever of the supported subtypes it is.
fn frame_format(media: &AM_MEDIA_TYPE) -> R<CaptureFormat> {
    let (width, height, bottom_up) = dimensions(media)?;
    let pixel = pixel_format_from_subtype(media.subtype);
    match pixel {
        PixelFormat::Rgb32 => {
            let bitmap = bitmap_header(media)?;
            if bitmap.biBitCount != 32 || bitmap.biCompression != 0 {
                return Err("Camera RGB32 frame is not 32-bit uncompressed");
            }
            let pitch = i32::try_from(width * 4).map_err(|_| "Camera RGB32 stride overflows")?;
            Ok(CaptureFormat {
                pixel,
                width,
                height,
                stride: if bottom_up { -pitch } else { pitch },
            })
        }
        PixelFormat::Rgb24 => {
            let bitmap = bitmap_header(media)?;
            // biPlanes is not checked: the colour converter OBS's NV12 goes through reports 3 for its RGB24 output.
            if bitmap.biBitCount != 24 || bitmap.biCompression != 0 {
                return Err("Camera RGB24 frame is not 24-bit uncompressed");
            }
            let pitch = i32::try_from((width * 3).next_multiple_of(4))
                .map_err(|_| "Camera RGB24 stride overflows")?;
            Ok(CaptureFormat {
                pixel,
                width,
                height,
                stride: if bottom_up { -pitch } else { pitch },
            })
        }
        PixelFormat::Nv12 | PixelFormat::I420 => Ok(CaptureFormat {
            pixel,
            width,
            height,
            stride: i32::try_from(width).map_err(|_| "Camera YUV stride overflows")?,
        }),
        PixelFormat::Yuy2 => Ok(CaptureFormat {
            pixel,
            width,
            height,
            stride: i32::try_from(width * 2).map_err(|_| "Camera YUY2 stride overflows")?,
        }),
        PixelFormat::Mjpeg => Ok(CaptureFormat {
            pixel,
            width,
            height,
            stride: 0,
        }),
        PixelFormat::Other => Err(
            "Camera output is not a supported video format (NV12, I420, YUY2, RGB32, RGB24 or MJPEG)",
        ),
    }
}

/// Whether the source's first output pin lists at least one media type.
fn offers_a_format(source: &IBaseFilter) -> bool {
    let Some(output) = pin(source, PINDIR_OUTPUT) else {
        return false;
    };
    // SAFETY: plain enumeration; each returned type is an owned CoTaskMem block freed by `Media`.
    unsafe {
        let Ok(types) = output.EnumMediaTypes() else {
            return false;
        };
        let mut found = [std::ptr::null_mut::<AM_MEDIA_TYPE>()];
        let mut count = 0u32;
        let ok = types.Next(&mut found, Some(&mut count)) == HRESULT(0) && !found[0].is_null();
        if ok {
            drop(Media::take(found[0]));
        }
        ok
    }
}

/// The first pin of `filter` that points `direction`.
fn pin(filter: &IBaseFilter, direction: PIN_DIRECTION) -> Option<IPin> {
    // SAFETY: plain enumeration of a filter this thread owns.
    unsafe {
        let pins = filter.EnumPins().ok()?;
        for _ in 0..16 {
            let mut found = [None];
            if pins.Next(&mut found, None) != HRESULT(0) {
                break;
            }
            let candidate = found[0].take()?;
            if candidate.QueryDirection().ok()? == direction {
                return Some(candidate);
            }
        }
        None
    }
}

fn configure(builder: &ICaptureGraphBuilder2, source: &IBaseFilter, target: Target) -> R<()> {
    // SAFETY: owned graph on this thread, only bounded native formats may be selected.
    unsafe {
        let mut pointer = std::ptr::null_mut();
        builder
            .FindInterface(
                Some(&PIN_CATEGORY_CAPTURE),
                Some(&MEDIATYPE_Video),
                source,
                &IAMStreamConfig::IID,
                &mut pointer,
            )
            .ok();
        // Virtual cameras (OBS) may not expose IAMStreamConfig or capabilities: keep the filter's own default format;
        // the bounded checks on the negotiated type and allocator still apply.
        if pointer.is_null() {
            return Ok(());
        }
        let config = IAMStreamConfig::from_raw(pointer);
        let (mut count, mut size) = (0, 0);
        if config
            .GetNumberOfCapabilities(&mut count, &mut size)
            .is_err()
        {
            return Ok(());
        }
        if !(1..=512).contains(&count) || !(1..=4096).contains(&size) {
            return Ok(());
        }
        let mut capabilities = vec![0; size as usize];
        let mut modes = Vec::new();
        let mut medias = Vec::new();
        for index in 0..count {
            let mut pointer = std::ptr::null_mut();
            capabilities.fill(0);
            let result = config.GetStreamCaps(index, &mut pointer, capabilities.as_mut_ptr());
            if pointer.is_null() {
                continue;
            }
            let media = Media::take(pointer);
            if result.is_err() {
                continue;
            }
            if let Ok((width, height, _)) = dimensions(&media.0) {
                // `dimensions` checked the header size; the capability block may be unaligned.
                let interval = if media.0.formattype == FORMAT_VideoInfo {
                    std::ptr::addr_of_mut!(
                        (*media.0.pbFormat.cast::<VIDEOINFOHEADER>()).AvgTimePerFrame
                    )
                } else {
                    std::ptr::addr_of_mut!(
                        (*media.0.pbFormat.cast::<VIDEOINFOHEADER2>()).AvgTimePerFrame
                    )
                };
                if size as usize >= size_of::<VIDEO_STREAM_CONFIG_CAPS>() {
                    let caps = capabilities
                        .as_ptr()
                        .cast::<VIDEO_STREAM_CONFIG_CAPS>()
                        .read_unaligned();
                    if caps.MaxFrameInterval > 0
                        && caps.MinFrameInterval > 0
                        && let Some(fps) = format::nearest_fps_for(
                            10_000_000.0 / caps.MaxFrameInterval as f64,
                            10_000_000.0 / caps.MinFrameInterval as f64,
                            target.fps,
                        )
                    {
                        interval.write_unaligned(
                            ((10_000_000.0 / fps).round() as i64)
                                .clamp(caps.MinFrameInterval, caps.MaxFrameInterval),
                        );
                    }
                }
                let duration = interval.read_unaligned();
                let fps = (duration > 0).then(|| 10_000_000.0 / duration as f64);
                modes.push(Mode {
                    width,
                    height,
                    fps,
                    format: pixel_format_from_subtype(media.0.subtype),
                });
                medias.push(media);
            }
        }
        let order = format::order_modes(&modes, target);
        debug!(
            enumerated = modes.len(),
            valid = order.len(),
            "enumerated DirectShow camera modes"
        );
        for index in order {
            if config.SetFormat(&medias[index].0).is_ok() {
                debug!(mode = ?modes[index], "DirectShow SetFormat succeeded");
                return Ok(());
            }
        }
        // Keep the filter's own default format if SetFormat rejected every enumerated capability.
        debug!("DirectShow SetFormat did not accept any enumerated mode; keeping default");
        Ok(())
    }
}

struct Capture {
    control: IMediaControl,
    grabber: ISampleGrabber,
    callback: Option<ISampleGrabberCB>,
}
impl Drop for Capture {
    fn drop(&mut self) {
        // SAFETY: Stop drains streaming callbacks before the thread releases graph references. The callback itself
        // owns all state needed by an in-flight call.
        unsafe {
            let _ = self.control.Stop();
            let _ = self.grabber.SetCallback(std::ptr::null_mut(), 0);
        }
    }
}

/// Runs the DirectShow graph on this thread in a single-threaded apartment.
pub(super) fn run(
    stop: &AtomicBool,
    device: Option<DeviceRef<'_>>,
    target: Target,
    opened: &mut dyn FnMut(),
    emit: &mut dyn FnMut(Vec<u8>) -> Result<()>,
) -> Result<()> {
    // SAFETY: balanced with CoUninitialize below on this thread, after every COM object of `run_graph` was dropped.
    unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }
        .ok()
        .map_err(|e| Error::unavailable(format!("COM could not start on this thread: {e}")))?;
    let result = run_graph(stop, device, target, opened, emit);
    // SAFETY: matches the CoInitializeEx above.
    unsafe { CoUninitialize() };
    result
}

fn run_graph(
    stop: &AtomicBool,
    device: Option<DeviceRef<'_>>,
    target: Target,
    opened: &mut dyn FnMut(),
    emit: &mut dyn FnMut(Vec<u8>) -> Result<()>,
) -> Result<()> {
    if stop.load(Ordering::Acquire) {
        return Ok(());
    }
    let frame_interval = Duration::from_nanos(1_000_000_000 / u64::from(target.fps.max(1)));
    let wanted = match device {
        Some(DeviceRef::DirectShow(name)) => Some(format!("dshow:{name}")),
        _ => None,
    };
    let (_, _, moniker) = monikers()?
        .into_iter()
        .find(|(id, _, _)| wanted.as_deref().is_none_or(|selected| selected == id))
        .ok_or(crate::camera::NOT_FOUND)?;
    // SAFETY: the only activation path, called after an explicit camera-on gesture. Graph, format negotiation and
    // teardown all remain on this thread.
    let (capture, receive, format) = unsafe {
        let source: IBaseFilter = moniker.BindToObject(None, None).map_err(|error| {
            debug!(?error, "DirectShow moniker BindToObject failed");
            reason(error.code())
        })?;
        let graph: IGraphBuilder = CoCreateInstance(&CLSID_FilterGraph, None, CLSCTX_INPROC_SERVER)
            .map_err(|error| {
                debug!(?error, "CoCreateInstance(CLSID_FilterGraph) failed");
                UNAVAILABLE
            })?;
        let builder: ICaptureGraphBuilder2 =
            CoCreateInstance(&CLSID_CaptureGraphBuilder2, None, CLSCTX_INPROC_SERVER).map_err(
                |error| {
                    debug!(
                        ?error,
                        "CoCreateInstance(CLSID_CaptureGraphBuilder2) failed"
                    );
                    UNAVAILABLE
                },
            )?;
        builder.SetFiltergraph(&graph).map_err(|error| {
            debug!(?error, "DirectShow SetFiltergraph failed");
            UNAVAILABLE
        })?;
        graph.AddFilter(&source, w!("Camera")).map_err(|error| {
            debug!(?error, "DirectShow AddFilter(Camera) failed");
            UNAVAILABLE
        })?;
        // A virtual camera whose app is not running offers no format at all, and OBS's filter then crashes the host
        // process when a connection is attempted; refuse before connecting anything.
        if !offers_a_format(&source) {
            debug!("DirectShow source offers no media types");
            return Err(
                "This camera offers no video format; start the virtual camera in its own app first"
                    .into(),
            );
        }
        configure(&builder, &source, target)?;
        let filter: IBaseFilter = CoCreateInstance(&SAMPLE_GRABBER, None, CLSCTX_INPROC_SERVER)
            .map_err(|error| {
                debug!(?error, "CoCreateInstance(SAMPLE_GRABBER) failed");
                UNAVAILABLE
            })?;
        let grabber: ISampleGrabber = filter.cast().map_err(|_| UNAVAILABLE)?;
        let mut capture = Capture {
            control: graph.cast().map_err(|_| UNAVAILABLE)?,
            grabber,
            callback: None,
        };
        capture
            .grabber
            .SetBufferSamples(BOOL(0))
            .ok()
            .map_err(|_| "Sample grabber refused to disable buffering")?;
        graph
            .AddFilter(&filter, w!("Camera frames"))
            .map_err(|_| UNAVAILABLE)?;
        let sink: IBaseFilter = CoCreateInstance(&NULL_RENDERER, None, CLSCTX_INPROC_SERVER)
            .map_err(|_| UNAVAILABLE)?;
        graph
            .AddFilter(&sink, w!("Camera sink"))
            .map_err(|_| UNAVAILABLE)?;
        let ask = |subtype: GUID, formattype: GUID| -> R<()> {
            let requested = AM_MEDIA_TYPE {
                majortype: MEDIATYPE_Video,
                subtype,
                formattype,
                ..Default::default()
            };
            capture
                .grabber
                .SetMediaType(&requested)
                .ok()
                .map_err(|_| "Sample grabber refused the requested media type")
        };
        let wire = |from: &IBaseFilter, to: &IBaseFilter| -> R<()> {
            let output = pin(from, PINDIR_OUTPUT).ok_or("Camera filter has no output pin")?;
            let input = pin(to, PINDIR_INPUT).ok_or("Graph filter has no input pin")?;
            graph
                .Connect(&output, &input)
                .map_err(|_| "Windows could not connect this camera to the frame grabber")
        };
        // Pin by pin first, taking the camera's own YUV, RGB or MJPEG format directly so no converter is inserted
        // unnecessarily.
        let mut direct = false;
        for (subtype, formattype) in [
            (NV12, GUID::zeroed()),
            (I420, GUID::zeroed()),
            (IYUV, GUID::zeroed()),
            (YUY2, GUID::zeroed()),
            (MEDIASUBTYPE_RGB32, FORMAT_VideoInfo),
            (MEDIASUBTYPE_RGB24, FORMAT_VideoInfo),
            (MJPG, GUID::zeroed()),
        ] {
            ask(subtype, formattype)?;
            if wire(&source, &filter).is_ok() {
                direct = true;
                break;
            }
        }
        if direct {
            wire(&filter, &sink)?;
        } else {
            // Fall back to RenderStream so DirectShow can insert a colour converter / decompressor for formats that do
            // not connect directly.
            let mut rendered = false;
            for subtype in [MEDIASUBTYPE_RGB32, MEDIASUBTYPE_RGB24] {
                ask(subtype, FORMAT_VideoInfo)?;
                if builder
                    .RenderStream(
                        Some(&PIN_CATEGORY_CAPTURE),
                        &MEDIATYPE_Video,
                        &source,
                        &filter,
                        &sink,
                    )
                    .is_ok()
                {
                    rendered = true;
                    break;
                }
            }
            if !rendered {
                debug!("DirectShow could not connect or render stream for camera");
                return Err(UNAVAILABLE.into());
            }
        }
        let mut media = Media(AM_MEDIA_TYPE::default());
        capture
            .grabber
            .GetConnectedMediaType(&mut media.0)
            .ok()
            .map_err(|_| "Sample grabber has no connected media type after the graph was wired")?;
        let format = frame_format(&media.0)?;
        debug!(?format, "DirectShow camera connected");
        let min_bytes = format.expected_bytes().unwrap_or(1);
        let max_bytes = format.max_sample_bytes();
        // Check the actual negotiated allocator before any filter starts delivering.
        let pins = filter
            .EnumPins()
            .map_err(|_| "Sample grabber pins could not be listed")?;
        let mut bounded_allocator = false;
        for _ in 0..16 {
            let mut pin = [None];
            if pins.Next(&mut pin, None) != HRESULT(0) {
                break;
            }
            let Some(pin) = pin[0].take() else { break };
            if let Ok(input) = pin.cast::<IMemInputPin>() {
                let properties = input
                    .GetAllocator()
                    .and_then(|allocator| allocator.GetProperties())
                    .map_err(|_| "Sample grabber input has no readable allocator")?;
                if !(1..=64).contains(&properties.cBuffers)
                    || (properties.cbBuffer as usize) < min_bytes
                    || properties.cbBuffer as usize > max_bytes
                    || !(0..=4096).contains(&properties.cbPrefix)
                {
                    debug!(
                        buffers = properties.cBuffers,
                        cb_buffer = properties.cbBuffer,
                        prefix = properties.cbPrefix,
                        min_bytes,
                        max_bytes,
                        "DirectShow allocator outside bounded buffer size"
                    );
                    return Err(
                        "Sample grabber allocator is outside the bounded buffer size".into(),
                    );
                }
                bounded_allocator = true;
            }
        }
        if !bounded_allocator {
            return Err("Sample grabber has no memory input pin".into());
        }
        let (send, receive) = mpsc::sync_channel(1);
        let callback: ISampleGrabberCB = Callback {
            send,
            last: Mutex::new((Instant::now() - frame_interval, false)),
            frame_interval,
            min_bytes,
            max_bytes,
            format,
        }
        .into();
        capture
            .grabber
            .SetCallback(callback.as_raw(), 0)
            .ok()
            .map_err(|_| "Sample grabber refused the frame callback")?;
        capture.callback = Some(callback);
        if !stop.load(Ordering::Acquire) {
            // A live source stamps samples on its own clock. With a graph clock the null renderer holds each sample
            // until its stamp comes round, which stalls the source after the first frame.
            if let Ok(media_filter) = graph.cast::<IMediaFilter>() {
                let _ = media_filter.SetSyncSource(None);
            }
            capture.control.Run().map_err(|error| {
                debug!(?error, "DirectShow IMediaControl::Run failed");
                reason(error.code())
            })?;
        }
        (capture, receive, format)
    };
    // As with Media Foundation, the start succeeds with the first picture.
    let mut first_picture = true;
    let first = if format.pixel != PixelFormat::Mjpeg && format.stride < 0 {
        format.stride.unsigned_abs() as usize * (format.height - 1)
    } else {
        0
    };
    let mut last = Instant::now();
    while !stop.load(Ordering::Acquire) {
        match receive.recv_timeout(Duration::from_millis(50)) {
            Ok(bytes) => {
                let bytes = bytes?;
                match frame::convert_to_rgba(&bytes, first, format, target.width, target.height) {
                    Ok(rgba) => {
                        last = Instant::now();
                        if std::mem::take(&mut first_picture) {
                            debug!(
                                ?format,
                                bottom_up = format.stride < 0,
                                "DirectShow camera first picture"
                            );
                            opened();
                        }
                        if !stop.load(Ordering::Acquire) {
                            emit(rgba)?;
                        }
                    }
                    Err(error) if format.pixel == PixelFormat::Mjpeg => {
                        debug!(error, "skipping undecodable DirectShow MJPEG sample");
                    }
                    Err(error) => {
                        debug!(error, ?format, "DirectShow frame conversion failed");
                        return Err(error.into());
                    }
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) if last.elapsed() < Duration::from_secs(5) => {}
            _ => return Err(Error::from(TIMEOUT)),
        }
    }
    drop(capture);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn directshow_media_headers_accept_4k_rgb32_mjpeg_and_odd_sizes() {
        let make_media = |header: &mut VIDEOINFOHEADER, subtype: GUID| AM_MEDIA_TYPE {
            majortype: MEDIATYPE_Video,
            subtype,
            formattype: FORMAT_VideoInfo,
            cbFormat: size_of::<VIDEOINFOHEADER>() as u32,
            pbFormat: (header as *mut VIDEOINFOHEADER).cast(),
            ..Default::default()
        };

        let mut header = VIDEOINFOHEADER::default();
        header.bmiHeader.biWidth = 3840;
        header.bmiHeader.biHeight = 2160;
        header.bmiHeader.biPlanes = 1;
        header.bmiHeader.biBitCount = 32;
        let media = make_media(&mut header, MEDIASUBTYPE_RGB32);
        let fmt = frame_format(&media).unwrap();
        assert_eq!(
            fmt,
            CaptureFormat {
                pixel: PixelFormat::Rgb32,
                width: 3840,
                height: 2160,
                stride: -(3840 * 4),
            }
        );

        // MJPEG 1920x1080
        let mut header = VIDEOINFOHEADER::default();
        header.bmiHeader.biWidth = 1920;
        header.bmiHeader.biHeight = 1080;
        let media = make_media(&mut header, MJPG);
        assert_eq!(
            frame_format(&media).unwrap(),
            CaptureFormat {
                pixel: PixelFormat::Mjpeg,
                width: 1920,
                height: 1080,
                stride: 0,
            }
        );

        // Odd-sized NV12 is accepted instead of rejected.
        let mut header = VIDEOINFOHEADER::default();
        header.bmiHeader.biWidth = 853;
        header.bmiHeader.biHeight = 481;
        let mut media = make_media(&mut header, NV12);
        assert_eq!(
            frame_format(&media).unwrap(),
            CaptureFormat {
                pixel: PixelFormat::Nv12,
                width: 853,
                height: 481,
                stride: 853,
            }
        );

        // Truncated header is rejected.
        media.cbFormat -= 1;
        assert!(frame_format(&media).is_err());
    }
}
