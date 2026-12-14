//! Multi-container, multi-codec video track demuxer for VOD playback, GIFV clips, and thumbnails.
//!
//! Supports MP4/MOV (ISOBMFF) and WebM/Matroska (EBML/MKV) containers with H.264, HEVC, VP8, VP9, and AV1 video
//! tracks. All bounds are checked against the in-memory slice so corrupt or truncated files return clean errors.

use crate::mp4_info::CodecInfo;
use crate::spinner::{be32, be64, boxes, child, path};
use dc_media::decode::VideoCodec;

/// Per-sample timing and sync point info for VOD playback (timestamps in `100 ns` units, display-zeroed).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct VodSample {
    pub index: usize,
    pub pts_100ns: i64,
    pub duration_100ns: i64,
    pub is_sync: bool,
}

/// Container format detected from file headers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ContainerFormat {
    Mp4,
    WebM,
    Mkv,
}

impl ContainerFormat {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Mp4 => "MP4",
            Self::WebM => "WebM",
            Self::Mkv => "MKV",
        }
    }
}

/// Structured demux failure so the UI can distinguish unsupported codecs from corrupt/unreadable files.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ContainerError {
    UnsupportedCodec {
        container: ContainerFormat,
        codec: String,
    },
    NoVideoTrack(ContainerFormat),
    Malformed(String),
}

impl std::fmt::Display for ContainerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnsupportedCodec { container, codec } => {
                write!(
                    f,
                    "unsupported codec ({codec}) in {} container",
                    container.label()
                )
            }
            Self::NoVideoTrack(container) => {
                write!(f, "no video track in {} container", container.label())
            }
            Self::Malformed(reason) => write!(f, "{reason}"),
        }
    }
}

/// Codec-specific parameter sets needed to form self-contained decode units.
enum CodecParams {
    H264 {
        sps: Vec<Vec<u8>>,
        pps: Vec<Vec<u8>>,
        length_size: usize,
    },
    Hevc {
        param_sets: Vec<Vec<u8>>,
        length_size: usize,
    },
    Av1 {
        /// Raw `av1C` box / `CodecPrivate` bytes (for MF `MF_MT_USER_DATA`).
        av1c: Vec<u8>,
        /// Optional `configOBUs` trailing the 4-byte `av1C` header (e.g. Sequence Header OBU).
        config_obus: Vec<u8>,
    },
    Raw,
}

/// Orthogonal rotation from an MP4 track header (`tkhd`) transformation matrix.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Rotation {
    #[default]
    R0,
    R90,
    R180,
    R270,
}

/// Display orientation metadata parsed from an MP4 `tkhd` box.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct VideoTransform {
    pub rotation: Rotation,
    pub flip_x: bool,
}

impl VideoTransform {
    /// Parses the 3x3 fixed-point transformation matrix of an ISO BMFF `tkhd` FullBox payload.
    pub(crate) fn from_tkhd(payload: &[u8]) -> Self {
        let matrix_off = match payload.first() {
            Some(0) => 40,
            Some(1) => 52,
            _ => return Self::default(),
        };
        if payload.len() < matrix_off + 36 {
            return Self::default();
        }
        let fixed = |idx: usize| -> f64 {
            let off = matrix_off + idx * 4;
            let raw = i32::from_be_bytes([
                payload[off],
                payload[off + 1],
                payload[off + 2],
                payload[off + 3],
            ]);
            f64::from(raw) / 65536.0
        };
        let mut a = fixed(0);
        let mut b = fixed(1);
        let c = fixed(3);
        let d = fixed(4);
        if a * a + b * b < 1e-6 || c * c + d * d < 1e-6 {
            return Self::default();
        }
        let det = a * d - b * c;
        let flip_x = det < 0.0;
        if flip_x {
            // Undo pre-rotation horizontal reflection (`x -> -x`) so `(a, b)` encodes pure rotation.
            a = -a;
            b = -b;
        }
        let angle = b.atan2(a).to_degrees().rem_euclid(360.0);
        let rotation = if (45.0..135.0).contains(&angle) {
            Rotation::R90
        } else if (135.0..225.0).contains(&angle) {
            Rotation::R180
        } else if (225.0..315.0).contains(&angle) {
            Rotation::R270
        } else {
            Rotation::R0
        };
        Self { rotation, flip_x }
    }

    pub(crate) fn is_identity(self) -> bool {
        self.rotation == Rotation::R0 && !self.flip_x
    }

    pub(crate) fn swaps_axes(self) -> bool {
        matches!(self.rotation, Rotation::R90 | Rotation::R270)
    }

    pub(crate) fn display_dimensions(self, width: u32, height: u32) -> (u32, u32) {
        if self.swaps_axes() {
            (height, width)
        } else {
            (width, height)
        }
    }

    /// Reorients a decoded 4-channel pixel buffer (`RgbaImage` / byte-per-channel BGRA) into display orientation.
    pub(crate) fn apply_rgba(self, mut img: image::RgbaImage) -> image::RgbaImage {
        if self.flip_x {
            img = image::imageops::flip_horizontal(&img);
        }
        match self.rotation {
            Rotation::R0 => img,
            Rotation::R90 => image::imageops::rotate90(&img),
            Rotation::R180 => image::imageops::rotate180(&img),
            Rotation::R270 => image::imageops::rotate270(&img),
        }
    }
}

/// One demuxed video track from an MP4/MOV or WebM/MKV file.
pub(crate) struct VideoTrack<'a> {
    file: &'a [u8],
    container: ContainerFormat,
    codec: VideoCodec,
    dimensions: Option<(u32, u32)>,
    transform: VideoTransform,
    params: CodecParams,
    located: Vec<(usize, usize)>,
    samples: Vec<VodSample>,
    total_100ns: i64,
    reorder_depth: usize,
}

impl<'a> VideoTrack<'a> {
    /// Detects the container (WebM/MKV vs MP4/MOV) and parses its first video track.
    pub(crate) fn read(file: &'a [u8]) -> Result<Self, ContainerError> {
        if is_ebml(file) {
            parse_ebml_track(file)
        } else {
            parse_mp4_track(file, file.len())
        }
    }

    /// Reads the first video track of an MP4 file from its `moov` box alone (`moov` is the whole box, header
    /// included) while the file, `file_len` bytes long, is still arriving. Its samples are read with
    /// [`Self::sample_location`] and [`Self::unit_from`]; [`Self::sample_data`] has no file to read them from.
    pub(crate) fn read_mp4_moov(moov: &'a [u8], file_len: usize) -> Result<Self, ContainerError> {
        parse_mp4_track(moov, file_len)
    }

    pub(crate) fn codec(&self) -> VideoCodec {
        self.codec
    }

    pub(crate) fn container(&self) -> ContainerFormat {
        self.container
    }

    pub(crate) fn len(&self) -> usize {
        self.samples.len()
    }

    pub(crate) fn dimensions(&self) -> Option<(u32, u32)> {
        self.dimensions
    }

    pub(crate) fn transform(&self) -> VideoTransform {
        self.transform
    }

    pub(crate) fn display_dimensions(&self) -> Option<(u32, u32)> {
        self.dimensions
            .map(|(w, h)| self.transform.display_dimensions(w, h))
    }

    pub(crate) fn extra_data(&self) -> Vec<u8> {
        match &self.params {
            CodecParams::Av1 { av1c, .. } => av1c.clone(),
            _ => Vec::new(),
        }
    }

    pub(crate) fn vod_timing(&self) -> (&[VodSample], i64, usize) {
        (&self.samples, self.total_100ns, self.reorder_depth)
    }

    /// Presentation-order frame durations for silent looping GIFV playback.
    pub(crate) fn durations(&self) -> Option<Vec<std::time::Duration>> {
        if self.samples.is_empty() {
            return None;
        }
        let mut pts_sorted: Vec<&VodSample> = self.samples.iter().collect();
        pts_sorted.sort_by_key(|s| (s.pts_100ns, s.index));
        let mut out = Vec::with_capacity(pts_sorted.len());
        for (i, sample) in pts_sorted.iter().enumerate() {
            let delta = pts_sorted
                .get(i + 1)
                .map_or(sample.duration_100ns, |next| {
                    let gap = next.pts_100ns - sample.pts_100ns;
                    if gap > 0 { gap } else { sample.duration_100ns }
                })
                .max(10_000); // at least 1 ms
            out.push(std::time::Duration::from_secs_f64(
                delta as f64 / 10_000_000.0,
            ));
        }
        Some(out)
    }

    /// Encodes sample `index` into a decoder-ready access unit, prepending parameter sets on keyframes when needed.
    pub(crate) fn sample_data(
        &self,
        index: usize,
        prepend_headers: bool,
    ) -> Result<Vec<u8>, String> {
        let (offset, length) = self.located.get(index).ok_or("sample not found")?;
        let end = offset.checked_add(*length).ok_or("sample overflow")?;
        let raw = self.file.get(*offset..end).ok_or("sample outside file")?;
        self.encode_unit(raw, prepend_headers)
    }

    /// Where sample `index` lies in the file: its offset and length.
    pub(crate) fn sample_location(&self, index: usize) -> Option<(usize, usize)> {
        self.located.get(index).copied()
    }

    /// The decoder-ready access unit of sample `index` from its bytes `raw` (read at [`Self::sample_location`]), as
    /// [`Self::vod_sample`] makes it.
    pub(crate) fn unit_from(&self, index: usize, raw: &[u8]) -> Result<Vec<u8>, String> {
        let is_sync = self.samples.get(index).is_some_and(|sample| sample.is_sync);
        self.encode_unit(raw, index == 0 || is_sync)
    }

    fn encode_unit(&self, raw: &[u8], prepend_headers: bool) -> Result<Vec<u8>, String> {
        match &self.params {
            CodecParams::H264 {
                sps,
                pps,
                length_size,
            } => {
                let mut unit = Vec::with_capacity(raw.len() + 64);
                if prepend_headers {
                    for set in sps.iter().chain(pps) {
                        unit.extend_from_slice(&[0, 0, 0, 1]);
                        unit.extend_from_slice(set);
                    }
                }
                length_prefixed_to_annex_b(raw, *length_size, &mut unit)
                    .ok_or_else(|| "broken H.264 sample".to_owned())?;
                Ok(unit)
            }
            CodecParams::Hevc {
                param_sets,
                length_size,
            } => {
                let mut unit = Vec::with_capacity(raw.len() + 128);
                if prepend_headers {
                    for set in param_sets {
                        unit.extend_from_slice(&[0, 0, 0, 1]);
                        unit.extend_from_slice(set);
                    }
                }
                length_prefixed_to_annex_b(raw, *length_size, &mut unit)
                    .ok_or_else(|| "broken HEVC sample".to_owned())?;
                Ok(unit)
            }
            CodecParams::Av1 { config_obus, .. } => {
                if prepend_headers && !config_obus.is_empty() && !av1_has_sequence_header(raw) {
                    let mut unit = Vec::with_capacity(config_obus.len() + raw.len());
                    unit.extend_from_slice(config_obus);
                    unit.extend_from_slice(raw);
                    Ok(unit)
                } else {
                    Ok(raw.to_vec())
                }
            }
            CodecParams::Raw => Ok(raw.to_vec()),
        }
    }

    pub(crate) fn vod_sample(&self, index: usize) -> Result<Vec<u8>, String> {
        let is_sync = self.samples.get(index).is_some_and(|sample| sample.is_sync);
        self.sample_data(index, index == 0 || is_sync)
    }

    /// Decode index of the nearest sync sample whose PTS is `<= target_100ns` (or the earliest sync sample / `0`).
    pub(crate) fn keyframe_before(&self, target_100ns: i64) -> usize {
        let mut candidate = None;
        for sample in &self.samples {
            if !sample.is_sync {
                continue;
            }
            if sample.pts_100ns <= target_100ns || candidate.is_none() {
                candidate = Some(sample.index);
            }
        }
        candidate.unwrap_or(0)
    }
}

/// True when `bytes` begins with the EBML header element ID (`0x1A 0x45 0xDF 0xA3`), used by WebM and MKV.
pub(crate) fn is_ebml(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0x1A, 0x45, 0xDF, 0xA3])
}

/// Checks whether an AV1 OBU temporal unit already contains a Sequence Header OBU (type 1).
fn av1_has_sequence_header(data: &[u8]) -> bool {
    let mut at = 0usize;
    while at < data.len() {
        let header = data[at];
        at += 1;
        if header & 0x80 != 0 {
            // Forbidden bit set: not a valid OBU header.
            return false;
        }
        let obu_type = (header >> 3) & 0x0F;
        let has_extension = header & 0x04 != 0;
        let has_size = header & 0x02 != 0;
        if has_extension {
            if at >= data.len() {
                return false;
            }
            at += 1;
        }
        if obu_type == 1 {
            return true;
        }
        if !has_size {
            // Unsized OBU extends to the end of the temporal unit.
            return false;
        }
        let Some((size, used)) = read_leb128(&data[at..]) else {
            return false;
        };
        at = match at.checked_add(used).and_then(|v| v.checked_add(size)) {
            Some(next) if next <= data.len() => next,
            _ => return false,
        };
    }
    false
}

fn read_leb128(data: &[u8]) -> Option<(usize, usize)> {
    let mut value = 0u64;
    for (i, &byte) in data.iter().take(8).enumerate() {
        value |= u64::from(byte & 0x7F) << (i * 7);
        if byte & 0x80 == 0 {
            return Some((usize::try_from(value).ok()?, i + 1));
        }
    }
    None
}

fn length_prefixed_to_annex_b(sample: &[u8], length_size: usize, out: &mut Vec<u8>) -> Option<()> {
    if !(1..=4).contains(&length_size) {
        return None;
    }
    let mut at = 0;
    while at < sample.len() {
        let len = sample
            .get(at..at + length_size)?
            .iter()
            .fold(0usize, |acc, byte| (acc << 8) | usize::from(*byte));
        at += length_size;
        out.extend_from_slice(&[0, 0, 0, 1]);
        out.extend_from_slice(sample.get(at..at + len)?);
        at += len;
    }
    Some(())
}

fn parse_avcc(payload: &[u8]) -> Option<CodecParams> {
    let length_size = usize::from(*payload.get(4)? & 3) + 1;
    let mut at = 6;
    let read_sets = |count: usize, at: &mut usize| -> Option<Vec<Vec<u8>>> {
        let mut out = Vec::with_capacity(count);
        for _ in 0..count {
            let len = usize::from(u16::from_be_bytes(
                payload.get(*at..*at + 2)?.try_into().ok()?,
            ));
            out.push(payload.get(*at + 2..*at + 2 + len)?.to_vec());
            *at += 2 + len;
        }
        Some(out)
    };
    let sps = read_sets(usize::from(*payload.get(5)? & 31), &mut at)?;
    let pps_count = usize::from(*payload.get(at)?);
    at += 1;
    let pps = read_sets(pps_count, &mut at)?;
    Some(CodecParams::H264 {
        sps,
        pps,
        length_size,
    })
}

fn parse_hvcc(payload: &[u8]) -> Option<CodecParams> {
    // ISO/IEC 14496-15 HEVCDecoderConfigurationRecord: 22-byte header, then numOfArrays at byte 22.
    if payload.len() < 23 {
        return None;
    }
    let length_size = usize::from(payload[21] & 3) + 1;
    let num_arrays = usize::from(payload[22]);
    let mut at = 23usize;
    let mut param_sets = Vec::new();
    for _ in 0..num_arrays {
        let _nal_type = *payload.get(at)? & 0x3F;
        let num_nalus = usize::from(u16::from_be_bytes(
            payload.get(at + 1..at + 3)?.try_into().ok()?,
        ));
        at += 3;
        for _ in 0..num_nalus {
            let len = usize::from(u16::from_be_bytes(
                payload.get(at..at + 2)?.try_into().ok()?,
            ));
            at += 2;
            param_sets.push(payload.get(at..at + len)?.to_vec());
            at += len;
        }
    }
    Some(CodecParams::Hevc {
        param_sets,
        length_size,
    })
}

fn parse_av1c(payload: &[u8]) -> CodecParams {
    // ISO/IEC AV1-ISOBMFF `AV1CodecConfigurationRecord`: 4-byte fixed header followed by optional `configOBUs`.
    let config_obus = payload.get(4..).unwrap_or_default().to_vec();
    CodecParams::Av1 {
        av1c: payload.to_vec(),
        config_obus,
    }
}

// ---- MP4 / MOV demuxer ----

fn parse_mp4_track<'a>(file: &'a [u8], file_len: usize) -> Result<VideoTrack<'a>, ContainerError> {
    let moov = child(file, b"moov")
        .ok_or_else(|| ContainerError::Malformed("MP4 parse error: no moov box".to_owned()))?;
    let mut unsupported_codec: Option<String> = None;
    let mut selected = None;

    for trak in boxes(moov).into_iter().filter(|b| &b.kind == b"trak") {
        let Some(mdia) = child(trak.payload, b"mdia") else {
            continue;
        };
        let Some(hdlr) = child(mdia, b"hdlr") else {
            continue;
        };
        if hdlr.get(8..12) != Some(b"vide") {
            continue;
        }
        let transform = child(trak.payload, b"tkhd")
            .map(VideoTransform::from_tkhd)
            .unwrap_or_default();
        let Some(mdhd) = child(mdia, b"mdhd") else {
            continue;
        };
        let Some(stbl) = path(mdia, &[b"minf", b"stbl"]) else {
            continue;
        };
        let Some(stsd) = child(stbl, b"stsd") else {
            continue;
        };
        let Some(stsd_entries) = stsd.get(8..) else {
            continue;
        };
        for entry in boxes(stsd_entries) {
            let entry_dims = entry.payload.get(24..28).and_then(|bytes| {
                let w = u32::from(u16::from_be_bytes([bytes[0], bytes[1]]));
                let h = u32::from(u16::from_be_bytes([bytes[2], bytes[3]]));
                (w > 0 && h > 0).then_some((w, h))
            });
            let children = entry.payload.get(78..).unwrap_or_default();
            match &entry.kind {
                b"avc1" | b"avc3" => {
                    if let Some(avcc_payload) = child(children, b"avcC")
                        && let Some(params) = parse_avcc(avcc_payload)
                    {
                        let sps_dims = match &params {
                            CodecParams::H264 { sps, .. } => sps
                                .first()
                                .and_then(|s| dc_clips::sps::parse(s))
                                .map(|info| (info.width, info.height)),
                            _ => None,
                        };
                        selected = Some((
                            mdhd,
                            stbl,
                            VideoCodec::H264,
                            params,
                            sps_dims.or(entry_dims),
                            transform,
                        ));
                        break;
                    }
                }
                b"av01" => {
                    let params = child(children, b"av1C").map(parse_av1c).unwrap_or_else(|| {
                        CodecParams::Av1 {
                            av1c: Vec::new(),
                            config_obus: Vec::new(),
                        }
                    });
                    selected = Some((mdhd, stbl, VideoCodec::Av1, params, entry_dims, transform));
                    break;
                }
                b"vp09" => {
                    selected = Some((
                        mdhd,
                        stbl,
                        VideoCodec::Vp9,
                        CodecParams::Raw,
                        entry_dims,
                        transform,
                    ));
                    break;
                }
                b"vp08" => {
                    selected = Some((
                        mdhd,
                        stbl,
                        VideoCodec::Vp8,
                        CodecParams::Raw,
                        entry_dims,
                        transform,
                    ));
                    break;
                }
                b"hvc1" | b"hev1" => {
                    if let Some(hvcc_payload) = child(children, b"hvcC")
                        && let Some(params) = parse_hvcc(hvcc_payload)
                    {
                        selected =
                            Some((mdhd, stbl, VideoCodec::Hevc, params, entry_dims, transform));
                        break;
                    }
                    selected = Some((
                        mdhd,
                        stbl,
                        VideoCodec::Hevc,
                        CodecParams::Raw,
                        entry_dims,
                        transform,
                    ));
                    break;
                }
                other => {
                    if unsupported_codec.is_none() {
                        unsupported_codec = Some(String::from_utf8_lossy(other).into_owned());
                    }
                }
            }
        }
        if selected.is_some() {
            break;
        }
    }

    let Some((mdhd, stbl, codec, params, dimensions, transform)) = selected else {
        return match unsupported_codec {
            Some(codec) => Err(ContainerError::UnsupportedCodec {
                container: ContainerFormat::Mp4,
                codec,
            }),
            None => Err(ContainerError::NoVideoTrack(ContainerFormat::Mp4)),
        };
    };

    let located = mp4_samples(stbl, file_len).ok_or_else(|| {
        ContainerError::Malformed("MP4 parse error: unreadable sample table".to_owned())
    })?;
    if located.is_empty() {
        return Err(ContainerError::Malformed(
            "MP4 parse error: empty video track".to_owned(),
        ));
    }
    let sync = parse_stss(child(stbl, b"stss"), located.len());
    let scale = mp4_timescale(mdhd)
        .filter(|&s| s > 0)
        .ok_or_else(|| ContainerError::Malformed("timing error: invalid timescale".to_owned()))?;
    let stts = child(stbl, b"stts")
        .ok_or_else(|| ContainerError::Malformed("timing error: missing stts".to_owned()))?;
    let ctts = child(stbl, b"ctts");
    let (samples, total_100ns, reorder_depth) = mp4_vod_timing(stts, ctts, scale, &sync)
        .ok_or_else(|| {
            ContainerError::Malformed("timing error: unreadable stts/ctts".to_owned())
        })?;

    Ok(VideoTrack {
        file,
        container: ContainerFormat::Mp4,
        codec,
        dimensions,
        transform,
        params,
        located,
        samples,
        total_100ns,
        reorder_depth,
    })
}

fn mp4_timescale(mdhd: &[u8]) -> Option<u32> {
    let offset = match mdhd.first()? {
        0 => 12,
        1 => 20,
        _ => return None,
    };
    be32(mdhd.get(offset..)?)
}

fn mp4_samples(stbl: &[u8], file_len: usize) -> Option<Vec<(usize, usize)>> {
    let stsz = child(stbl, b"stsz")?;
    let fixed = be32(stsz.get(4..)?)? as usize;
    let count = be32(stsz.get(8..)?)? as usize;
    if count > file_len || count > 200_000 {
        return None;
    }
    let sizes: Vec<usize> = (0..count)
        .map(|index| {
            if fixed != 0 {
                Some(fixed)
            } else {
                be32(stsz.get(12 + index * 4..)?).map(|size| size as usize)
            }
        })
        .collect::<Option<_>>()?;
    let offsets: Vec<usize> = if let Some(stco) = child(stbl, b"stco") {
        let n = be32(stco.get(4..)?)? as usize;
        (0..n)
            .map(|i| be32(stco.get(8 + i * 4..)?).map(|v| v as usize))
            .collect::<Option<_>>()?
    } else {
        let co64 = child(stbl, b"co64")?;
        let n = be32(co64.get(4..)?)? as usize;
        (0..n)
            .map(|i| be64(co64.get(8 + i * 8..)?).map(|v| v as usize))
            .collect::<Option<_>>()?
    };
    let stsc = child(stbl, b"stsc")?;
    let runs = be32(stsc.get(4..)?)? as usize;
    let table: Vec<(usize, usize)> = (0..runs)
        .map(|i| {
            let first = be32(stsc.get(8 + i * 12..)?)? as usize;
            let per = be32(stsc.get(12 + i * 12..)?)? as usize;
            Some((first, per))
        })
        .collect::<Option<_>>()?;
    let mut out = Vec::with_capacity(sizes.len());
    let mut sample = 0;
    for (chunk, offset) in offsets.iter().enumerate() {
        let per = table
            .iter()
            .rev()
            .find(|(first, _)| *first <= chunk + 1)
            .map(|(_, per)| *per)?;
        let mut at = *offset;
        for _ in 0..per {
            let Some(size) = sizes.get(sample) else {
                return Some(out);
            };
            out.push((at, *size));
            at = at.checked_add(*size)?;
            sample += 1;
        }
    }
    Some(out)
}

fn parse_stss(stss: Option<&[u8]>, count: usize) -> Vec<bool> {
    let Some(stss) = stss else {
        return vec![true; count];
    };
    let Some(entries) = stss.get(4..8).and_then(be32).map(|n| n as usize) else {
        return vec![true; count];
    };
    let mut sync = vec![false; count];
    let available = stss.len().saturating_sub(8) / 4;
    for index in 0..entries.min(available) {
        if let Some(num) = be32(stss.get(8 + index * 4..).unwrap_or(&[]))
            && let Some(slot) = (num as usize).checked_sub(1).and_then(|i| sync.get_mut(i))
        {
            *slot = true;
        }
    }
    if !sync.iter().any(|&flag| flag) && !sync.is_empty() {
        sync[0] = true;
    }
    sync
}

fn mp4_vod_timing(
    stts: &[u8],
    ctts: Option<&[u8]>,
    scale: u32,
    sync: &[bool],
) -> Option<(Vec<VodSample>, i64, usize)> {
    let count = sync.len();
    if count == 0 || scale == 0 {
        return None;
    }
    let mut pts_list = Vec::with_capacity(count);
    let mut delta_list = Vec::with_capacity(count);
    let mut timestamp = 0i64;
    for index in 0..be32(stts.get(4..)?)? as usize {
        let row = stts.get(8 + index * 8..)?;
        let samples = be32(row)? as usize;
        let delta = be32(row.get(4..)?)?.max(1);
        if samples > count - pts_list.len() {
            return None;
        }
        for _ in 0..samples {
            pts_list.push(timestamp);
            delta_list.push(delta);
            timestamp = timestamp.checked_add(i64::from(delta))?;
        }
    }
    if pts_list.len() != count {
        return None;
    }
    if let Some(ctts) = ctts {
        let version = *ctts.first()?;
        if version > 1 {
            return None;
        }
        let mut at = 0usize;
        for index in 0..be32(ctts.get(4..)?)? as usize {
            let row = ctts.get(8 + index * 8..)?;
            let samples = be32(row)? as usize;
            let value = be32(row.get(4..)?)?;
            // FFmpeg/QuickTime encoders often write negative composition offsets in version 0 ctts
            // boxes as two's-complement 32-bit integers even though ISO BMFF only standardized signed
            // offsets in version 1.
            let _ = version;
            let offset = i64::from(value as i32);
            let end = at.checked_add(samples)?.min(count);
            for pts in pts_list.get_mut(at..end)? {
                *pts = pts.checked_add(offset)?;
            }
            at = end;
            if at >= count {
                break;
            }
        }
    }
    let min_pts = pts_list.iter().copied().min().unwrap_or(0);
    let to_100ns = |ticks: i128| -> i64 {
        ((ticks * 10_000_000) / i128::from(scale)).clamp(i128::from(i64::MIN), i128::from(i64::MAX))
            as i64
    };
    let mut samples_out = Vec::with_capacity(count);
    let mut max_end_100ns = 0i64;
    for index in 0..count {
        let pts_100ns = to_100ns(i128::from(pts_list[index]) - i128::from(min_pts));
        let duration_100ns = to_100ns(i128::from(delta_list[index])).max(1);
        max_end_100ns = max_end_100ns.max(pts_100ns.saturating_add(duration_100ns));
        samples_out.push(VodSample {
            index,
            pts_100ns,
            duration_100ns,
            is_sync: sync[index],
        });
    }
    let reorder_depth = compute_reorder_depth(&samples_out);
    Some((samples_out, max_end_100ns.max(1), reorder_depth))
}

fn compute_reorder_depth(samples: &[VodSample]) -> usize {
    let mut display_order: Vec<usize> = (0..samples.len()).collect();
    display_order.sort_by_key(|&idx| (samples[idx].pts_100ns, idx));
    let mut reorder_depth = 0usize;
    for (display_idx, &decode_idx) in display_order.iter().enumerate() {
        if display_idx != decode_idx {
            reorder_depth = reorder_depth.max(display_idx.abs_diff(decode_idx));
        }
    }
    reorder_depth.min(16)
}

// ---- WebM / Matroska (EBML) demuxer ----

const ID_EBML: u32 = 0x1A45_DFA3;
const ID_DOC_TYPE: u32 = 0x4282;
const ID_SEGMENT: u32 = 0x1853_8067;
const ID_INFO: u32 = 0x1549_A966;
const ID_TIMESTAMP_SCALE: u32 = 0x002A_D7B1;
const ID_DURATION: u32 = 0x4489;
const ID_TRACKS: u32 = 0x1654_AE6B;
const ID_TRACK_ENTRY: u32 = 0xAE;
const ID_TRACK_NUMBER: u32 = 0xD7;
const ID_TRACK_TYPE: u32 = 0x83;
const ID_DEFAULT_DURATION: u32 = 0x0023_E383;
const ID_CODEC_ID: u32 = 0x86;
const ID_CODEC_PRIVATE: u32 = 0x63A2;
const ID_VIDEO: u32 = 0xE0;
const ID_PIXEL_WIDTH: u32 = 0xB0;
const ID_PIXEL_HEIGHT: u32 = 0xBA;
const ID_AUDIO: u32 = 0xE1;
const ID_SAMPLING_FREQ: u32 = 0xB5;
const ID_CHANNELS: u32 = 0x9F;
const ID_CLUSTER: u32 = 0x1F43_B675;
const ID_CLUSTER_TIMESTAMP: u32 = 0xE7;
const ID_SIMPLE_BLOCK: u32 = 0xA3;
const ID_BLOCK_GROUP: u32 = 0xA0;
const ID_BLOCK: u32 = 0xA1;
const ID_BLOCK_DURATION: u32 = 0x9B;
const ID_REFERENCE_BLOCK: u32 = 0xFB;

/// Reads an EBML element ID (preserving the leading length marker bit).
fn read_ebml_id(data: &[u8]) -> Option<(u32, usize)> {
    let first = *data.first()?;
    let len = first.leading_zeros() as usize + 1;
    if len == 0 || len > 4 || data.len() < len {
        return None;
    }
    let mut id = 0u32;
    for &b in &data[..len] {
        id = (id << 8) | u32::from(b);
    }
    Some((id, len))
}

/// Reads an EBML VINT data size (stripping the leading marker bit). Returns `None` for the size when unknown/indefinite.
fn read_ebml_size(data: &[u8]) -> Option<(Option<usize>, usize)> {
    let first = *data.first()?;
    let len = first.leading_zeros() as usize + 1;
    if len == 0 || len > 8 || data.len() < len {
        return None;
    }
    let mask = if len == 8 { 0 } else { (1u8 << (8 - len)) - 1 };
    let mut val = u64::from(first & mask);
    let mut all_ones = (first & mask) == mask;
    for &b in &data[1..len] {
        val = (val << 8) | u64::from(b);
        if b != 0xFF {
            all_ones = false;
        }
    }
    if all_ones {
        Some((None, len))
    } else {
        Some((Some(usize::try_from(val).ok()?), len))
    }
}

/// Reads a plain EBML VINT integer (used for track numbers and lacing deltas).
fn read_vint(data: &[u8]) -> Option<(u64, usize)> {
    let first = *data.first()?;
    let len = first.leading_zeros() as usize + 1;
    if len == 0 || len > 8 || data.len() < len {
        return None;
    }
    let mask = if len == 8 { 0 } else { (1u8 << (8 - len)) - 1 };
    let mut val = u64::from(first & mask);
    for &b in &data[1..len] {
        val = (val << 8) | u64::from(b);
    }
    Some((val, len))
}

fn read_uint(data: &[u8]) -> Option<u64> {
    if data.is_empty() || data.len() > 8 {
        return None;
    }
    let mut v = 0u64;
    for &b in data {
        v = (v << 8) | u64::from(b);
    }
    Some(v)
}

fn read_float(data: &[u8]) -> Option<f64> {
    match data.len() {
        4 => Some(f64::from(f32::from_be_bytes(data.try_into().ok()?))),
        8 => Some(f64::from_be_bytes(data.try_into().ok()?)),
        _ => None,
    }
}

struct EbmlElement<'a> {
    id: u32,
    /// Offset of `payload` inside the root file buffer.
    payload_offset: usize,
    payload: &'a [u8],
}

/// Iterates EBML child elements inside `slice` (which starts at `base_offset` in the root file).
fn iter_ebml<'a>(slice: &'a [u8], base_offset: usize) -> Vec<EbmlElement<'a>> {
    let mut out = Vec::new();
    let mut at = 0usize;
    while at < slice.len() {
        let Some((id, id_len)) = read_ebml_id(&slice[at..]) else {
            break;
        };
        let Some((size_opt, sz_len)) = read_ebml_size(&slice[at + id_len..]) else {
            break;
        };
        let payload_start = at + id_len + sz_len;
        let payload_end = match size_opt {
            Some(sz) => match payload_start.checked_add(sz) {
                Some(end) if end <= slice.len() => end,
                _ => slice.len(),
            },
            None => {
                // Unknown-size master element (Segment or Cluster): extends to the next sibling of the same or
                // higher level, or end of parent.
                if id == ID_CLUSTER {
                    find_next_cluster_or_top(slice, payload_start)
                } else {
                    slice.len()
                }
            }
        };
        out.push(EbmlElement {
            id,
            payload_offset: base_offset + payload_start,
            payload: &slice[payload_start..payload_end],
        });
        if payload_end <= at {
            break;
        }
        at = payload_end;
    }
    out
}

/// Scans forward from `start` for the next top-level Segment child (Cluster/Cues/Tracks/Info/Tags/SeekHead).
fn find_next_cluster_or_top(slice: &[u8], start: usize) -> usize {
    let mut at = start;
    while at < slice.len() {
        let Some((id, id_len)) = read_ebml_id(&slice[at..]) else {
            return slice.len();
        };
        if matches!(
            id,
            ID_CLUSTER
                | ID_INFO
                | ID_TRACKS
                | 0x1C53_BB6B
                | 0x1254_C367
                | 0x114D_9B74
                | 0x1043_A770
        ) {
            return at;
        }
        let Some((Some(sz), sz_len)) = read_ebml_size(&slice[at + id_len..]) else {
            return slice.len();
        };
        match at.checked_add(id_len + sz_len + sz) {
            Some(next) if next > at && next <= slice.len() => at = next,
            _ => return slice.len(),
        }
    }
    slice.len()
}

struct EbmlVideoTrackInfo {
    track_number: u64,
    codec_id: String,
    codec_private: Vec<u8>,
    default_duration_ns: Option<u64>,
    width: Option<u32>,
    height: Option<u32>,
}

struct EbmlAudioTrackInfo {
    codec_id: String,
    channels: Option<u32>,
    sample_rate: Option<u32>,
}

struct EbmlParsed<'a> {
    container: ContainerFormat,
    timestamp_scale_ns: u64,
    duration_ticks: Option<f64>,
    video: Option<EbmlVideoTrackInfo>,
    audio: Option<EbmlAudioTrackInfo>,
    segment_payload: &'a [u8],
    segment_offset: usize,
}

fn parse_ebml_headers<'a>(file: &'a [u8]) -> Result<EbmlParsed<'a>, ContainerError> {
    let top = iter_ebml(file, 0);
    let mut container = ContainerFormat::Mkv;
    if let Some(ebml) = top.iter().find(|e| e.id == ID_EBML) {
        for el in iter_ebml(ebml.payload, ebml.payload_offset) {
            if el.id == ID_DOC_TYPE {
                let doc = String::from_utf8_lossy(el.payload);
                if doc.trim_end_matches('\0').eq_ignore_ascii_case("webm") {
                    container = ContainerFormat::WebM;
                }
            }
        }
    }
    let segment = top
        .iter()
        .find(|e| e.id == ID_SEGMENT)
        .ok_or_else(|| ContainerError::Malformed("WebM/MKV parse error: no Segment".to_owned()))?;

    let mut timestamp_scale_ns = 1_000_000u64;
    let mut duration_ticks = None;
    let mut video: Option<EbmlVideoTrackInfo> = None;
    let mut audio: Option<EbmlAudioTrackInfo> = None;

    for el in iter_ebml(segment.payload, segment.payload_offset) {
        match el.id {
            ID_INFO => {
                for item in iter_ebml(el.payload, el.payload_offset) {
                    match item.id {
                        ID_TIMESTAMP_SCALE => {
                            if let Some(scale) = read_uint(item.payload).filter(|&s| s > 0) {
                                timestamp_scale_ns = scale;
                            }
                        }
                        ID_DURATION => {
                            duration_ticks = read_float(item.payload);
                        }
                        _ => {}
                    }
                }
            }
            ID_TRACKS => {
                for entry in iter_ebml(el.payload, el.payload_offset) {
                    if entry.id != ID_TRACK_ENTRY {
                        continue;
                    }
                    let mut track_number = 0u64;
                    let mut track_type = 0u64;
                    let mut codec_id = String::new();
                    let mut codec_private = Vec::new();
                    let mut default_duration_ns = None;
                    let mut width = None;
                    let mut height = None;
                    let mut channels = None;
                    let mut sample_rate = None;

                    for field in iter_ebml(entry.payload, entry.payload_offset) {
                        match field.id {
                            ID_TRACK_NUMBER => {
                                track_number = read_uint(field.payload).unwrap_or(0);
                            }
                            ID_TRACK_TYPE => {
                                track_type = read_uint(field.payload).unwrap_or(0);
                            }
                            ID_DEFAULT_DURATION => {
                                default_duration_ns = read_uint(field.payload).filter(|&d| d > 0);
                            }
                            ID_CODEC_ID => {
                                codec_id = String::from_utf8_lossy(field.payload)
                                    .trim_end_matches('\0')
                                    .to_owned();
                            }
                            ID_CODEC_PRIVATE => {
                                codec_private = field.payload.to_vec();
                            }
                            ID_VIDEO => {
                                for vf in iter_ebml(field.payload, field.payload_offset) {
                                    match vf.id {
                                        ID_PIXEL_WIDTH => {
                                            width = read_uint(vf.payload)
                                                .and_then(|v| u32::try_from(v).ok())
                                                .filter(|&v| v > 0);
                                        }
                                        ID_PIXEL_HEIGHT => {
                                            height = read_uint(vf.payload)
                                                .and_then(|v| u32::try_from(v).ok())
                                                .filter(|&v| v > 0);
                                        }
                                        _ => {}
                                    }
                                }
                            }
                            ID_AUDIO => {
                                for af in iter_ebml(field.payload, field.payload_offset) {
                                    match af.id {
                                        ID_CHANNELS => {
                                            channels = read_uint(af.payload)
                                                .and_then(|v| u32::try_from(v).ok())
                                                .filter(|&v| v > 0);
                                        }
                                        ID_SAMPLING_FREQ => {
                                            sample_rate = read_float(af.payload)
                                                .filter(|v| *v > 0.0 && v.is_finite())
                                                .map(|v| v.round() as u32);
                                        }
                                        _ => {}
                                    }
                                }
                            }
                            _ => {}
                        }
                    }

                    if track_type == 1 && video.is_none() && track_number > 0 {
                        video = Some(EbmlVideoTrackInfo {
                            track_number,
                            codec_id,
                            codec_private,
                            default_duration_ns,
                            width,
                            height,
                        });
                    } else if track_type == 2 && audio.is_none() {
                        audio = Some(EbmlAudioTrackInfo {
                            codec_id,
                            channels,
                            sample_rate,
                        });
                    }
                }
            }
            _ => {}
        }
    }

    Ok(EbmlParsed {
        container,
        timestamp_scale_ns,
        duration_ticks,
        video,
        audio,
        segment_payload: segment.payload,
        segment_offset: segment.payload_offset,
    })
}

fn parse_ebml_track<'a>(file: &'a [u8]) -> Result<VideoTrack<'a>, ContainerError> {
    let parsed = parse_ebml_headers(file)?;
    let Some(vtrack) = parsed.video else {
        return Err(ContainerError::NoVideoTrack(parsed.container));
    };
    let (codec, params) = match vtrack.codec_id.as_str() {
        "V_AV1" => (VideoCodec::Av1, parse_av1c(&vtrack.codec_private)),
        "V_VP9" => (VideoCodec::Vp9, CodecParams::Raw),
        "V_VP8" => (VideoCodec::Vp8, CodecParams::Raw),
        "V_MPEG4/ISO/AVC" => {
            let params = parse_avcc(&vtrack.codec_private).ok_or_else(|| {
                ContainerError::Malformed("MKV parse error: invalid AVC CodecPrivate".to_owned())
            })?;
            (VideoCodec::H264, params)
        }
        "V_MPEGH/ISO/HEVC" => {
            let params = parse_hvcc(&vtrack.codec_private).unwrap_or(CodecParams::Raw);
            (VideoCodec::Hevc, params)
        }
        other => {
            return Err(ContainerError::UnsupportedCodec {
                container: parsed.container,
                codec: other.to_owned(),
            });
        }
    };

    let dimensions = vtrack.width.zip(vtrack.height);
    let scale_ns = i128::from(parsed.timestamp_scale_ns);
    let default_dur_100ns = vtrack
        .default_duration_ns
        .map(|ns| ((ns as i128) / 100).max(1) as i64);

    struct RawBlock {
        offset: usize,
        len: usize,
        pts_100ns: i64,
        explicit_dur_100ns: Option<i64>,
        is_sync: bool,
    }

    let mut raw_blocks: Vec<RawBlock> = Vec::new();
    for el in iter_ebml(parsed.segment_payload, parsed.segment_offset) {
        if el.id != ID_CLUSTER {
            continue;
        }
        let mut cluster_ts: i128 = 0;
        for child_el in iter_ebml(el.payload, el.payload_offset) {
            match child_el.id {
                ID_CLUSTER_TIMESTAMP => {
                    cluster_ts = i128::from(read_uint(child_el.payload).unwrap_or(0));
                }
                ID_SIMPLE_BLOCK => {
                    if let Some(block) =
                        parse_block_frames(child_el.payload, child_el.payload_offset)
                        && block.track_num == vtrack.track_number
                    {
                        let pts_100ns =
                            ((cluster_ts + i128::from(block.rel_ts)) * scale_ns / 100) as i64;
                        let is_key = block.flags & 0x80 != 0;
                        for (i, (offset, len)) in block.frames.into_iter().enumerate() {
                            raw_blocks.push(RawBlock {
                                offset,
                                len,
                                pts_100ns,
                                explicit_dur_100ns: None,
                                is_sync: is_key && i == 0,
                            });
                        }
                    }
                }
                ID_BLOCK_GROUP => {
                    let mut block_info = None;
                    let mut block_dur: Option<i64> = None;
                    let mut has_ref = false;
                    for bg in iter_ebml(child_el.payload, child_el.payload_offset) {
                        match bg.id {
                            ID_BLOCK => {
                                block_info = parse_block_frames(bg.payload, bg.payload_offset);
                            }
                            ID_BLOCK_DURATION => {
                                if let Some(d) = read_uint(bg.payload) {
                                    block_dur =
                                        Some(((i128::from(d) * scale_ns) / 100).max(1) as i64);
                                }
                            }
                            ID_REFERENCE_BLOCK => {
                                has_ref = true;
                            }
                            _ => {}
                        }
                    }
                    if let Some(block) = block_info
                        && block.track_num == vtrack.track_number
                    {
                        let pts_100ns =
                            ((cluster_ts + i128::from(block.rel_ts)) * scale_ns / 100) as i64;
                        let is_key = !has_ref;
                        for (i, (offset, len)) in block.frames.into_iter().enumerate() {
                            raw_blocks.push(RawBlock {
                                offset,
                                len,
                                pts_100ns,
                                explicit_dur_100ns: block_dur,
                                is_sync: is_key && i == 0,
                            });
                        }
                    }
                }
                _ => {}
            }
            if raw_blocks.len() > 200_000 {
                break;
            }
        }
    }

    if raw_blocks.is_empty() {
        return Err(ContainerError::Malformed(format!(
            "{} parse error: empty video track",
            parsed.container.label()
        )));
    }

    if !raw_blocks.iter().any(|b| b.is_sync) {
        raw_blocks[0].is_sync = true;
    }

    let min_pts = raw_blocks.iter().map(|b| b.pts_100ns).min().unwrap_or(0);
    // Compute fallback frame durations from adjacent presentation-order timestamps.
    let mut order: Vec<usize> = (0..raw_blocks.len()).collect();
    order.sort_by_key(|&i| (raw_blocks[i].pts_100ns, i));
    let mut inferred_dur = vec![default_dur_100ns.unwrap_or(333_333); raw_blocks.len()];
    for pos in 0..order.len() {
        let idx = order[pos];
        if let Some(explicit) = raw_blocks[idx].explicit_dur_100ns {
            inferred_dur[idx] = explicit.max(1);
        } else if let Some(&next_idx) = order.get(pos + 1) {
            let gap = raw_blocks[next_idx].pts_100ns - raw_blocks[idx].pts_100ns;
            if gap > 0 {
                inferred_dur[idx] = gap;
            }
        }
    }

    let mut located = Vec::with_capacity(raw_blocks.len());
    let mut samples = Vec::with_capacity(raw_blocks.len());
    let mut max_end_100ns = 0i64;
    for (index, block) in raw_blocks.iter().enumerate() {
        located.push((block.offset, block.len));
        let pts_100ns = block.pts_100ns.saturating_sub(min_pts);
        let duration_100ns = inferred_dur[index].max(1);
        max_end_100ns = max_end_100ns.max(pts_100ns.saturating_add(duration_100ns));
        samples.push(VodSample {
            index,
            pts_100ns,
            duration_100ns,
            is_sync: block.is_sync,
        });
    }
    if let Some(dur_ticks) = parsed.duration_ticks.filter(|d| *d > 0.0 && d.is_finite()) {
        let header_100ns = (dur_ticks * (parsed.timestamp_scale_ns as f64) / 100.0).round() as i64;
        max_end_100ns = max_end_100ns.max(header_100ns);
    }
    let reorder_depth = compute_reorder_depth(&samples);

    Ok(VideoTrack {
        file,
        container: parsed.container,
        codec,
        dimensions,
        transform: VideoTransform::default(),
        params,
        located,
        samples,
        total_100ns: max_end_100ns.max(1),
        reorder_depth,
    })
}

struct ParsedBlock {
    track_num: u64,
    rel_ts: i16,
    flags: u8,
    frames: Vec<(usize, usize)>,
}

/// Parses a Matroska Block / SimpleBlock payload into track, timestamp, flags, and frame spans.
fn parse_block_frames(payload: &[u8], payload_offset: usize) -> Option<ParsedBlock> {
    let (track_num, vint_len) = read_vint(payload)?;
    let header_end = vint_len + 3;
    if payload.len() <= header_end {
        return None;
    }
    let rel_ts = i16::from_be_bytes([payload[vint_len], payload[vint_len + 1]]);
    let flags = payload[vint_len + 2];
    let lacing = (flags >> 1) & 0x03;
    let body = &payload[header_end..];
    let body_offset = payload_offset + header_end;

    let frames = match lacing {
        0 => vec![(body_offset, body.len())],
        1 => {
            // Xiph lacing
            let count = usize::from(*body.first()?) + 1;
            let mut at = 1usize;
            let mut sizes = Vec::with_capacity(count);
            let mut sum = 0usize;
            for _ in 0..count - 1 {
                let mut sz = 0usize;
                loop {
                    let b = *body.get(at)?;
                    at += 1;
                    sz = sz.checked_add(usize::from(b))?;
                    if b < 255 {
                        break;
                    }
                }
                sizes.push(sz);
                sum = sum.checked_add(sz)?;
            }
            let last = body.len().checked_sub(at)?.checked_sub(sum)?;
            sizes.push(last);
            let mut out = Vec::with_capacity(count);
            let mut off = body_offset + at;
            for sz in sizes {
                out.push((off, sz));
                off += sz;
            }
            out
        }
        2 => {
            // Fixed-size lacing
            let count = usize::from(*body.first()?) + 1;
            let data_len = body.len().checked_sub(1)?;
            if !data_len.is_multiple_of(count) {
                return None;
            }
            let each = data_len / count;
            (0..count)
                .map(|i| (body_offset + 1 + i * each, each))
                .collect()
        }
        3 => {
            // EBML lacing
            let count = usize::from(*body.first()?) + 1;
            let mut at = 1usize;
            let (first_sz, used) = read_vint(body.get(at..)?)?;
            at += used;
            let mut prev = i64::try_from(first_sz).ok()?;
            let mut sizes = Vec::with_capacity(count);
            sizes.push(usize::try_from(prev).ok()?);
            let mut sum = sizes[0];
            for _ in 1..count - 1 {
                let (raw, used) = read_vint(body.get(at..)?)?;
                at += used;
                let bias = (1i64 << (7 * used - 1)) - 1;
                prev = prev.checked_add(i64::try_from(raw).ok()? - bias)?;
                let sz = usize::try_from(prev).ok()?;
                sizes.push(sz);
                sum = sum.checked_add(sz)?;
            }
            let last = body.len().checked_sub(at)?.checked_sub(sum)?;
            sizes.push(last);
            let mut out = Vec::with_capacity(count);
            let mut off = body_offset + at;
            for sz in sizes {
                out.push((off, sz));
                off += sz;
            }
            out
        }
        _ => return None,
    };
    Some(ParsedBlock {
        track_num,
        rel_ts,
        flags,
        frames,
    })
}

/// Reads `CodecInfo` for WebM/MKV files so "Stats for Nerds" shows container, codec, and resolution.
pub(crate) fn read_ebml_info(file: &[u8]) -> CodecInfo {
    let Ok(parsed) = parse_ebml_headers(file) else {
        return CodecInfo::default();
    };
    let (video_codec, video_desc, width, height, frame_rate) = match &parsed.video {
        Some(v) => {
            let (short, desc) = match v.codec_id.as_str() {
                "V_AV1" => ("av01".to_owned(), "AV1".to_owned()),
                "V_VP9" => ("vp09".to_owned(), "VP9".to_owned()),
                "V_VP8" => ("vp08".to_owned(), "VP8".to_owned()),
                "V_MPEG4/ISO/AVC" => ("avc1".to_owned(), "H.264/AVC".to_owned()),
                "V_MPEGH/ISO/HEVC" => ("hvc1".to_owned(), "H.265/HEVC".to_owned()),
                other => (other.to_owned(), other.to_owned()),
            };
            let fps = v
                .default_duration_ns
                .filter(|&ns| ns > 0)
                .map(|ns| (1_000_000_000.0 / ns as f64).round() as u32);
            (Some(short), Some(desc), v.width, v.height, fps)
        }
        None => (None, None, None, None, None),
    };
    let (audio_codec, audio_desc, channels, sample_rate) = match &parsed.audio {
        Some(a) => {
            let (short, desc) = match a.codec_id.as_str() {
                "A_OPUS" => ("opus".to_owned(), "Opus".to_owned()),
                "A_VORBIS" => ("vorbis".to_owned(), "Vorbis".to_owned()),
                "A_AAC" => ("mp4a.40.2".to_owned(), "AAC".to_owned()),
                other => (other.to_owned(), other.to_owned()),
            };
            (Some(short), Some(desc), a.channels, a.sample_rate)
        }
        None => (None, None, None, None),
    };
    let duration_secs = parsed
        .duration_ticks
        .filter(|d| *d > 0.0 && d.is_finite())
        .map(|d| d * (parsed.timestamp_scale_ns as f64) / 1_000_000_000.0);
    let video_bitrate = duration_secs
        .filter(|s| *s > 0.0)
        .map(|s| (file.len() as f64 * 8.0) / s);
    CodecInfo {
        video_codec,
        audio_codec,
        video_codec_description: video_desc,
        audio_codec_description: audio_desc,
        video_bitrate,
        audio_bitrate: None,
        audio_channels: channels,
        audio_sample_rate: sample_rate,
        frame_rate,
        video_width: width,
        video_height: height,
        is_progressive: Some(true),
        is_fragmented: Some(false),
        container_format: Some(match parsed.container {
            ContainerFormat::WebM => "WebM".to_owned(),
            ContainerFormat::Mkv => "Matroska".to_owned(),
            ContainerFormat::Mp4 => "MP4".to_owned(),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_moov_box_alone_indexes_the_same_samples_as_the_whole_file() {
        let file = crate::video_vod::synthetic_mp4(64, 48, 30, &[[255, 0, 0], [0, 255, 0], [0, 0, 255]], 2)
            .expect("synthetic mp4");
        let whole = VideoTrack::read(&file).expect("whole file");
        let tops = crate::video_source::top_boxes(&file, 0, Some(file.len()));
        let moov = tops
            .iter()
            .find(|top| &top.kind == b"moov")
            .expect("moov box");
        let moov_bytes = &file[moov.offset..moov.offset + moov.len.expect("moov length")];
        let alone = VideoTrack::read_mp4_moov(moov_bytes, file.len()).expect("moov alone");
        assert_eq!(alone.codec(), whole.codec());
        assert_eq!(alone.dimensions(), whole.dimensions());
        assert_eq!(alone.vod_timing().0, whole.vod_timing().0);
        for index in 0..whole.len() {
            let (offset, len) = alone.sample_location(index).expect("sample place");
            let unit = alone
                .unit_from(index, &file[offset..offset + len])
                .expect("unit");
            assert_eq!(unit, whole.vod_sample(index).expect("whole unit"), "sample {index}");
        }
    }

    #[test]
    fn parses_av1_mp4_webm_mkv_vp9_and_hevc_fixtures() {
        let av1_mp4 = include_bytes!("../../tests/fixtures/av1_clip.mp4");
        let track = VideoTrack::read(av1_mp4).unwrap();
        assert_eq!(track.container(), ContainerFormat::Mp4);
        assert_eq!(track.codec(), VideoCodec::Av1);
        assert_eq!(track.dimensions(), Some((64, 48)));
        assert_eq!(track.len(), 6);
        assert!(!track.vod_sample(0).unwrap().is_empty());

        let av1_10bit = include_bytes!("../../tests/fixtures/av1_10bit.mp4");
        let track10 = VideoTrack::read(av1_10bit).unwrap();
        assert_eq!(track10.codec(), VideoCodec::Av1);
        assert_eq!(track10.dimensions(), Some((64, 48)));
        assert_eq!(track10.len(), 6);

        let av1_webm = include_bytes!("../../tests/fixtures/av1_clip.webm");
        let wtrack = VideoTrack::read(av1_webm).unwrap();
        assert_eq!(wtrack.container(), ContainerFormat::WebM);
        assert_eq!(wtrack.codec(), VideoCodec::Av1);
        assert_eq!(wtrack.dimensions(), Some((64, 48)));
        assert_eq!(wtrack.len(), 6);

        let av1_mkv = include_bytes!("../../tests/fixtures/av1_clip.mkv");
        let mtrack = VideoTrack::read(av1_mkv).unwrap();
        assert_eq!(mtrack.container(), ContainerFormat::Mkv);
        assert_eq!(mtrack.codec(), VideoCodec::Av1);
        assert_eq!(mtrack.dimensions(), Some((64, 48)));
        assert_eq!(mtrack.len(), 6);

        let vp9_webm = include_bytes!("../../tests/fixtures/vp9_clip.webm");
        let vtrack = VideoTrack::read(vp9_webm).unwrap();
        assert_eq!(vtrack.container(), ContainerFormat::WebM);
        assert_eq!(vtrack.codec(), VideoCodec::Vp9);
        assert_eq!(vtrack.dimensions(), Some((64, 48)));
        assert_eq!(vtrack.len(), 6);

        let hevc_mp4 = include_bytes!("../../tests/fixtures/hevc_clip.mp4");
        let htrack = VideoTrack::read(hevc_mp4).unwrap();
        assert_eq!(htrack.container(), ContainerFormat::Mp4);
        assert_eq!(htrack.codec(), VideoCodec::Hevc);
        assert_eq!(htrack.dimensions(), Some((64, 48)));
        assert_eq!(htrack.len(), 6);
    }

    #[test]
    fn ebml_info_reports_webm_and_mkv_codec_metadata() {
        let av1_webm = include_bytes!("../../tests/fixtures/av1_clip.webm");
        let info = read_ebml_info(av1_webm);
        assert_eq!(info.container_format.as_deref(), Some("WebM"));
        assert_eq!(info.video_codec_description.as_deref(), Some("AV1"));
        assert_eq!(info.audio_codec_description.as_deref(), Some("Opus"));
        assert_eq!((info.video_width, info.video_height), (Some(64), Some(48)));

        let av1_mkv = include_bytes!("../../tests/fixtures/av1_clip.mkv");
        let minfo = read_ebml_info(av1_mkv);
        assert_eq!(minfo.container_format.as_deref(), Some("Matroska"));
        assert_eq!(minfo.video_codec_description.as_deref(), Some("AV1"));
    }

    #[test]
    fn rejects_unsupported_and_corrupt_inputs_cleanly() {
        assert!(matches!(
            VideoTrack::read(b"not a video at all"),
            Err(ContainerError::Malformed(_))
        ));
    }

    #[test]
    fn vod_metadata_parses_stss_and_b_frame_ctts_reordering() {
        let stss = [
            0, 0, 0, 0, // version + flags
            0, 0, 0, 2, // 2 entries
            0, 0, 0, 1, // sample 0 (1-based)
            0, 0, 0, 5, // sample 4 (1-based)
        ];
        assert_eq!(
            parse_stss(Some(&stss), 6),
            vec![true, false, false, false, true, false]
        );
        assert_eq!(parse_stss(None, 3), vec![true, true, true]);

        let mut stts = vec![0, 0, 0, 0, 0, 0, 0, 1];
        stts.extend_from_slice(&4u32.to_be_bytes());
        stts.extend_from_slice(&3000u32.to_be_bytes());
        let mut ctts = vec![1, 0, 0, 0, 0, 0, 0, 4];
        for off in [0i32, 6000, -3000, -3000] {
            ctts.extend_from_slice(&1u32.to_be_bytes());
            ctts.extend_from_slice(&(off as u32).to_be_bytes());
        }
        let sync = [true, false, false, false];
        let (samples, _, reorder) = mp4_vod_timing(&stts, Some(&ctts), 90_000, &sync).unwrap();
        let pts: Vec<i64> = samples.iter().map(|s| s.pts_100ns).collect();
        assert_eq!(pts, vec![0, 1_000_000, 333_333, 666_666]);
        assert!(reorder > 0);
    }

    fn tkhd_payload(version: u8, a: i32, b: i32, c: i32, d: i32) -> Vec<u8> {
        let matrix_off = if version == 1 { 52 } else { 40 };
        let mut out = vec![0u8; matrix_off + 36];
        out[0] = version;
        let put = |buf: &mut [u8], idx: usize, val: i32| {
            let off = matrix_off + idx * 4;
            buf[off..off + 4].copy_from_slice(&val.to_be_bytes());
        };
        let one = 1i32 << 16;
        put(&mut out, 0, a * one);
        put(&mut out, 1, b * one);
        put(&mut out, 3, c * one);
        put(&mut out, 4, d * one);
        put(&mut out, 8, 0x4000_0000);
        out
    }

    #[test]
    fn tkhd_parses_orthogonal_rotations_flips_and_versions() {
        assert_eq!(
            VideoTransform::from_tkhd(&tkhd_payload(0, 1, 0, 0, 1)),
            VideoTransform {
                rotation: Rotation::R0,
                flip_x: false
            }
        );
        assert_eq!(
            VideoTransform::from_tkhd(&tkhd_payload(0, 0, 1, -1, 0)),
            VideoTransform {
                rotation: Rotation::R90,
                flip_x: false
            }
        );
        assert_eq!(
            VideoTransform::from_tkhd(&tkhd_payload(0, -1, 0, 0, -1)),
            VideoTransform {
                rotation: Rotation::R180,
                flip_x: false
            }
        );
        assert_eq!(
            VideoTransform::from_tkhd(&tkhd_payload(1, 0, -1, 1, 0)),
            VideoTransform {
                rotation: Rotation::R270,
                flip_x: false
            }
        );
        assert_eq!(
            VideoTransform::from_tkhd(&tkhd_payload(0, -1, 0, 0, 1)),
            VideoTransform {
                rotation: Rotation::R0,
                flip_x: true
            }
        );
        assert_eq!(
            VideoTransform::from_tkhd(&tkhd_payload(1, 0, -1, -1, 0)),
            VideoTransform {
                rotation: Rotation::R90,
                flip_x: true
            }
        );
        assert_eq!(
            VideoTransform {
                rotation: Rotation::R90,
                flip_x: false
            }
            .display_dimensions(1920, 1080),
            (1080, 1920)
        );
    }

    #[test]
    fn apply_rgba_orients_pixels_and_swaps_axes() {
        // 2x1 horizontal image: left pixel red, right pixel blue.
        let mut src = image::RgbaImage::new(2, 1);
        src.put_pixel(0, 0, image::Rgba([255, 0, 0, 255]));
        src.put_pixel(1, 0, image::Rgba([0, 0, 255, 255]));

        // 90deg clockwise -> 1x2 vertical: top pixel red, bottom pixel blue.
        let r90 = VideoTransform {
            rotation: Rotation::R90,
            flip_x: false,
        }
        .apply_rgba(src.clone());
        assert_eq!(r90.dimensions(), (1, 2));
        assert_eq!(r90.get_pixel(0, 0).0, [255, 0, 0, 255]);
        assert_eq!(r90.get_pixel(0, 1).0, [0, 0, 255, 255]);

        // 270deg clockwise -> 1x2 vertical: top pixel blue, bottom pixel red.
        let r270 = VideoTransform {
            rotation: Rotation::R270,
            flip_x: false,
        }
        .apply_rgba(src.clone());
        assert_eq!(r270.dimensions(), (1, 2));
        assert_eq!(r270.get_pixel(0, 0).0, [0, 0, 255, 255]);
        assert_eq!(r270.get_pixel(0, 1).0, [255, 0, 0, 255]);

        // Horizontal flip -> 2x1: left pixel blue, right pixel red.
        let flip = VideoTransform {
            rotation: Rotation::R0,
            flip_x: true,
        }
        .apply_rgba(src);
        assert_eq!(flip.dimensions(), (2, 1));
        assert_eq!(flip.get_pixel(0, 0).0, [0, 0, 255, 255]);
        assert_eq!(flip.get_pixel(1, 0).0, [255, 0, 0, 255]);
    }

    #[test]
    fn mp4_vod_timing_treats_v0_ctts_offsets_as_signed() {
        let mut stts = Vec::new();
        stts.extend_from_slice(&[0u8; 4]);
        stts.extend_from_slice(&1u32.to_be_bytes());
        stts.extend_from_slice(&2u32.to_be_bytes());
        stts.extend_from_slice(&200_000u32.to_be_bytes());

        let mut ctts = Vec::new();
        ctts.extend_from_slice(&[0u8; 4]); // version 0
        ctts.extend_from_slice(&2u32.to_be_bytes());
        ctts.extend_from_slice(&1u32.to_be_bytes());
        ctts.extend_from_slice(&0xFFF9_E580u32.to_be_bytes()); // -400_000
        ctts.extend_from_slice(&1u32.to_be_bytes());
        ctts.extend_from_slice(&0u32.to_be_bytes());

        let (samples, total_100ns, _) =
            mp4_vod_timing(&stts, Some(&ctts), 6_000_000, &[true, false]).unwrap();
        assert_eq!(samples.len(), 2);
        assert!(total_100ns < 10_000_000, "unexpected duration: {total_100ns}");
        assert_eq!(samples[0].pts_100ns, 0);
        assert_eq!(samples[1].pts_100ns, 1_000_000);
    }
}
