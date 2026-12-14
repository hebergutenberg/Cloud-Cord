//! Adapted from Serein `crates/discord-voice/src/video_sps.rs` (MIT OR Apache-2.0).
//! Normalize SPS before DAVE so WebRTC's receive-side VUI rewrite preserves authentication.
//! H.264 sections 7.3.2.1 and E.1; WebRTC common_video/h264/sps_vui_rewriter.cc.
use std::borrow::Cow;

const INVALID: &str = "Invalid H264 sequence parameter set";
const MAX_FRAME: usize = 2 * 1024 * 1024;
const MAX_SPS: usize = 4096;

pub(crate) fn normalize(frame: &[u8]) -> Result<Cow<'_, [u8]>, &'static str> {
    if frame.len() > MAX_FRAME {
        return Err(INVALID);
    }
    let mut starts = Vec::new();
    let mut at = 0;
    while at + 3 <= frame.len() {
        let size = if frame[at..].starts_with(&[0, 0, 0, 1]) {
            4
        } else if frame[at..].starts_with(&[0, 0, 1]) {
            3
        } else {
            at += 1;
            continue;
        };
        if starts.len() == 2048 {
            return Err(INVALID);
        }
        starts.push((at, at + size));
        at += size;
    }
    if starts.first().is_none_or(|&(start, _)| start != 0) {
        return Err(INVALID);
    }
    let mut output = Vec::new();
    let mut copied = 0;
    for (index, &(_, start)) in starts.iter().enumerate() {
        let end = starts
            .get(index + 1)
            .map_or(frame.len(), |&(start, _)| start);
        let nal = &frame[start..end];
        if nal.is_empty() || nal[0] & 0x80 != 0 || !(1..=23).contains(&(nal[0] & 31)) {
            return Err(INVALID);
        }
        if nal[0] & 31 == 7
            && let Some(rewritten) = rewrite(&nal[1..])?
        {
            output.extend_from_slice(&frame[copied..start + 1]);
            output.extend_from_slice(&rewritten);
            copied = end;
            if output.len() > MAX_FRAME {
                return Err(INVALID);
            }
        }
    }
    if copied == 0 {
        Ok(Cow::Borrowed(frame))
    } else {
        output.extend_from_slice(&frame[copied..]);
        if output.len() > MAX_FRAME {
            return Err(INVALID);
        }
        Ok(Cow::Owned(output))
    }
}

struct Bits {
    data: Vec<bool>,
    at: usize,
}
impl Bits {
    fn read(&mut self, count: usize) -> Result<u32, &'static str> {
        if count > 32 || count > self.data.len().saturating_sub(self.at) {
            return Err(INVALID);
        }
        let mut value = 0;
        for _ in 0..count {
            value = (value << 1) | u32::from(self.data[self.at]);
            self.at += 1;
        }
        Ok(value)
    }
    fn flag(&mut self) -> Result<bool, &'static str> {
        Ok(self.read(1)? != 0)
    }
    fn ue(&mut self) -> Result<u32, &'static str> {
        let mut zeros = 0;
        while !self.flag()? {
            zeros += 1;
            if zeros > 31 {
                return Err(INVALID);
            }
        }
        Ok(((1u32 << zeros) - 1) + self.read(zeros)?)
    }
    fn se(&mut self) -> Result<i64, &'static str> {
        let code = i64::from(self.ue()?);
        Ok(if code & 1 == 0 {
            -(code / 2)
        } else {
            (code + 1) / 2
        })
    }
    fn hrd(&mut self) -> Result<(), &'static str> {
        let count = self.ue()?;
        if count > 31 {
            return Err(INVALID);
        }
        self.read(8)?;
        for _ in 0..=count {
            self.ue()?;
            self.ue()?;
            self.read(1)?;
        }
        self.read(20)?;
        Ok(())
    }
}

fn ue(bits: &mut Vec<bool>, value: u32) {
    let code = u64::from(value) + 1;
    let width = 64 - code.leading_zeros();
    bits.extend(std::iter::repeat_n(false, width as usize - 1));
    bits.extend((0..width).rev().map(|shift| code & (1 << shift) != 0));
}

fn rewrite(escaped: &[u8]) -> Result<Option<Vec<u8>>, &'static str> {
    if escaped.is_empty() || escaped.len() > MAX_SPS {
        return Err(INVALID);
    }
    let mut bytes = Vec::with_capacity(escaped.len());
    let mut zeros = 0;
    for (index, &byte) in escaped.iter().enumerate() {
        if zeros == 2 && byte == 3 {
            if escaped.get(index + 1).is_none_or(|&next| next > 3) {
                return Err(INVALID);
            }
            zeros = 0;
            continue;
        }
        bytes.push(byte);
        zeros = if byte == 0 { zeros + 1 } else { 0 };
    }
    let mut bits = Bits {
        data: bytes
            .iter()
            .flat_map(|byte| (0..8).rev().map(move |bit| byte & (1 << bit) != 0))
            .collect(),
        at: 0,
    };
    // Exclude rbsp_stop_one_bit and padding from the parser's readable input.
    let stop = bits.data.iter().rposition(|&bit| bit).ok_or(INVALID)?;
    bits.data.truncate(stop);
    let profile = bits.read(8)?;
    bits.read(16)?;
    if bits.ue()? > 31 {
        return Err(INVALID);
    }
    if matches!(
        profile,
        100 | 110 | 122 | 244 | 44 | 83 | 86 | 118 | 128 | 138 | 139 | 134 | 135
    ) {
        let chroma = bits.ue()?;
        if chroma > 3 {
            return Err(INVALID);
        }
        if chroma == 3 {
            bits.read(1)?;
        }
        if bits.ue()? > 6 || bits.ue()? > 6 {
            return Err(INVALID);
        }
        bits.read(1)?;
        if bits.flag()? {
            for index in 0..if chroma == 3 { 12 } else { 8 } {
                if bits.flag()? {
                    let mut last = 8i64;
                    let mut next = 8i64;
                    for _ in 0..if index < 6 { 16 } else { 64 } {
                        if next != 0 {
                            next = (last + bits.se()?).rem_euclid(256);
                        }
                        if next != 0 {
                            last = next;
                        }
                    }
                }
            }
        }
    } else if !matches!(profile, 66 | 77 | 88) {
        return Err(INVALID);
    }
    if bits.ue()? > 12 {
        return Err(INVALID);
    }
    match bits.ue()? {
        0 => {
            if bits.ue()? > 12 {
                return Err(INVALID);
            }
        }
        1 => {
            bits.read(1)?;
            bits.se()?;
            bits.se()?;
            let cycle = bits.ue()?;
            if cycle > 255 {
                return Err(INVALID);
            }
            for _ in 0..cycle {
                bits.se()?;
            }
        }
        2 => {}
        _ => return Err(INVALID),
    }
    let refs = bits.ue()?;
    if refs > 16 {
        return Err(INVALID);
    }
    bits.read(1)?;
    bits.ue()?;
    bits.ue()?;
    if !bits.flag()? {
        bits.read(1)?;
    }
    bits.read(1)?;
    if bits.flag()? {
        for _ in 0..4 {
            bits.ue()?;
        }
    }
    let mut start = bits.at;
    let mut replacement = vec![true];
    if bits.flag()? {
        if bits.flag()? && bits.read(8)? == 255 {
            bits.read(32)?;
        }
        if bits.flag()? {
            bits.read(1)?;
        }
        if bits.flag()? {
            bits.read(4)?;
            if bits.flag()? {
                bits.read(24)?;
            }
        }
        if bits.flag()? {
            bits.ue()?;
            bits.ue()?;
        }
        if bits.flag()? {
            bits.read(32)?;
            bits.read(32)?;
            bits.read(1)?;
        }
        let nal_hrd = bits.flag()?;
        if nal_hrd {
            bits.hrd()?;
        }
        let vcl_hrd = bits.flag()?;
        if vcl_hrd {
            bits.hrd()?;
        }
        if nal_hrd || vcl_hrd {
            bits.read(1)?;
        }
        bits.read(1)?;
        start = bits.at;
        if bits.flag()? {
            bits.read(1)?;
            for _ in 0..4 {
                bits.ue()?;
            }
            let values_start = bits.at;
            let reorder = bits.ue()?;
            let buffering = bits.ue()?;
            if bits.at != bits.data.len() {
                return Err(INVALID);
            }
            if reorder == 0 && buffering <= refs {
                return Ok(None);
            }
            start = values_start;
            replacement.clear();
            ue(&mut replacement, 0);
            ue(&mut replacement, refs);
        } else {
            restrictions(&mut replacement, refs);
        }
    } else {
        replacement.extend([false; 8]);
        replacement.push(true);
        restrictions(&mut replacement, refs);
    }
    if bits.at != bits.data.len() {
        return Err(INVALID);
    }
    bits.data.truncate(start);
    bits.data.extend(replacement);
    bits.data.push(true);
    let mut result = Vec::new();
    zeros = 0;
    for chunk in bits.data.chunks(8) {
        let byte = chunk
            .iter()
            .enumerate()
            .fold(0, |value, (i, &bit)| value | (u8::from(bit) << (7 - i)));
        if zeros == 2 && byte <= 3 {
            result.push(3);
            zeros = 0;
        }
        result.push(byte);
        zeros = if byte == 0 { zeros + 1 } else { 0 };
    }
    Ok(Some(result))
}

fn restrictions(bits: &mut Vec<bool>, refs: u32) {
    bits.push(true); // motion_vectors_over_pic_boundaries_flag
    for value in [2, 1, 16, 16, 0, refs] {
        ue(bits, value);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_without_an_sps_passes_through_untouched() {
        let frame = [0, 0, 0, 1, 0x41, 0x9a, 0x00, 0x10];
        assert!(matches!(normalize(&frame), Ok(Cow::Borrowed(_))));
    }

    #[test]
    fn data_that_is_not_annex_b_is_refused() {
        assert!(normalize(&[1, 2, 3, 4, 5]).is_err());
        assert!(
            normalize(&[0, 0, 0, 1, 0xff, 1]).is_err(),
            "forbidden bit set"
        );
        assert!(normalize(&vec![0u8; MAX_FRAME + 1]).is_err());
    }

    #[test]
    fn an_encoders_own_sps_normalizes_to_a_stable_form() {
        let mut generator = dc_media::synthetic::Generator::new(320, 180, 5, 150_000).unwrap();
        let frame = generator.next(false).unwrap().unwrap();
        let once = normalize(&frame.data).unwrap().into_owned();
        let twice = normalize(&once).unwrap().into_owned();
        assert_eq!(once, twice, "normalizing twice changes nothing");
        // The colour description the encoder writes survives the rewrite.
        let signal = |unit: &[u8]| {
            dc_media::h264::nals(unit)
                .find(|nal| nal[0] & 31 == dc_media::h264::NAL_SPS)
                .and_then(dc_media::h264::video_signal)
        };
        assert!(signal(&frame.data).is_some_and(|signal| signal.matrix.is_some()));
        assert_eq!(signal(&once), signal(&frame.data));
    }

    #[test]
    fn a_hardware_encoders_colour_description_survives_the_rewrite() {
        // The SPS of a Media Foundation GPU encoder at 2560x1440 with the share's colour attributes (BT.601 matrix 5,
        // limited range, BT.709 primaries and transfer), as the quality measurement printed it.
        let sps: Vec<u8> = (0..54)
            .step_by(2)
            .map(|at| {
                u8::from_str_radix(
                    &"674d403395a00a002d6c05a808082a000007d00003a9801e385540"[at..at + 2],
                    16,
                )
                .unwrap()
            })
            .collect();
        let mut unit = vec![0, 0, 0, 1];
        unit.extend(&sps);
        unit.extend([0, 0, 0, 1, 0x68, 0xee, 0x3c, 0x80]);
        let before = dc_media::h264::video_signal(&sps).unwrap();
        assert_eq!((before.matrix, before.full_range), (Some(5), false));
        let once = normalize(&unit).unwrap().into_owned();
        let twice = normalize(&once).unwrap().into_owned();
        assert_eq!(once, twice);
        let after = dc_media::h264::nals(&once)
            .find(|nal| nal[0] & 31 == dc_media::h264::NAL_SPS)
            .and_then(dc_media::h264::video_signal);
        assert_eq!(after, Some(before));
    }
}
