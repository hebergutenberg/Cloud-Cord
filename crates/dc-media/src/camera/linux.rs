//! Linux cameras through V4L2: single-plane memory-mapped streaming of YUYV or MJPEG, the formats nearly every webcam
//! and virtual camera (v4l2loopback, OBS) offers, converted by the same code as the Windows backends (`frame.rs`).
//! Adapted from Serein's `camera/linux.rs` (`crates/discord-voice`, MIT OR Apache-2.0): its minimal declarations of
//! `linux/videodev2.h` and its streaming loop, with gravecord's targets and converter.
#![allow(unsafe_code)]

use super::format::PixelFormat;
use super::frame::{CaptureFormat, convert_to_rgba};
use super::{CameraDevice, NOT_FOUND, Target};
use crate::{Error, Result};
use std::fs::{File, OpenOptions};
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{FileTypeExt, OpenOptionsExt};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const MAX_FRAME_BYTES: usize = 16 * 1024 * 1024;
const MAX_BUFFERS: u32 = 4;
/// `V4L2_BUF_TYPE_VIDEO_CAPTURE` and `V4L2_MEMORY_MMAP`.
const CAPTURE: u32 = 1;
const MMAP: u32 = 1;
const YUYV: u32 = u32::from_le_bytes(*b"YUYV");
const MJPEG: u32 = u32::from_le_bytes(*b"MJPG");
/// The device nodes probed: `/dev/video0` to `/dev/video63`.
const NODES: u32 = 64;
const DENIED: &str = "Camera access was denied. Allow access to /dev/video devices for your user (the video group) and try again.";

// `ioctl` numbers of linux/videodev2.h.
const QUERYCAP: u32 = 0;
const S_FMT: u32 = 5;
const REQBUFS: u32 = 8;
const QUERYBUF: u32 = 9;
const QBUF: u32 = 15;
const DQBUF: u32 = 17;
const STREAMON: u32 = 18;
const STREAMOFF: u32 = 19;
const S_PARM: u32 = 22;

#[repr(C)]
#[derive(Default)]
struct Capability {
    driver: [u8; 16],
    card: [u8; 32],
    bus: [u8; 32],
    version: u32,
    capabilities: u32,
    device_caps: u32,
    reserved: [u32; 3],
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Pixels {
    width: u32,
    height: u32,
    format: u32,
    field: u32,
    stride: u32,
    size: u32,
    colorspace: u32,
    private: u32,
    flags: u32,
    ycbcr: u32,
    quantization: u32,
    transfer: u32,
}

/// `v4l2_streamparm`: the type, then the 200-byte capture union.
#[repr(C)]
struct StreamParameters {
    kind: u32,
    capability: u32,
    mode: u32,
    numerator: u32,
    denominator: u32,
    rest: [u32; 46],
}

#[repr(C)]
union FormatData {
    pixels: Pixels,
    raw: [u8; 200],
    _alignment: usize,
}

#[repr(C)]
struct Format {
    kind: u32,
    data: FormatData,
}

#[repr(C)]
#[derive(Default)]
struct RequestBuffers {
    count: u32,
    kind: u32,
    memory: u32,
    capabilities: u32,
    flags: u8,
    reserved: [u8; 3],
}

#[repr(C)]
union BufferLocation {
    offset: u32,
    _alignment: usize,
}

#[repr(C)]
struct Buffer {
    index: u32,
    kind: u32,
    used: u32,
    flags: u32,
    field: u32,
    timestamp: libc::timeval,
    timecode: [u32; 4],
    sequence: u32,
    memory: u32,
    location: BufferLocation,
    length: u32,
    reserved: u32,
    request: u32,
}

impl Buffer {
    fn new(index: u32) -> Self {
        // SAFETY: the UAPI struct holds only integers (and timeval's integers).
        let mut buffer: Self = unsafe { std::mem::zeroed() };
        buffer.index = index;
        buffer.kind = CAPTURE;
        buffer.memory = MMAP;
        buffer
    }
}

fn control<T>(file: &File, number: u32, value: &mut T) -> io::Result<()> {
    let request = match number {
        QUERYCAP => libc::_IOR::<T>(b'V' as u32, number),
        STREAMON | STREAMOFF => libc::_IOW::<T>(b'V' as u32, number),
        _ => libc::_IOWR::<T>(b'V' as u32, number),
    };
    // SAFETY: every caller pairs a fixed V4L2 request with its repr(C) argument, whose size the request encodes; the
    // kernel borrows the argument for the call only.
    if unsafe { libc::ioctl(file.as_raw_fd(), request, value as *mut T) } == -1 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

struct Mapping {
    address: *mut libc::c_void,
    length: usize,
}

impl Drop for Mapping {
    fn drop(&mut self) {
        // SAFETY: exactly the mapping this owner made.
        unsafe { libc::munmap(self.address, self.length) };
    }
}

struct Capture {
    file: File,
    mappings: Vec<Mapping>,
    pixels: Pixels,
    streaming: bool,
}

impl Drop for Capture {
    fn drop(&mut self) {
        if self.streaming {
            let mut kind = CAPTURE;
            let _ = control(&self.file, STREAMOFF, &mut kind);
        }
        // Unmapped before the file closes.
        self.mappings.clear();
    }
}

fn device_file(path: &str) -> std::result::Result<File, &'static str> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
        .open(path)
        .map_err(|reason| {
            if reason.kind() == io::ErrorKind::PermissionDenied {
                DENIED
            } else {
                "The camera is disconnected, busy or unavailable"
            }
        })?;
    if !file
        .metadata()
        .is_ok_and(|meta| meta.file_type().is_char_device())
    {
        return Err("The device is not a camera");
    }
    Ok(file)
}

/// The device's capabilities, when it captures single-plane video by streaming (a metadata node does not).
fn capabilities(file: &File) -> std::result::Result<Capability, &'static str> {
    let mut capability = Capability::default();
    control(file, QUERYCAP, &mut capability).map_err(|_| "The device is not a camera")?;
    let caps = if capability.capabilities & 0x8000_0000 != 0 {
        capability.device_caps
    } else {
        capability.capabilities
    };
    // V4L2_CAP_VIDEO_CAPTURE and V4L2_CAP_STREAMING.
    if caps & 0x1 == 0 || caps & 0x0400_0000 == 0 {
        return Err("The device does not stream single-plane video");
    }
    Ok(capability)
}

/// `/dev/videoN` back from a device id's path, when it is one of the probed nodes.
pub(crate) fn node(path: &str) -> Option<u32> {
    let index = path.strip_prefix("/dev/video")?.parse::<u32>().ok()?;
    (index < NODES && path == format!("/dev/video{index}")).then_some(index)
}

pub(super) fn devices() -> Result<Vec<CameraDevice>> {
    let mut devices = Vec::new();
    let mut denied = false;
    for index in 0..NODES {
        let path = format!("/dev/video{index}");
        let capability = match device_file(&path).and_then(|file| capabilities(&file)) {
            Ok(capability) => capability,
            Err(error) => {
                denied |= error == DENIED;
                continue;
            }
        };
        let end = capability
            .card
            .iter()
            .position(|byte| *byte == 0)
            .unwrap_or(capability.card.len());
        devices.push(CameraDevice {
            id: format!("v4l2:{path}"),
            name: String::from_utf8_lossy(&capability.card[..end])
                .trim()
                .to_owned(),
        });
        if devices.len() == 32 {
            break;
        }
    }
    if devices.is_empty() && denied {
        return Err(Error::unavailable(DENIED));
    }
    Ok(devices)
}

/// A format the converter takes at a size it accepts.
fn usable(pixels: Pixels) -> bool {
    super::format::valid_dimensions(pixels.width as usize, pixels.height as usize)
        && pixels.size != 0
        && pixels.size as usize <= MAX_FRAME_BYTES
        && match pixels.format {
            MJPEG => true,
            YUYV => {
                pixels.width.is_multiple_of(2)
                    && (pixels.width as usize * 2..=pixels.width as usize * 2 + 4096)
                        .contains(&(pixels.stride as usize))
                    && pixels.stride as usize * pixels.height as usize <= pixels.size as usize
            }
            _ => false,
        }
}

/// Asks for the target's rate; the driver keeps its nearest.
fn ask_rate(file: &File, fps: u32) {
    let mut timing = StreamParameters {
        kind: CAPTURE,
        capability: 0,
        mode: 0,
        numerator: 1,
        denominator: fps,
        rest: [0; 46],
    };
    let _ = control(file, S_PARM, &mut timing);
}

/// Opens streaming at the target's size: MJPEG when the device gives it at that size, as webcams do at full rate over
/// USB 2 (uncompressed YUYV at 720p is 10 fps there), else YUYV, which needs no decoding.
fn configure(file: File, target: Target) -> std::result::Result<Capture, &'static str> {
    capabilities(&file)?;
    let mut chosen = None;
    for format in [MJPEG, YUYV] {
        let mut request = Format {
            kind: CAPTURE,
            data: FormatData { raw: [0; 200] },
        };
        request.data.pixels = Pixels {
            width: target.width as u32,
            height: target.height as u32,
            format,
            field: 1,
            ..Pixels::default()
        };
        if control(&file, S_FMT, &mut request).is_err() {
            continue;
        }
        // SAFETY: CAPTURE selects the pixels member, with the driver's adjustments.
        let pixels = unsafe { request.data.pixels };
        if !usable(pixels) {
            continue;
        }
        // A format at less than the target loses to the other at the target.
        let full = pixels.width as usize >= target.width && pixels.height as usize >= target.height;
        if full || chosen.is_none() {
            chosen = Some((format, pixels));
        }
        if full {
            break;
        }
    }
    let (format, _) = chosen.ok_or("The camera offers neither YUYV nor MJPEG")?;
    // Set the chosen format last, so it is the one in force.
    let mut request = Format {
        kind: CAPTURE,
        data: FormatData { raw: [0; 200] },
    };
    request.data.pixels = Pixels {
        width: target.width as u32,
        height: target.height as u32,
        format,
        field: 1,
        ..Pixels::default()
    };
    control(&file, S_FMT, &mut request).map_err(|_| "The camera's format could not be set")?;
    // SAFETY: as above.
    let pixels = unsafe { request.data.pixels };
    if !usable(pixels) {
        return Err("The camera's format could not be set");
    }
    ask_rate(&file, target.fps);
    let mut capture = Capture {
        file,
        mappings: Vec::new(),
        pixels,
        streaming: false,
    };
    let mut request = RequestBuffers {
        count: 3,
        kind: CAPTURE,
        memory: MMAP,
        ..RequestBuffers::default()
    };
    control(&capture.file, REQBUFS, &mut request)
        .map_err(|_| "The camera is busy or cannot allocate capture buffers")?;
    if !(1..=MAX_BUFFERS).contains(&request.count) {
        return Err("The camera asked for too many capture buffers");
    }
    for index in 0..request.count {
        let mut buffer = Buffer::new(index);
        control(&capture.file, QUERYBUF, &mut buffer)
            .map_err(|_| "A camera buffer could not be queried")?;
        let length = buffer.length as usize;
        if length < pixels.size as usize || length > MAX_FRAME_BYTES {
            return Err("A camera buffer is larger than allowed");
        }
        // SAFETY: the driver's offset from QUERYBUF, a checked length and a live file; the mapping's owner releases it.
        let address = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                length,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED,
                capture.file.as_raw_fd(),
                // SAFETY: CAPTURE with MMAP gives the offset member.
                buffer.location.offset as libc::off_t,
            )
        };
        if address == libc::MAP_FAILED || address.is_null() {
            return Err("A camera buffer could not be mapped");
        }
        capture.mappings.push(Mapping { address, length });
        control(&capture.file, QBUF, &mut buffer)
            .map_err(|_| "A camera buffer could not be queued")?;
    }
    let mut kind = CAPTURE;
    control(&capture.file, STREAMON, &mut kind)
        .map_err(|_| "The camera is busy or capture could not start")?;
    capture.streaming = true;
    Ok(capture)
}

fn open(stop: &AtomicBool, path: Option<&str>, target: Target) -> Result<Option<Capture>> {
    let nodes = match path {
        Some(path) => {
            let index = node(path).ok_or(Error::invalid("not a camera device path"))?;
            index..index + 1
        }
        None => 0..NODES,
    };
    let mut error: Option<&'static str> = None;
    for index in nodes {
        if stop.load(Ordering::Acquire) {
            return Ok(None);
        }
        match device_file(&format!("/dev/video{index}")).and_then(|file| configure(file, target)) {
            Ok(capture) => return Ok(Some(capture)),
            Err(reason) if error != Some(DENIED) => error = Some(reason),
            Err(_) => {}
        }
    }
    Err(Error::unavailable(match (path, error) {
        (_, Some(DENIED)) => DENIED,
        (None, _) => NOT_FOUND,
        (Some(_), Some(reason)) => reason,
        (Some(_), None) => NOT_FOUND,
    }))
}

/// Streams `path` (or the first camera that opens) until `stop`, handing each picture to `emit` as RGBA at the
/// target's size.
pub(super) fn run(
    stop: &AtomicBool,
    path: Option<&str>,
    target: Target,
    opened: &mut dyn FnMut(),
    emit: &mut dyn FnMut(Vec<u8>) -> Result<()>,
) -> Result<()> {
    let Some(capture) = open(stop, path, target)? else {
        return Ok(());
    };
    opened();
    let format = CaptureFormat {
        pixel: if capture.pixels.format == YUYV {
            PixelFormat::Yuy2
        } else {
            PixelFormat::Mjpeg
        },
        width: capture.pixels.width as usize,
        height: capture.pixels.height as usize,
        stride: if capture.pixels.format == YUYV {
            capture.pixels.stride as i32
        } else {
            0
        },
    };
    let mut last_frame = Instant::now();
    while !stop.load(Ordering::Acquire) {
        if last_frame.elapsed() >= Duration::from_secs(5) {
            return Err(Error::failed(
                "The camera stopped delivering pictures; check the device and try again",
            ));
        }
        let mut poll = libc::pollfd {
            fd: capture.file.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: one live descriptor and a one-element pollfd.
        let ready = unsafe { libc::poll(&mut poll, 1, 100) };
        if ready < 0 {
            if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(Error::failed("Polling the camera failed"));
        }
        if poll.revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0 {
            return Err(Error::failed("The camera was disconnected"));
        }
        if ready == 0 || stop.load(Ordering::Acquire) {
            continue;
        }
        let mut buffer = Buffer::new(0);
        if let Err(reason) = control(&capture.file, DQBUF, &mut buffer) {
            if matches!(
                reason.kind(),
                io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
            ) {
                continue;
            }
            return Err(Error::failed("A camera picture could not be read"));
        }
        let mapping = capture
            .mappings
            .get(buffer.index as usize)
            .ok_or(Error::failed("The camera returned an unknown buffer"))?;
        let used = buffer.used as usize;
        // V4L2_BUF_FLAG_ERROR marks a damaged picture: it is skipped.
        let picture = if used != 0 && used <= mapping.length && buffer.flags & 0x40 == 0 {
            // SAFETY: DQBUF gives this process the buffer until QBUF; the length was checked against the mapping and
            // the conversion finishes before it is queued again.
            let bytes = unsafe { std::slice::from_raw_parts(mapping.address.cast::<u8>(), used) };
            convert_to_rgba(bytes, 0, format, target.width, target.height).ok()
        } else {
            None
        };
        control(&capture.file, QBUF, &mut buffer)
            .map_err(|_| Error::failed("A camera buffer could not be queued again"))?;
        if let Some(rgba) = picture {
            last_frame = Instant::now();
            if !stop.load(Ordering::Acquire) {
                emit(rgba)?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_canonical_probed_nodes_are_device_paths() {
        assert_eq!(node("/dev/video0"), Some(0));
        assert_eq!(node("/dev/video63"), Some(63));
        assert_eq!(node("/dev/video64"), None);
        assert_eq!(node("/dev/video01"), None);
        assert_eq!(node("/dev/../dev/video0"), None);
        assert_eq!(node("/dev/sda"), None);
    }

    #[test]
    fn the_uapi_layouts_match_the_linux_headers() {
        assert_eq!(std::mem::size_of::<Capability>(), 104);
        assert_eq!(std::mem::size_of::<Pixels>(), 48);
        assert_eq!(std::mem::size_of::<StreamParameters>(), 204);
        assert_eq!(std::mem::size_of::<Format>(), 208);
        assert_eq!(std::mem::size_of::<RequestBuffers>(), 20);
        assert_eq!(std::mem::size_of::<Buffer>(), 88);
    }

    #[test]
    fn yuyv_needs_an_even_width_and_a_bounded_stride() {
        let yuyv = |width, stride| Pixels {
            width,
            height: 720,
            format: YUYV,
            stride,
            size: stride * 720,
            ..Pixels::default()
        };
        assert!(usable(yuyv(1280, 2560)));
        assert!(!usable(yuyv(1281, 2562)));
        assert!(!usable(yuyv(1280, 100)));
        assert!(!usable(Pixels {
            format: u32::from_le_bytes(*b"NV12"),
            ..yuyv(1280, 2560)
        }));
    }
}
