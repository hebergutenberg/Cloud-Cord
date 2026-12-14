//! AV1 Open Bitstream Unit (OBU) inspection shared by the encoders, live decoder, and RTP packetizer.

use crate::h264::VideoSignal;
use std::borrow::Cow;

/// AV1 OBU types (AV1 Bitstream & Decoding Process Specification §6.2.2).
pub const OBU_SEQUENCE_HEADER: u8 = 1;
pub const OBU_TEMPORAL_DELIMITER: u8 = 2;
pub const OBU_FRAME_HEADER: u8 = 3;
pub const OBU_TILE_GROUP: u8 = 4;
pub const OBU_METADATA: u8 = 5;
pub const OBU_FRAME: u8 = 6;
pub const OBU_REDUNDANT_FRAME_HEADER: u8 = 7;
pub const OBU_TILE_LIST: u8 = 8;
pub const OBU_PADDING: u8 = 15;

/// Reads an unsigned LEB128 integer (up to 8 bytes, AV1 §4.10.5).
pub fn read_leb128(data: &[u8]) -> Option<(u64, usize)> {
    let mut value = 0u64;
    for (i, &byte) in data.iter().take(8).enumerate() {
        value |= u64::from(byte & 0x7f) << (i * 7);
        if byte & 0x80 == 0 {
            return (value < (1u64 << 32)).then_some((value, i + 1));
        }
    }
    None
}

/// Encodes `value` as an unsigned LEB128 integer into `out`.
pub fn write_leb128(mut value: u64, out: &mut Vec<u8>) {
    loop {
        let mut byte = (value & 0x7f) as u8;
        value >>= 7;
        if value != 0 {
            byte |= 0x80;
        }
        out.push(byte);
        if value == 0 {
            break;
        }
    }
}

/// One parsed OBU inside a raw AV1 temporal unit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Obu<'a> {
    pub obu_type: u8,
    pub extension: Option<u8>,
    pub has_size_field: bool,
    /// Full slice of this OBU in the input buffer (header + optional extension + optional size + payload).
    pub raw: &'a [u8],
    /// Payload bytes after the OBU header, optional extension byte, and optional LEB128 size field.
    pub payload: &'a [u8],
}

/// Walks the OBUs in an AV1 temporal unit. Supports both sized OBUs (`obu_has_size_field == 1`) and a trailing
/// unsized OBU (`obu_has_size_field == 0`, used by WebRTC RTP and DAVE E2EE).
pub fn obus(data: &[u8]) -> Vec<Obu<'_>> {
    let mut out = Vec::new();
    let mut at = 0;
    while at < data.len() {
        let header = data[at];
        if header & 0x80 != 0 {
            // obu_forbidden_bit must be 0.
            break;
        }
        let obu_type = (header >> 3) & 0x0f;
        let has_extension = (header & 0x04) != 0;
        let has_size_field = (header & 0x02) != 0;
        let mut pos = at + 1;
        let extension = if has_extension {
            let Some(&ext) = data.get(pos) else {
                break;
            };
            pos += 1;
            Some(ext)
        } else {
            None
        };
        let payload_len = if has_size_field {
            let Some((len, used)) = read_leb128(&data[pos..]) else {
                break;
            };
            pos += used;
            let Ok(len) = usize::try_from(len) else {
                break;
            };
            if pos.checked_add(len).is_none_or(|end| end > data.len()) {
                break;
            }
            len
        } else {
            data.len() - pos
        };
        let end = pos + payload_len;
        out.push(Obu {
            obu_type,
            extension,
            has_size_field,
            raw: &data[at..end],
            payload: &data[pos..end],
        });
        at = end;
        if !has_size_field {
            break;
        }
    }
    out
}

/// Whether the temporal unit carries an `OBU_SEQUENCE_HEADER`.
pub fn has_sequence_header(data: &[u8]) -> bool {
    obus(data)
        .iter()
        .any(|obu| obu.obu_type == OBU_SEQUENCE_HEADER)
}

/// Extracts the first `OBU_SEQUENCE_HEADER` from `data` with `obu_has_size_field = 1` so it can be prepended safely
/// in front of another OBU stream.
pub fn extract_sequence_header(data: &[u8]) -> Vec<u8> {
    let Some(seq) = obus(data)
        .into_iter()
        .find(|obu| obu.obu_type == OBU_SEQUENCE_HEADER)
    else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(seq.payload.len() + 6);
    write_sized_obu(&seq, &mut out);
    out
}

fn write_sized_obu(obu: &Obu<'_>, out: &mut Vec<u8>) {
    let mut header = (obu.obu_type << 3) | 0x02; // obu_has_size_field = 1
    if obu.extension.is_some() {
        header |= 0x04;
    }
    out.push(header);
    if let Some(ext) = obu.extension {
        out.push(ext);
    }
    write_leb128(obu.payload.len() as u64, out);
    out.extend_from_slice(obu.payload);
}

/// Ensures every OBU in `data` carries `obu_has_size_field = 1` + LEB128 size.
///
/// RTP depacketized / DAVE-decrypted AV1 temporal units clear `obu_has_size_field` on the final OBU; Windows Media
/// Foundation's `AV1VideoExtension` decoder expects sized OBUs. Borrows `data` without copying when already sized.
pub fn ensure_sized_obus(data: &[u8]) -> Cow<'_, [u8]> {
    let units = obus(data);
    if units.is_empty() || units.iter().all(|obu| obu.has_size_field) {
        return Cow::Borrowed(data);
    }
    let mut out = Vec::with_capacity(data.len() + 8);
    for obu in &units {
        if obu.has_size_field {
            out.extend_from_slice(obu.raw);
        } else {
            write_sized_obu(obu, &mut out);
        }
    }
    Cow::Owned(out)
}

/// Whether the temporal unit carries an AV1 `KEY_FRAME` (`frame_type == 0`, `show_existing_frame == 0`).
pub fn is_keyframe(data: &[u8]) -> bool {
    let units = obus(data);
    let reduced_still = units
        .iter()
        .find(|obu| obu.obu_type == OBU_SEQUENCE_HEADER)
        .and_then(|seq| sequence_header_info(seq.payload))
        .is_some_and(|info| info.reduced_still_picture_header);
    for obu in units {
        if matches!(obu.obu_type, OBU_FRAME_HEADER | OBU_FRAME) {
            if reduced_still {
                return true;
            }
            if let Some(&first) = obu.payload.first() {
                let show_existing_frame = (first >> 7) & 1;
                let frame_type = (first >> 5) & 0x03;
                if show_existing_frame == 0 && frame_type == 0 {
                    return true;
                }
            }
        }
    }
    false
}

/// Parsed fields of an AV1 `OBU_SEQUENCE_HEADER` payload.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SequenceHeaderInfo {
    pub width: u32,
    pub height: u32,
    pub reduced_still_picture_header: bool,
    pub signal: Option<VideoSignal>,
}

struct Bits<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Bits<'a> {
    fn new(data: &'a [u8]) -> Self {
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

    fn uvlc(&mut self) -> Option<u32> {
        let mut leading_zeros = 0u32;
        while self.bit()? == 0 {
            leading_zeros += 1;
            if leading_zeros >= 32 {
                return Some(u32::MAX);
            }
        }
        let read = self.bits(leading_zeros)?;
        Some(read + (1u32 << leading_zeros) - 1)
    }
}

/// Parses max frame dimensions and optional colour metadata from an `OBU_SEQUENCE_HEADER` payload (AV1 §5.5.1).
pub fn sequence_header_info(payload: &[u8]) -> Option<SequenceHeaderInfo> {
    let mut bits = Bits::new(payload);
    let seq_profile = bits.bits(3)?;
    bits.flag()?; // still_picture
    let reduced_still_picture_header = bits.flag()?;
    if reduced_still_picture_header {
        bits.bits(5)?; // seq_level_idx[0]
    } else {
        let timing_info_present_flag = bits.flag()?;
        let mut decoder_model_info_present = false;
        let mut buffer_delay_length_minus_1 = 0u32;
        if timing_info_present_flag {
            bits.skip(32 + 32)?; // num_units_in_display_tick, time_scale
            if bits.flag()? {
                // equal_picture_interval
                bits.uvlc()?; // num_ticks_per_picture_minus_1
            }
            decoder_model_info_present = bits.flag()?;
            if decoder_model_info_present {
                buffer_delay_length_minus_1 = bits.bits(5)?;
                bits.skip(32 + 5 + 5)?;
            }
        }
        let initial_display_delay_present = bits.flag()?;
        let operating_points_cnt_minus_1 = bits.bits(5)?;
        for _ in 0..=operating_points_cnt_minus_1 {
            bits.skip(12)?; // operating_point_idc
            let seq_level_idx = bits.bits(5)?;
            if seq_level_idx > 7 {
                bits.flag()?; // seq_tier
            }
            if decoder_model_info_present && bits.flag()? {
                let n = usize::try_from(buffer_delay_length_minus_1 + 1).ok()?;
                bits.skip(n * 2 + 1)?;
            }
            if initial_display_delay_present && bits.flag()? {
                bits.skip(4)?;
            }
        }
    }
    let frame_width_bits_minus_1 = bits.bits(4)?;
    let frame_height_bits_minus_1 = bits.bits(4)?;
    let width = bits.bits(frame_width_bits_minus_1 + 1)?.checked_add(1)?;
    let height = bits.bits(frame_height_bits_minus_1 + 1)?.checked_add(1)?;

    let signal = parse_color_config(&mut bits, seq_profile, reduced_still_picture_header);
    Some(SequenceHeaderInfo {
        width,
        height,
        reduced_still_picture_header,
        signal,
    })
}

fn parse_color_config(
    bits: &mut Bits<'_>,
    seq_profile: u32,
    reduced_still_picture_header: bool,
) -> Option<VideoSignal> {
    if !reduced_still_picture_header && bits.flag()? {
        // frame_id_numbers_present_flag
        bits.skip(4 + 3)?;
    }
    bits.flag()?; // use_128x128_superblock
    bits.flag()?; // enable_filter_intra
    bits.flag()?; // enable_intra_edge_filter
    if !reduced_still_picture_header {
        bits.flag()?; // enable_interintra_compound
        bits.flag()?; // enable_masked_compound
        bits.flag()?; // enable_warped_motion
        bits.flag()?; // enable_dual_filter
        let enable_order_hint = bits.flag()?;
        if enable_order_hint {
            bits.flag()?; // enable_jnt_comp
            bits.flag()?; // enable_ref_frame_mvs
        }
        let seq_choose_screen_content_tools = bits.flag()?;
        let seq_force_screen_content_tools = if seq_choose_screen_content_tools {
            2
        } else {
            bits.bit()?
        };
        if seq_force_screen_content_tools > 0 && !bits.flag()? {
            bits.flag()?; // seq_force_integer_mv
        }
        if enable_order_hint {
            bits.bits(3)?; // order_hint_bits_minus_1
        }
    }
    bits.flag()?; // enable_superres
    bits.flag()?; // enable_cdef
    bits.flag()?; // enable_restoration

    // color_config() (AV1 §5.5.2)
    let high_bitdepth = bits.flag()?;
    if seq_profile == 2 && high_bitdepth {
        bits.flag()?; // twelve_bit
    }
    let mono_chrome = if seq_profile == 1 { false } else { bits.flag()? };
    let color_description_present = bits.flag()?;
    let (primaries, transfer, matrix) = if color_description_present {
        (
            bits.bits(8)? as u8,
            bits.bits(8)? as u8,
            bits.bits(8)? as u8,
        )
    } else {
        (2, 2, 2) // Unspecified
    };
    if mono_chrome {
        let full_range = bits.flag()?;
        return Some(VideoSignal {
            full_range,
            primaries: color_description_present.then_some(primaries),
            transfer: color_description_present.then_some(transfer),
            matrix: color_description_present.then_some(matrix),
            chroma_location: None,
        });
    }
    if primaries == 1 && transfer == 13 && matrix == 0 {
        return Some(VideoSignal {
            full_range: true,
            primaries: Some(1),
            transfer: Some(13),
            matrix: Some(0),
            chroma_location: None,
        });
    }
    let full_range = bits.flag()?;
    let (subsampling_x, subsampling_y) = if seq_profile == 0 {
        (1u32, 1u32)
    } else if seq_profile == 1 {
        (0u32, 0u32)
    } else if !high_bitdepth {
        (1u32, 0u32)
    } else {
        let sx = bits.bit()?;
        let sy = if sx == 1 { bits.bit()? } else { 0 };
        (sx, sy)
    };
    let chroma_location = if subsampling_x == 1 && subsampling_y == 1 {
        let pos = bits.bits(2)? as u8;
        // AV1 CSP_COLOCATED (2) corresponds to H.264/HEVC chroma_loc 0; CSP_VERTICAL (1) corresponds to 0;
        // CSP_UNKNOWN (0) leaves chroma_location unspecified.
        match pos {
            1 | 2 => Some(0),
            _ => None,
        }
    } else {
        None
    };
    Some(VideoSignal {
        full_range,
        primaries: color_description_present.then_some(primaries),
        transfer: color_description_present.then_some(transfer),
        matrix: color_description_present.then_some(matrix),
        chroma_location,
    })
}

/// Frame dimensions `(width, height)` extracted from an AV1 temporal unit's `OBU_SEQUENCE_HEADER`.
pub fn frame_dimensions(data: &[u8]) -> Option<(u32, u32)> {
    obus(data)
        .into_iter()
        .find(|obu| obu.obu_type == OBU_SEQUENCE_HEADER)
        .and_then(|seq| sequence_header_info(seq.payload))
        .map(|info| (info.width, info.height))
}

/// Optional [`VideoSignal`] extracted from an AV1 temporal unit's `OBU_SEQUENCE_HEADER`.
pub fn video_signal(data: &[u8]) -> Option<VideoSignal> {
    obus(data)
        .into_iter()
        .find(|obu| obu.obu_type == OBU_SEQUENCE_HEADER)
        .and_then(|seq| sequence_header_info(seq.payload))
        .and_then(|info| info.signal)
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

        fn finish(mut self) -> Vec<u8> {
            while !self.0.len().is_multiple_of(8) {
                self.0.push(false);
            }
            self.0
                .chunks(8)
                .map(|c| c.iter().fold(0u8, |b, bit| (b << 1) | u8::from(*bit)))
                .collect()
        }
    }

    fn build_seq_header_payload(width: u32, height: u32, bt709: bool) -> Vec<u8> {
        let mut w = Writer::default();
        w.bits(0, 3) // seq_profile = Main (0)
            .bits(0, 1) // still_picture
            .bits(0, 1) // reduced_still_picture_header
            .bits(0, 1) // timing_info_present
            .bits(0, 1) // initial_display_delay_present
            .bits(0, 5) // operating_points_cnt_minus_1 = 0
            .bits(0, 12) // operating_point_idc
            .bits(4, 5) // seq_level_idx = 4 (3.0)
            .bits(10, 4) // frame_width_bits_minus_1 = 10 -> 11 bits
            .bits(10, 4) // frame_height_bits_minus_1 = 10 -> 11 bits
            .bits(width - 1, 11)
            .bits(height - 1, 11)
            .bits(0, 1) // frame_id_numbers_present
            .bits(0, 1) // use_128x128_superblock
            .bits(1, 1) // enable_filter_intra
            .bits(1, 1) // enable_intra_edge_filter
            .bits(0, 1) // interintra
            .bits(0, 1) // masked_compound
            .bits(0, 1) // warped_motion
            .bits(0, 1) // dual_filter
            .bits(0, 1) // enable_order_hint
            .bits(1, 1) // seq_choose_screen_content_tools
            .bits(1, 1) // seq_choose_integer_mv
            .bits(0, 1) // enable_superres
            .bits(1, 1) // enable_cdef
            .bits(0, 1) // enable_restoration
            .bits(0, 1) // high_bitdepth
            .bits(0, 1); // mono_chrome
        if bt709 {
            w.bits(1, 1) // color_description_present
                .bits(1, 8) // primaries BT.709
                .bits(1, 8) // transfer BT.709
                .bits(1, 8) // matrix BT.709
                .bits(0, 1) // full_range = false
                .bits(0, 2); // chroma_sample_position = CSP_UNKNOWN
        } else {
            w.bits(0, 1).bits(0, 1).bits(0, 2);
        }
        w.finish()
    }

    #[test]
    fn leb128_round_trip() {
        for v in [0u64, 1, 127, 128, 16_383, 16_384, 1_048_575] {
            let mut buf = Vec::new();
            write_leb128(v, &mut buf);
            assert_eq!(read_leb128(&buf), Some((v, buf.len())));
        }
    }

    #[test]
    fn obu_walk_keyframe_and_ensure_sized_obus() {
        let seq_payload = build_seq_header_payload(1920, 1080, true);
        let mut tu = Vec::new();
        // Sized sequence header OBU
        tu.push((OBU_SEQUENCE_HEADER << 3) | 0x02);
        write_leb128(seq_payload.len() as u64, &mut tu);
        tu.extend_from_slice(&seq_payload);
        // Trailing unsized KEY_FRAME OBU (show_existing_frame=0, frame_type=0 -> top 3 bits = 000)
        tu.push(OBU_FRAME << 3);
        tu.extend_from_slice(&[0x00, 0x11, 0x22, 0x33]);

        let parsed = obus(&tu);
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].obu_type, OBU_SEQUENCE_HEADER);
        assert!(parsed[0].has_size_field);
        assert_eq!(parsed[1].obu_type, OBU_FRAME);
        assert!(!parsed[1].has_size_field);
        assert_eq!(parsed[1].payload, &[0x00, 0x11, 0x22, 0x33]);
        assert!(has_sequence_header(&tu));
        assert!(is_keyframe(&tu));
        assert_eq!(frame_dimensions(&tu), Some((1920, 1080)));
        assert_eq!(
            video_signal(&tu),
            Some(VideoSignal {
                full_range: false,
                primaries: Some(1),
                transfer: Some(1),
                matrix: Some(1),
                chroma_location: None,
            })
        );

        // ensure_sized_obus adds size field to trailing unsized OBU; second call borrows zero-copy.
        let sized = ensure_sized_obus(&tu);
        assert!(matches!(sized, Cow::Owned(_)));
        assert!(obus(&sized).iter().all(|o| o.has_size_field));
        assert!(matches!(ensure_sized_obus(&sized), Cow::Borrowed(_)));

        // Inter frame (show_existing_frame=0, frame_type=1 -> 0b0010_0000 = 0x20)
        let inter = [OBU_FRAME << 3, 0x20, 0xaa, 0xbb];
        assert!(!is_keyframe(&inter));
        assert!(!has_sequence_header(&inter));
    }
}
