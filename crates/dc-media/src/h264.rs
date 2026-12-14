//! Annex B inspection shared by the encoders, the decoder and the callers that packetize.
//!
//! The NAL walk and the IDR / parameter-set checks are adapted from Serein's `video_codec.rs` and `video.rs`
//! (`crates/discord-voice/src`, MIT OR Apache-2.0), reduced to H.264.

/// Largest access unit any live entry point here accepts, in bytes.
pub const MAX_ACCESS_UNIT: usize = 2 * 1024 * 1024;

/// Largest access unit accepted when decoding a local/VOD MP4 sample (1080p/4K IDR frames can exceed 2 MiB).
pub const MAX_VOD_ACCESS_UNIT: usize = 32 * 1024 * 1024;

/// NAL unit types the callers care about.
pub const NAL_IDR: u8 = 5;
pub const NAL_SPS: u8 = 7;
pub const NAL_PPS: u8 = 8;

/// The NAL units of an Annex B buffer, each without its start code. Four-byte and three-byte start codes both work and
/// the zero bytes before the next start code are trimmed. Bytes before the first start code are ignored.
pub fn nals(data: &[u8]) -> impl Iterator<Item = &[u8]> {
    let mut starts = Vec::new();
    let mut at = 0;
    while at + 3 <= data.len() {
        if data[at] == 0 && data[at + 1] == 0 && data[at + 2] == 1 {
            starts.push(at + 3);
            at += 3;
        } else {
            at += 1;
        }
    }
    let ends: Vec<usize> = starts
        .iter()
        .skip(1)
        .map(|&next| next - 3)
        .chain(std::iter::once(data.len()))
        .collect();
    starts
        .into_iter()
        .zip(ends)
        .filter_map(move |(start, end)| {
            let mut nal = &data[start..end.max(start)];
            while let [rest @ .., 0] = nal {
                nal = rest;
            }
            (!nal.is_empty()).then_some(nal)
        })
}

/// The NAL unit type (low five bits of its first byte) of each unit in order.
pub fn nal_types(data: &[u8]) -> Vec<u8> {
    nals(data).map(|nal| nal[0] & 31).collect()
}

/// Whether the access unit holds an IDR slice, so a decoder can start from it.
pub fn is_keyframe(data: &[u8]) -> bool {
    nals(data).any(|nal| nal[0] & 31 == NAL_IDR)
}

/// Whether the access unit carries both an SPS and a PPS, so a freshly created decoder can start from it.
pub fn has_parameter_sets(data: &[u8]) -> bool {
    let mut found = 0u8;
    for nal in nals(data) {
        match nal[0] & 31 {
            NAL_SPS => found |= 1,
            NAL_PPS => found |= 2,
            _ => {}
        }
    }
    found == 3
}

/// The colour an SPS declares in its VUI (`video_signal_type`, H.264 section E.1.1): `video_full_range_flag` and,
/// when present, `colour_primaries`, `transfer_characteristics` and `matrix_coefficients` (1 is BT.709, 5 and 6 are
/// BT.601, 2 is unspecified).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VideoSignal {
    pub full_range: bool,
    pub primaries: Option<u8>,
    pub transfer: Option<u8>,
    pub matrix: Option<u8>,
    /// `chroma_sample_loc_type_top_field` when the VUI has `chroma_loc_info` (section E.2.1, figure E-1): 0 (the
    /// default) puts the chroma samples on the even luma columns, 1 half way between columns.
    pub chroma_location: Option<u8>,
}

/// Reads an RBSP bit by bit, emulation prevention bytes removed.
struct Bits {
    data: Vec<u8>,
    at: usize,
}

impl Bits {
    fn new(escaped: &[u8]) -> Self {
        let mut data = Vec::with_capacity(escaped.len());
        let mut zeros = 0;
        for &byte in escaped {
            if zeros >= 2 && byte == 3 {
                zeros = 0;
                continue;
            }
            zeros = if byte == 0 { zeros + 1 } else { 0 };
            data.push(byte);
        }
        Self { data, at: 0 }
    }

    fn bit(&mut self) -> Option<u32> {
        let byte = *self.data.get(self.at / 8)?;
        let bit = (byte >> (7 - self.at % 8)) & 1;
        self.at += 1;
        Some(u32::from(bit))
    }

    fn bits(&mut self, count: u32) -> Option<u32> {
        (0..count).try_fold(0, |value, _| Some(value << 1 | self.bit()?))
    }

    fn flag(&mut self) -> Option<bool> {
        self.bit().map(|bit| bit == 1)
    }

    fn ue(&mut self) -> Option<u32> {
        let mut zeros = 0;
        while self.bit()? == 0 {
            zeros += 1;
            if zeros > 31 {
                return None;
            }
        }
        Some((1u32 << zeros) - 1 + self.bits(zeros)?)
    }

    fn se(&mut self) -> Option<i64> {
        let code = i64::from(self.ue()?);
        Some(if code % 2 == 1 {
            (code + 1) / 2
        } else {
            -code / 2
        })
    }
}

/// What a slice header needs from its SPS (H.264 section 7.3.2.1.1).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct SpsHead {
    id: u32,
    /// `ChromaArrayType`: `chroma_format_idc`, or 0 with `separate_colour_plane_flag`.
    chroma_array_type: u32,
    separate_colour_plane: bool,
    log2_max_frame_num: u32,
    pic_order_cnt_type: u32,
    log2_max_pic_order_cnt_lsb: u32,
    delta_pic_order_always_zero: bool,
    pic_width_in_mbs_minus1: u32,
    pic_height_in_map_units_minus1: u32,
    frame_mbs_only: bool,
}

/// Reads an SPS (without its header byte) up to `frame_mbs_only_flag` and `mb_adaptive_frame_field_flag`.
fn sps_head(bits: &mut Bits) -> Option<SpsHead> {
    let profile = bits.bits(8)?;
    bits.bits(16)?; // constraint flags, reserved bits, level_idc
    let mut head = SpsHead {
        id: bits.ue()?,
        chroma_array_type: 1,
        ..SpsHead::default()
    };
    if matches!(
        profile,
        100 | 110 | 122 | 244 | 44 | 83 | 86 | 118 | 128 | 138 | 139 | 134 | 135
    ) {
        let chroma_format = bits.ue()?;
        head.chroma_array_type = chroma_format;
        if chroma_format == 3 {
            head.separate_colour_plane = bits.flag()?;
            if head.separate_colour_plane {
                head.chroma_array_type = 0;
            }
        }
        bits.ue()?;
        bits.ue()?;
        bits.flag()?;
        if bits.flag()? {
            for list in 0..if chroma_format == 3 { 12 } else { 8 } {
                if bits.flag()? {
                    let size = if list < 6 { 16 } else { 64 };
                    let (mut last, mut next) = (8i64, 8i64);
                    for _ in 0..size {
                        if next != 0 {
                            next = (last + bits.se()? + 256) % 256;
                        }
                        if next != 0 {
                            last = next;
                        }
                    }
                }
            }
        }
    }
    head.log2_max_frame_num = bits.ue()?.checked_add(4).filter(|&n| n <= 16)?;
    head.pic_order_cnt_type = bits.ue()?;
    match head.pic_order_cnt_type {
        0 => {
            head.log2_max_pic_order_cnt_lsb = bits.ue()?.checked_add(4).filter(|&n| n <= 16)?;
        }
        1 => {
            head.delta_pic_order_always_zero = bits.flag()?;
            bits.se()?;
            bits.se()?;
            for _ in 0..bits.ue()?.min(255) {
                bits.se()?;
            }
        }
        _ => {}
    }
    bits.ue()?; // max_num_ref_frames
    bits.flag()?;
    head.pic_width_in_mbs_minus1 = bits.ue()?;
    head.pic_height_in_map_units_minus1 = bits.ue()?;
    head.frame_mbs_only = bits.flag()?;
    if !head.frame_mbs_only {
        bits.flag()?; // mb_adaptive_frame_field_flag
    }
    Some(head)
}

/// What a slice header needs from its PPS (H.264 section 7.3.2.2).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct PpsHead {
    sps_id: u32,
    entropy_coding_mode: bool,
    bottom_field_pic_order_in_frame_present: bool,
    num_ref_idx_l0_default_active: u32,
    num_ref_idx_l1_default_active: u32,
    weighted_pred: bool,
    weighted_bipred_idc: u32,
    pic_init_qp: i64,
    redundant_pic_cnt_present: bool,
}

/// The QP of the last slice of each access unit, read from its slice header and the parameter sets seen before it, as
/// libwebrtc's `H264BitstreamParser::GetLastSliceQp` does (`26 + pic_init_qp_minus26 + slice_qp_delta`). The official
/// engine reads it there when an encoder reports no QP of its own (`discord_voice.node` 0x18089e3b0, behind
/// `WebRTC-QpParsingKillSwitch`), and its quality scaler decides on it.
#[derive(Default)]
pub struct SliceQp {
    sps: Vec<(u32, SpsHead)>,
    pps: Vec<(u32, PpsHead)>,
}

/// How much of a slice NAL unit is unescaped to read its header: far more than the header of a single-slice picture
/// takes, without copying the slice data after it.
const SLICE_HEADER_BYTES: usize = 256;

impl SliceQp {
    /// Takes the parameter sets of `access_unit` and answers the QP of its last slice, `None` when it has none or one
    /// refers to a parameter set not seen yet.
    pub fn parse(&mut self, access_unit: &[u8]) -> Option<i32> {
        let mut last = None;
        for nal in nals(access_unit) {
            match nal[0] & 31 {
                NAL_SPS => {
                    if let Some(head) = sps_head(&mut Bits::new(&nal[1..])) {
                        self.sps.retain(|(id, _)| *id != head.id);
                        self.sps.push((head.id, head));
                    }
                }
                NAL_PPS => {
                    if let Some((id, head)) = Self::pps_head(&nal[1..]) {
                        self.pps.retain(|(pps, _)| *pps != id);
                        self.pps.push((id, head));
                    }
                }
                1 | NAL_IDR => {
                    let header = &nal[..nal.len().min(SLICE_HEADER_BYTES)];
                    if let Some(qp) = self.slice_qp(header) {
                        last = Some(qp);
                    }
                }
                _ => {}
            }
        }
        last
    }

    fn pps_head(rbsp: &[u8]) -> Option<(u32, PpsHead)> {
        let mut bits = Bits::new(rbsp);
        let id = bits.ue()?;
        let sps_id = bits.ue()?;
        let entropy_coding_mode = bits.flag()?;
        let bottom_field_pic_order_in_frame_present = bits.flag()?;
        if bits.ue()? != 0 {
            return None; // slice groups (Extended profile only)
        }
        Some((
            id,
            PpsHead {
                sps_id,
                entropy_coding_mode,
                bottom_field_pic_order_in_frame_present,
                num_ref_idx_l0_default_active: bits.ue()?.checked_add(1)?,
                num_ref_idx_l1_default_active: bits.ue()?.checked_add(1)?,
                weighted_pred: bits.flag()?,
                weighted_bipred_idc: bits.bits(2)?,
                pic_init_qp: 26 + bits.se()?,
                redundant_pic_cnt_present: {
                    bits.se()?; // pic_init_qs_minus26
                    bits.se()?; // chroma_qp_index_offset
                    bits.flag()?; // deblocking_filter_control_present_flag
                    bits.flag()?; // constrained_intra_pred_flag
                    bits.flag()?
                },
            },
        ))
    }

    /// Reads a slice header (H.264 section 7.3.3) up to `slice_qp_delta`.
    fn slice_qp(&self, nal: &[u8]) -> Option<i32> {
        let nal_ref_idc = nal[0] >> 5 & 3;
        let idr = nal[0] & 31 == NAL_IDR;
        let mut bits = Bits::new(&nal[1..]);
        bits.ue()?; // first_mb_in_slice
        let slice_type = bits.ue()? % 5;
        let (p, b, i, sp, si) = (0, 1, 2, 3, 4);
        let pps_id = bits.ue()?;
        let pps = self.pps.iter().find(|(id, _)| *id == pps_id)?.1;
        let sps = self.sps.iter().find(|(id, _)| *id == pps.sps_id)?.1;
        if sps.separate_colour_plane {
            bits.bits(2)?; // colour_plane_id
        }
        bits.bits(sps.log2_max_frame_num)?; // frame_num
        let mut field_pic = false;
        if !sps.frame_mbs_only {
            field_pic = bits.flag()?;
            if field_pic {
                bits.flag()?; // bottom_field_flag
            }
        }
        if idr {
            bits.ue()?; // idr_pic_id
        }
        if sps.pic_order_cnt_type == 0 {
            bits.bits(sps.log2_max_pic_order_cnt_lsb)?;
            if pps.bottom_field_pic_order_in_frame_present && !field_pic {
                bits.se()?;
            }
        }
        if sps.pic_order_cnt_type == 1 && !sps.delta_pic_order_always_zero {
            bits.se()?;
            if pps.bottom_field_pic_order_in_frame_present && !field_pic {
                bits.se()?;
            }
        }
        if pps.redundant_pic_cnt_present {
            bits.ue()?;
        }
        if slice_type == b {
            bits.flag()?; // direct_spatial_mv_pred_flag
        }
        let (mut l0, mut l1) = (
            pps.num_ref_idx_l0_default_active,
            pps.num_ref_idx_l1_default_active,
        );
        if (slice_type == p || slice_type == sp || slice_type == b) && bits.flag()? {
            l0 = bits.ue()?.checked_add(1)?;
            if slice_type == b {
                l1 = bits.ue()?.checked_add(1)?;
            }
        }
        // ref_pic_list_modification
        let lists = if slice_type == b {
            2
        } else if slice_type == i || slice_type == si {
            0
        } else {
            1
        };
        for _ in 0..lists {
            if bits.flag()? {
                loop {
                    match bits.ue()? {
                        0..=2 => {
                            bits.ue()?;
                        }
                        3 => break,
                        _ => return None,
                    }
                }
            }
        }
        if (pps.weighted_pred && (slice_type == p || slice_type == sp))
            || (pps.weighted_bipred_idc == 1 && slice_type == b)
        {
            bits.ue()?; // luma_log2_weight_denom
            if sps.chroma_array_type != 0 {
                bits.ue()?;
            }
            let counts: &[u32] = if slice_type == b { &[l0, l1] } else { &[l0] };
            for &count in counts {
                for _ in 0..count.min(32) {
                    if bits.flag()? {
                        bits.se()?;
                        bits.se()?;
                    }
                    if sps.chroma_array_type != 0 && bits.flag()? {
                        for _ in 0..4 {
                            bits.se()?;
                        }
                    }
                }
            }
        }
        if nal_ref_idc != 0 {
            // dec_ref_pic_marking
            if idr {
                bits.flag()?;
                bits.flag()?;
            } else if bits.flag()? {
                loop {
                    match bits.ue()? {
                        0 => break,
                        3 => {
                            bits.ue()?;
                            bits.ue()?;
                        }
                        1 | 2 | 4 | 6 => {
                            bits.ue()?;
                        }
                        5 => {}
                        _ => return None,
                    }
                }
            }
        }
        if pps.entropy_coding_mode && slice_type != i && slice_type != si {
            bits.ue()?; // cabac_init_idc
        }
        let qp = pps.pic_init_qp + bits.se()?;
        (0..=51).contains(&qp).then_some(qp as i32)
    }
}

/// Coded frame display dimensions `(width, height)` parsed from an SPS NAL unit (with its header byte), applying
/// H.264 §7.4.2.1.1 cropping offsets.
pub fn sps_dimensions(sps: &[u8]) -> Option<(u32, u32)> {
    if sps.first()? & 31 != NAL_SPS {
        return None;
    }
    let mut bits = Bits::new(&sps[1..]);
    let head = sps_head(&mut bits)?;
    bits.flag()?; // direct_8x8_inference_flag
    let (crop_left, crop_right, crop_top, crop_bottom) = if bits.flag()? {
        (bits.ue()?, bits.ue()?, bits.ue()?, bits.ue()?)
    } else {
        (0, 0, 0, 0)
    };
    let field_factor = if head.frame_mbs_only { 1u32 } else { 2u32 };
    let (crop_unit_x, crop_unit_y) = match head.chroma_array_type {
        0 => (1u32, field_factor),
        1 => (2u32, 2u32.checked_mul(field_factor)?),
        2 => (2u32, field_factor),
        3 => (1u32, field_factor),
        _ => return None,
    };
    let raw_w = head.pic_width_in_mbs_minus1.checked_add(1)?.checked_mul(16)?;
    let raw_h = head
        .pic_height_in_map_units_minus1
        .checked_add(1)?
        .checked_mul(16)?
        .checked_mul(field_factor)?;
    let trim_x = crop_left.checked_add(crop_right)?.checked_mul(crop_unit_x)?;
    let trim_y = crop_top.checked_add(crop_bottom)?.checked_mul(crop_unit_y)?;
    let width = raw_w.checked_sub(trim_x)?;
    let height = raw_h.checked_sub(trim_y)?;
    (width > 0 && height > 0).then_some((width, height))
}

/// The [`VideoSignal`] of an SPS NAL unit (with its header byte). `None` when the unit is not an SPS, is cut short, or
/// declares neither `video_signal_type` nor `chroma_loc_info`: a decoder then assumes its own default.
pub fn video_signal(sps: &[u8]) -> Option<VideoSignal> {
    if sps.first()? & 31 != NAL_SPS {
        return None;
    }
    let mut bits = Bits::new(&sps[1..]);
    sps_head(&mut bits)?;
    bits.flag()?; // direct_8x8_inference_flag
    if bits.flag()? {
        for _ in 0..4 {
            bits.ue()?;
        }
    }
    if !bits.flag()? {
        return None; // no VUI
    }
    if bits.flag()? && bits.bits(8)? == 255 {
        bits.bits(32)?; // sar_width, sar_height
    }
    if bits.flag()? {
        bits.flag()?; // overscan_appropriate_flag
    }
    let has_signal_type = bits.flag()?;
    let (full_range, primaries, transfer, matrix) = if has_signal_type {
        bits.bits(3)?; // video_format
        let full_range = bits.flag()?;
        let (primaries, transfer, matrix) = if bits.flag()? {
            (
                Some(bits.bits(8)? as u8),
                Some(bits.bits(8)? as u8),
                Some(bits.bits(8)? as u8),
            )
        } else {
            (None, None, None)
        };
        (full_range, primaries, transfer, matrix)
    } else {
        (false, None, None, None)
    };
    // `chroma_loc_info_present_flag` is independent of `video_signal_type_present_flag` (H.264 Annex E, E.1.1); a
    // unit cut short here still keeps its signal type when present.
    let chroma_location = match bits.flag() {
        Some(true) => bits.ue().and_then(|value| u8::try_from(value).ok()),
        _ => None,
    };
    if !has_signal_type && chroma_location.is_none() {
        return None;
    }
    Some(VideoSignal {
        full_range,
        primaries,
        transfer,
        matrix,
        chroma_location,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn walks_mixed_start_codes_and_trims_padding() {
        let data = [
            9, 9, // junk before the first start code
            0, 0, 0, 1, 0x67, 1, 2, // SPS
            0, 0, 1, 0x68, 3, // PPS
            0, 0, 0, 0, 1, 0x65, 4, 0, 5, 0, // IDR with an inner zero and trailing padding
        ];
        let units: Vec<&[u8]> = nals(&data).collect();
        assert_eq!(
            units,
            [&[0x67, 1, 2][..], &[0x68, 3][..], &[0x65, 4, 0, 5][..]]
        );
        assert_eq!(nal_types(&data), [7, 8, 5]);
        assert!(is_keyframe(&data));
        assert!(has_parameter_sets(&data));
    }

    #[test]
    fn inter_frames_and_partial_parameter_sets_are_not_starts() {
        let delta = [0, 0, 0, 1, 0x41, 1, 2, 3];
        assert!(!is_keyframe(&delta));
        assert!(!has_parameter_sets(&delta));
        let only_sps = [0, 0, 0, 1, 0x67, 1, 0, 0, 0, 1, 0x65, 2];
        assert!(is_keyframe(&only_sps));
        assert!(!has_parameter_sets(&only_sps));
        assert_eq!(nals(&[]).count(), 0);
        assert_eq!(nals(&[1, 2, 3, 4]).count(), 0);
        assert_eq!(nals(&[0, 0, 1]).count(), 0);
    }

    /// Writes an SPS bit by bit, emulation prevention added.
    #[derive(Default)]
    struct Writer(Vec<bool>);

    impl Writer {
        fn bits(&mut self, value: u32, count: u32) -> &mut Self {
            for shift in (0..count).rev() {
                self.0.push(value >> shift & 1 == 1);
            }
            self
        }

        fn ue(&mut self, value: u32) -> &mut Self {
            let code = value + 1;
            let len = 32 - code.leading_zeros();
            self.bits(0, len - 1).bits(code, len)
        }

        fn nal(&mut self) -> Vec<u8> {
            self.bits(1, 1);
            while !self.0.len().is_multiple_of(8) {
                self.0.push(false);
            }
            let mut out = vec![0x67];
            let mut zeros = 0;
            for chunk in self.0.chunks(8) {
                let byte = chunk
                    .iter()
                    .fold(0u8, |byte, bit| byte << 1 | u8::from(*bit));
                if zeros >= 2 && byte <= 3 {
                    out.push(3);
                    zeros = 0;
                }
                zeros = if byte == 0 { zeros + 1 } else { 0 };
                out.push(byte);
            }
            out
        }
    }

    /// A 1920x1080 SPS of `profile` up to its VUI flag.
    fn sps_head(profile: u32) -> Writer {
        let mut w = Writer::default();
        w.bits(profile, 8).bits(0, 8).bits(40, 8).ue(0);
        if profile == 100 {
            w.ue(1).ue(0).ue(0).bits(0, 1).bits(0, 1);
        }
        w.ue(0).ue(2).ue(1).bits(0, 1).ue(119).ue(67);
        w.bits(1, 1).bits(1, 1).bits(1, 1).ue(0).ue(0).ue(0).ue(4);
        w
    }

    #[test]
    fn the_slice_qp_is_read_from_what_openh264_makes_in_a_fixed_qp_range() {
        use openh264::encoder::{BitRate, EncoderConfig, FrameRate, QpRange, RateControlMode};
        use openh264::formats::YUVBuffer;
        let (w, h) = (320usize, 192usize);
        for qp in [18u8, 30, 44] {
            let config = EncoderConfig::new()
                .bitrate(BitRate::from_bps(500_000))
                .max_frame_rate(FrameRate::from_hz(30.0))
                .rate_control_mode(RateControlMode::Bitrate)
                .qp(QpRange::new(qp, qp + 1))
                .skip_frames(false)
                .adaptive_quantization(false);
            let mut encoder = openh264::encoder::Encoder::with_api_config(
                openh264::OpenH264API::from_source(),
                config,
            )
            .expect("openh264 opens");
            let mut parser = SliceQp::default();
            let mut seen = Vec::new();
            for index in 0..6usize {
                // A gradient that moves, with a little noise: every picture is coded.
                let yuv: Vec<u8> = (0..w * h * 3 / 2)
                    .map(|at| ((at % w + index * 3) % 200 + noise(at as u32) as usize % 8) as u8)
                    .collect();
                let au = encoder
                    .encode(&YUVBuffer::from_vec(yuv, w, h))
                    .expect("encodes")
                    .to_vec();
                seen.push(parser.parse(&au));
            }
            // openh264 refuses a range of one value; its rate control keeps to the two given.
            let allowed = [Some(i32::from(qp)), Some(i32::from(qp) + 1)];
            assert!(
                seen.iter().all(|parsed| allowed.contains(parsed)),
                "QP {qp}: {seen:?}"
            );
        }
        // A slice before any parameter set, and no slice at all.
        assert_eq!(
            SliceQp::default().parse(&[0, 0, 0, 1, 0x41, 0x9a, 0x20]),
            None
        );
        assert_eq!(SliceQp::default().parse(&[]), None);
    }

    fn noise(mut x: u32) -> u32 {
        x ^= x >> 16;
        x = x.wrapping_mul(0x7feb_352d);
        x ^= x >> 15;
        x.wrapping_mul(0x846c_a68b) ^ (x >> 16)
    }

    #[test]
    fn the_video_signal_of_an_sps_is_read_through_its_vui() {
        // Main profile, BT.709 limited range with a colour description.
        let mut w = sps_head(77);
        w.bits(1, 1).bits(0, 1).bits(0, 1).bits(1, 1);
        w.bits(5, 3)
            .bits(0, 1)
            .bits(1, 1)
            .bits(1, 8)
            .bits(1, 8)
            .bits(1, 8);
        assert_eq!(
            video_signal(&w.nal()),
            Some(VideoSignal {
                full_range: false,
                primaries: Some(1),
                transfer: Some(1),
                matrix: Some(1),
                chroma_location: None,
            })
        );
        // High profile, full range without a colour description, after an aspect ratio and overscan.
        let mut w = sps_head(100);
        w.bits(1, 1).bits(1, 1).bits(255, 8).bits(1, 16).bits(1, 16);
        w.bits(1, 1)
            .bits(0, 1)
            .bits(1, 1)
            .bits(5, 3)
            .bits(1, 1)
            .bits(0, 1);
        assert_eq!(
            video_signal(&w.nal()),
            Some(VideoSignal {
                full_range: true,
                primaries: None,
                transfer: None,
                matrix: None,
                chroma_location: None,
            })
        );
        // BT.601 limited range with the chroma samples half way between luma columns (`chroma_loc_info`, type 1).
        let mut w = sps_head(77);
        w.bits(1, 1).bits(0, 1).bits(0, 1).bits(1, 1);
        w.bits(5, 3)
            .bits(0, 1)
            .bits(1, 1)
            .bits(1, 8)
            .bits(1, 8)
            .bits(6, 8)
            .bits(1, 1)
            .ue(1)
            .ue(1);
        assert_eq!(
            video_signal(&w.nal()).and_then(|signal| signal.chroma_location),
            Some(1)
        );
        // No VUI, a VUI without signal type or chroma loc info, and units that are not an SPS.
        let mut w = sps_head(77);
        w.bits(0, 1);
        assert_eq!(video_signal(&w.nal()), None);
        let mut w = sps_head(66);
        w.bits(1, 1).bits(0, 1).bits(0, 1).bits(0, 1);
        assert_eq!(video_signal(&w.nal()), None);
        let mut w = sps_head(66);
        w.bits(1, 1).bits(0, 1).bits(0, 1).bits(0, 1).bits(0, 1);
        assert_eq!(video_signal(&w.nal()), None);
        // Per H.264 Annex E, `chroma_loc_info_present_flag` is independent of `video_signal_type_present_flag`.
        let mut w = sps_head(77);
        w.bits(1, 1) // vui_parameters_present_flag
            .bits(0, 1) // aspect_ratio_info_present_flag
            .bits(0, 1) // overscan_info_present_flag
            .bits(0, 1) // video_signal_type_present_flag == 0
            .bits(1, 1) // chroma_loc_info_present_flag == 1
            .ue(1)
            .ue(1);
        assert_eq!(
            video_signal(&w.nal()),
            Some(VideoSignal {
                full_range: false,
                primaries: None,
                transfer: None,
                matrix: None,
                chroma_location: Some(1),
            })
        );
        assert_eq!(
            crate::Colour::from_signal(video_signal(&w.nal())),
            crate::Colour {
                bt709: false,
                full_range: false,
                chroma_centred: true,
            }
        );
        assert_eq!(video_signal(&[0x68, 0xff]), None);
        assert_eq!(video_signal(&[0x67, 77]), None);
        // Emulation prevention bytes are skipped.
        assert_eq!(
            Bits::new(&[0, 0, 3, 1, 0, 0, 3, 0]).data,
            [0, 0, 1, 0, 0, 0]
        );
    }

    #[test]
    fn sps_dimensions_applies_cropping_for_1080p() {
        assert_eq!(sps_dimensions(&sps_head(77).nal()), Some((1920, 1080)));
        assert_eq!(sps_dimensions(&sps_head(100).nal()), Some((1920, 1080)));
        assert_eq!(sps_dimensions(&[0x68, 0xff]), None);
        assert_eq!(sps_dimensions(&[0x67, 77]), None);
    }
}
