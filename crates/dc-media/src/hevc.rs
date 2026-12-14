//! H.265 / HEVC Annex B bitstream inspection shared by the encoders, live decoder, and RTP packetizer.

use crate::h264::{self, VideoSignal};

/// HEVC NAL unit type constants (ITU-T H.265 Table 7-1).
pub const NAL_BLA_W_LP: u8 = 16;
pub const NAL_IDR_W_RADL: u8 = 19;
pub const NAL_IDR_N_LP: u8 = 20;
pub const NAL_CRA_NUT: u8 = 21;
pub const NAL_VPS: u8 = 32;
pub const NAL_SPS: u8 = 33;
pub const NAL_PPS: u8 = 34;
pub const NAL_AUD: u8 = 35;
pub const NAL_PREFIX_SEI: u8 = 39;
pub const NAL_SUFFIX_SEI: u8 = 40;

/// Extracts the 6-bit HEVC `nal_unit_type` from a NAL unit (excluding Annex B start code).
///
/// Returns `None` when the slice is shorter than the 2-byte HEVC NAL unit header.
#[inline]
pub fn nal_type(nal: &[u8]) -> Option<u8> {
    (nal.len() >= 2).then(|| (nal[0] >> 1) & 0x3f)
}

/// Whether `nal_unit_type` is an IRAP (Intra Random Access Point: BLA / IDR / CRA, types 16..=21).
#[inline]
pub fn is_irap(ty: u8) -> bool {
    (NAL_BLA_W_LP..=NAL_CRA_NUT).contains(&ty)
}

/// Returns the HEVC NAL unit types of an Annex B buffer in order.
pub fn nal_types(data: &[u8]) -> Vec<u8> {
    h264::nals(data).filter_map(nal_type).collect()
}

/// Whether an Annex B HEVC access unit contains an IRAP picture (a decoder can start here).
pub fn is_keyframe(data: &[u8]) -> bool {
    h264::nals(data).any(|nal| nal_type(nal).is_some_and(is_irap))
}

/// Whether an Annex B HEVC access unit carries VPS, SPS, and PPS parameter sets.
pub fn has_parameter_sets(data: &[u8]) -> bool {
    let mut found = 0u8;
    for nal in h264::nals(data) {
        match nal_type(nal) {
            Some(NAL_VPS) => found |= 1,
            Some(NAL_SPS) => found |= 2,
            Some(NAL_PPS) => found |= 4,
            _ => {}
        }
    }
    found == 7
}

/// Extracts VPS, SPS, and PPS NAL units from an Annex B buffer, each prefixed with a 4-byte start code.
pub fn extract_parameter_sets(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for nal in h264::nals(data) {
        if matches!(nal_type(nal), Some(NAL_VPS | NAL_SPS | NAL_PPS)) {
            out.extend_from_slice(&[0, 0, 0, 1]);
            out.extend_from_slice(nal);
        }
    }
    out
}

/// Display dimensions and optional VUI colour info parsed from an HEVC SPS NAL unit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SpsInfo {
    pub width: u32,
    pub height: u32,
    pub signal: Option<VideoSignal>,
}

/// RBSP bit reader with emulation prevention (`00 00 03`) removal.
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
        (0..count).try_fold(0, |value, _| Some((value << 1) | self.bit()?))
    }

    fn skip(&mut self, count: usize) -> Option<()> {
        let next = self.at.checked_add(count)?;
        if next > self.data.len() * 8 {
            return None;
        }
        self.at = next;
        Some(())
    }

    fn flag(&mut self) -> Option<bool> {
        self.bit().map(|b| b == 1)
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

fn skip_profile_tier_level(bits: &mut Bits, max_sub_layers_minus1: u32) -> Option<()> {
    // general_profile_space(2) + general_tier_flag(1) + general_profile_idc(5)
    // + general_profile_compatibility_flag(32) + general_constraint_indicator_flags(48)
    // + general_level_idc(8) = 96 bits.
    bits.skip(96)?;
    let n = usize::try_from(max_sub_layers_minus1).ok()?;
    if n > 6 {
        return None;
    }
    let mut sub_profile = [false; 6];
    let mut sub_level = [false; 6];
    for i in 0..n {
        sub_profile[i] = bits.flag()?;
        sub_level[i] = bits.flag()?;
    }
    if n > 0 {
        bits.skip((8 - n) * 2)?;
    }
    for i in 0..n {
        if sub_profile[i] {
            bits.skip(88)?;
        }
        if sub_level[i] {
            bits.skip(8)?;
        }
    }
    Some(())
}

fn skip_scaling_list_data(bits: &mut Bits) -> Option<()> {
    for size_id in 0..4u32 {
        let step = if size_id == 3 { 3 } else { 1 };
        let mut matrix_id = 0u32;
        while matrix_id < 6 {
            if !bits.flag()? {
                bits.ue()?; // scaling_list_pred_matrix_id_delta
            } else {
                let coef_num = (1u32 << (4 + (size_id << 1))).min(64);
                if size_id > 1 {
                    bits.se()?; // scaling_list_dc_coef_minus8
                }
                for _ in 0..coef_num {
                    bits.se()?; // scaling_list_delta_coef
                }
            }
            matrix_id += step;
        }
    }
    Some(())
}

fn skip_short_term_ref_pic_sets(bits: &mut Bits, num_sets: u32) -> Option<()> {
    let count = usize::try_from(num_sets).ok()?;
    if count > 64 {
        return None;
    }
    let mut num_delta_pocs = [0u32; 65];
    for idx in 0..count {
        let inter_pred = if idx != 0 { bits.flag()? } else { false };
        if inter_pred {
            bits.flag()?; // delta_rps_sign
            bits.ue()?; // abs_delta_rps_minus1
            let ref_pocs = num_delta_pocs[idx - 1];
            let mut total = 0u32;
            for _ in 0..=ref_pocs {
                let used = bits.flag()?;
                if used || bits.flag()? {
                    total += 1;
                }
            }
            num_delta_pocs[idx] = total;
        } else {
            let neg = bits.ue()?;
            let pos = bits.ue()?;
            if neg > 16 || pos > 16 {
                return None;
            }
            for _ in 0..neg {
                bits.ue()?;
                bits.flag()?;
            }
            for _ in 0..pos {
                bits.ue()?;
                bits.flag()?;
            }
            num_delta_pocs[idx] = neg + pos;
        }
    }
    Some(())
}

/// Parses coded display dimensions and optional VUI colour metadata from an HEVC SPS NAL unit (with its 2-byte header).
pub fn sps_info(sps: &[u8]) -> Option<SpsInfo> {
    if nal_type(sps) != Some(NAL_SPS) || sps.len() < 3 {
        return None;
    }
    let mut bits = Bits::new(&sps[2..]);
    bits.bits(4)?; // sps_video_parameter_set_id
    let max_sub_layers_minus1 = bits.bits(3)?;
    if max_sub_layers_minus1 > 6 {
        return None;
    }
    bits.flag()?; // sps_temporal_id_nesting_flag
    skip_profile_tier_level(&mut bits, max_sub_layers_minus1)?;
    bits.ue()?; // sps_seq_parameter_set_id
    let chroma_format_idc = bits.ue()?;
    let separate_colour_plane = if chroma_format_idc == 3 {
        bits.flag()?
    } else {
        false
    };
    let pic_width = bits.ue()?;
    let pic_height = bits.ue()?;
    let (crop_left, crop_right, crop_top, crop_bottom) = if bits.flag()? {
        (bits.ue()?, bits.ue()?, bits.ue()?, bits.ue()?)
    } else {
        (0, 0, 0, 0)
    };
    let (sub_width_c, sub_height_c) = if separate_colour_plane {
        (1u32, 1u32)
    } else {
        match chroma_format_idc {
            0 | 3 => (1u32, 1u32),
            1 => (2u32, 2u32),
            2 => (2u32, 1u32),
            _ => return None,
        }
    };
    let trim_x = crop_left.checked_add(crop_right)?.checked_mul(sub_width_c)?;
    let trim_y = crop_top.checked_add(crop_bottom)?.checked_mul(sub_height_c)?;
    let width = pic_width.checked_sub(trim_x)?;
    let height = pic_height.checked_sub(trim_y)?;
    if width == 0 || height == 0 {
        return None;
    }

    let signal = parse_vui_signal(&mut bits, max_sub_layers_minus1);
    Some(SpsInfo {
        width,
        height,
        signal,
    })
}

fn parse_vui_signal(bits: &mut Bits, max_sub_layers_minus1: u32) -> Option<VideoSignal> {
    bits.ue()?; // bit_depth_luma_minus8
    bits.ue()?; // bit_depth_chroma_minus8
    let log2_max_poc_lsb_minus4 = bits.ue()?;
    if log2_max_poc_lsb_minus4 > 12 {
        return None;
    }
    let ordering_present = bits.flag()?;
    let start = if ordering_present {
        0
    } else {
        max_sub_layers_minus1
    };
    for _ in start..=max_sub_layers_minus1 {
        bits.ue()?; // sps_max_dec_pic_buffering_minus1
        bits.ue()?; // sps_max_num_reorder_pics
        bits.ue()?; // sps_max_latency_increase_plus1
    }
    bits.ue()?; // log2_min_luma_coding_block_size_minus3
    bits.ue()?; // log2_diff_max_min_luma_coding_block_size
    bits.ue()?; // log2_min_luma_transform_block_size_minus2
    bits.ue()?; // log2_diff_max_min_luma_transform_block_size
    bits.ue()?; // max_transform_hierarchy_depth_inter
    bits.ue()?; // max_transform_hierarchy_depth_intra
    if bits.flag()? && bits.flag()? {
        skip_scaling_list_data(bits)?;
    }
    bits.flag()?; // amp_enabled_flag
    bits.flag()?; // sample_adaptive_offset_enabled_flag
    if bits.flag()? {
        // pcm_enabled_flag
        bits.skip(8)?; // pcm_sample_bit_depth_luma/chroma
        bits.ue()?; // log2_min_pcm_luma_coding_block_size_minus3
        bits.ue()?; // log2_diff_max_min_pcm_luma_coding_block_size
        bits.flag()?; // pcm_loop_filter_disabled_flag
    }
    let num_st_rps = bits.ue()?;
    skip_short_term_ref_pic_sets(bits, num_st_rps)?;
    if bits.flag()? {
        // long_term_ref_pics_present_flag
        let num_lt = bits.ue()?;
        if num_lt > 32 {
            return None;
        }
        let poc_bits = usize::try_from(log2_max_poc_lsb_minus4 + 4).ok()?;
        for _ in 0..num_lt {
            bits.skip(poc_bits)?;
            bits.flag()?; // used_by_curr_pic_lt_sps_flag
        }
    }
    bits.flag()?; // sps_temporal_mvp_enabled_flag
    bits.flag()?; // strong_intra_smoothing_enabled_flag
    if !bits.flag()? {
        return None; // vui_parameters_present_flag == 0
    }
    if bits.flag()? && bits.bits(8)? == 255 {
        bits.skip(32)?; // sar_width, sar_height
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
    let chroma_location = match bits.flag() {
        Some(true) => bits.ue().and_then(|v| u8::try_from(v).ok()),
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

/// Display dimensions `(width, height)` parsed from an HEVC SPS NAL unit (with its 2-byte header).
pub fn sps_dimensions(sps: &[u8]) -> Option<(u32, u32)> {
    sps_info(sps).map(|info| (info.width, info.height))
}

/// Optional VUI [`VideoSignal`] parsed from an HEVC SPS NAL unit (with its 2-byte header).
pub fn video_signal(sps: &[u8]) -> Option<VideoSignal> {
    sps_info(sps).and_then(|info| info.signal)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Writer(Vec<bool>);

    impl Writer {
        fn bits(&mut self, value: u32, count: u32) -> &mut Self {
            for shift in (0..count).rev() {
                self.0.push((value >> shift) & 1 == 1);
            }
            self
        }

        fn zeros(&mut self, count: usize) -> &mut Self {
            self.0.extend(std::iter::repeat_n(false, count));
            self
        }

        fn ue(&mut self, value: u32) -> &mut Self {
            let code = value + 1;
            let len = 32 - code.leading_zeros();
            self.bits(0, len - 1).bits(code, len)
        }

        fn sps_nal(&mut self) -> Vec<u8> {
            self.bits(1, 1);
            while !self.0.len().is_multiple_of(8) {
                self.0.push(false);
            }
            // HEVC NAL header for SPS (type 33): (33 << 1) = 0x42, temporal_id_plus1 = 1 -> 0x01.
            let mut out = vec![NAL_SPS << 1, 0x01];
            let mut zeros = 0;
            for chunk in self.0.chunks(8) {
                let byte = chunk.iter().fold(0u8, |b, bit| (b << 1) | u8::from(*bit));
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

    fn build_1080p_sps(with_bt709_vui: bool) -> Vec<u8> {
        let mut w = Writer::default();
        w.bits(0, 4) // vps_id
            .bits(0, 3) // max_sub_layers_minus1
            .bits(1, 1); // temporal_id_nesting
        // profile_tier_level (96 bits): Main profile = 1, level 120 (4.0)
        w.bits(0, 2)
            .bits(0, 1)
            .bits(1, 5)
            .zeros(32 + 48)
            .bits(120, 8);
        w.ue(0) // sps_id
            .ue(1) // chroma_format_idc = 4:2:0
            .ue(1920) // pic_width_in_luma_samples
            .ue(1088) // pic_height_in_luma_samples
            .bits(1, 1) // conformance_window_flag
            .ue(0)
            .ue(0)
            .ue(0)
            .ue(4); // bottom crop = 4 * 2 = 8 -> 1080
        w.ue(0) // bit_depth_luma_minus8
            .ue(0) // bit_depth_chroma_minus8
            .ue(4) // log2_max_poc_lsb_minus4
            .bits(0, 1) // ordering_info_present
            .ue(1)
            .ue(0)
            .ue(0)
            .ue(0)
            .ue(2)
            .ue(0)
            .ue(2)
            .ue(0)
            .ue(0)
            .bits(0, 1) // scaling_list_enabled
            .bits(0, 1) // amp
            .bits(1, 1) // sao
            .bits(0, 1) // pcm
            .ue(0) // num_short_term_ref_pic_sets
            .bits(0, 1) // long_term_ref_pics
            .bits(0, 1) // temporal_mvp
            .bits(0, 1); // strong_intra_smoothing
        if with_bt709_vui {
            w.bits(1, 1) // vui_parameters_present
                .bits(0, 1) // aspect_ratio
                .bits(0, 1) // overscan
                .bits(1, 1) // video_signal_type_present
                .bits(5, 3) // video_format
                .bits(0, 1) // full_range = false
                .bits(1, 1) // colour_description_present
                .bits(1, 8) // BT.709 primaries
                .bits(1, 8) // BT.709 transfer
                .bits(1, 8) // BT.709 matrix
                .bits(0, 1); // chroma_loc_info_present
        } else {
            w.bits(0, 1);
        }
        w.sps_nal()
    }

    #[test]
    fn hevc_nal_detection_and_parameter_set_extraction() {
        let au = [
            0, 0, 0, 1, NAL_VPS << 1, 0x01, 0xaa,
            0, 0, 0, 1, NAL_SPS << 1, 0x01, 0xbb,
            0, 0, 0, 1, NAL_PPS << 1, 0x01, 0xcc,
            0, 0, 0, 1, NAL_IDR_W_RADL << 1, 0x01, 0xdd,
        ];
        assert_eq!(nal_types(&au), [NAL_VPS, NAL_SPS, NAL_PPS, NAL_IDR_W_RADL]);
        assert!(is_keyframe(&au));
        assert!(has_parameter_sets(&au));

        let extracted = extract_parameter_sets(&au);
        assert!(has_parameter_sets(&extracted));
        assert!(!is_keyframe(&extracted));

        let trail = [0, 0, 0, 1, 1 << 1, 0x01, 0xee];
        assert!(!is_keyframe(&trail));
        assert!(!has_parameter_sets(&trail));
        assert_eq!(nal_type(&[0x42]), None);
    }

    #[test]
    fn hevc_sps_parses_cropped_1080p_and_bt709_vui() {
        let sps_vui = build_1080p_sps(true);
        let info = sps_info(&sps_vui).expect("parsed HEVC SPS");
        assert_eq!((info.width, info.height), (1920, 1080));
        assert_eq!(
            info.signal,
            Some(VideoSignal {
                full_range: false,
                primaries: Some(1),
                transfer: Some(1),
                matrix: Some(1),
                chroma_location: None,
            })
        );

        let sps_plain = build_1080p_sps(false);
        assert_eq!(sps_dimensions(&sps_plain), Some((1920, 1080)));
        assert_eq!(video_signal(&sps_plain), None);
    }
}
