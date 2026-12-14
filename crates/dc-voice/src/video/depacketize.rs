//! RTP payloads of one video source back into access units:
//! - H.264 (RFC 6184: single NAL, STAP-A, FU-A) -> Annex B
//! - H.265 / HEVC (RFC 7798: single NAL, AP 48, FU 49) -> Annex B
//! - AV1 (AOM RTP Payload Format: 1-byte Aggregation Header `Z|Y|W|N|000`) -> raw OBU temporal unit with
//!   `obu_has_size_field = 1` on all non-last OBUs and `obu_has_size_field = 0` on the final OBU so DAVE E2EE
//!   supplemental footers decrypt cleanly.
//!
//! Adapted from Serein `crates/discord-voice/src/video_receive.rs` (`Assembler`), MIT OR Apache-2.0.
//! The access units are still DAVE ciphertext here; decryption keeps the NAL / OBU structure intact.

use crate::signal::VideoCodec;

/// An access unit larger than this is a corrupt or hostile stream.
pub(crate) const MAX_FRAME_BYTES: usize = 2 * 1024 * 1024 + 64 * 1024;
const START_CODE: [u8; 4] = [0, 0, 0, 1];

pub(crate) struct Assembler {
    codec: VideoCodec,
    timestamp: u32,
    next_sequence: Option<u16>,
    frame: Vec<u8>,
    /// Assembled AV1 OBU elements for the current temporal unit (each without internal LEB128 size field).
    av1_obus: Vec<Vec<u8>>,
    /// Total bytes accumulated across `av1_obus`, bounded by [`MAX_FRAME_BYTES`].
    av1_bytes: usize,
    fragmenting: bool,
    broken: bool,
    started: bool,
    /// Loss survives frame resets until the receiver has asked for recovery.
    pub lost: bool,
}

impl Default for Assembler {
    fn default() -> Self {
        Self::new(VideoCodec::H264)
    }
}

impl Assembler {
    pub fn new(codec: VideoCodec) -> Self {
        Self {
            codec,
            timestamp: 0,
            next_sequence: None,
            frame: Vec::new(),
            av1_obus: Vec::new(),
            av1_bytes: 0,
            fragmenting: false,
            broken: false,
            started: false,
            lost: false,
        }
    }

    pub fn codec(&self) -> VideoCodec {
        self.codec
    }

    /// Feeds the next packet in sequence order. Returns the finished access unit at a marker.
    pub fn push(
        &mut self,
        sequence: u16,
        timestamp: u32,
        marker: bool,
        payload: &[u8],
    ) -> Option<Vec<u8>> {
        // Empty payloads are padding or keepalives: they use a sequence number and carry no picture.
        if payload.is_empty() {
            if self
                .next_sequence
                .is_some_and(|expected| expected != sequence)
            {
                self.broken = true;
                self.lost = true;
            }
            self.next_sequence = Some(sequence.wrapping_add(1));
            return None;
        }
        if self.started && timestamp != self.timestamp {
            // A new picture began before the previous marker: the partial one is gone.
            self.lost = true;
            self.reset_frame();
            self.timestamp = timestamp;
        }
        if !self.started {
            self.started = true;
            self.timestamp = timestamp;
        }
        if self
            .next_sequence
            .is_some_and(|expected| expected != sequence)
        {
            self.broken = true;
        }
        self.next_sequence = Some(sequence.wrapping_add(1));
        if !self.broken && self.append(payload).is_err() {
            self.broken = true;
        }
        self.lost |= self.broken;
        if !marker {
            return None;
        }
        let complete = if !self.broken && !self.fragmenting {
            match self.codec {
                VideoCodec::H264 | VideoCodec::H265 => {
                    (!self.frame.is_empty()).then(|| std::mem::take(&mut self.frame))
                }
                VideoCodec::Av1 => self.finish_av1(),
            }
        } else {
            None
        };
        self.lost |= complete.is_none();
        self.reset_frame();
        self.started = false;
        complete
    }

    fn reset_frame(&mut self) {
        self.frame.clear();
        if self.frame.capacity() > 256 * 1024 {
            self.frame = Vec::new();
        }
        self.av1_obus.clear();
        self.av1_bytes = 0;
        self.fragmenting = false;
        self.broken = false;
    }

    fn extend(&mut self, parts: &[&[u8]]) -> Result<(), ()> {
        let total: usize = parts.iter().map(|part| part.len()).sum();
        if self.frame.len() + total > MAX_FRAME_BYTES {
            return Err(());
        }
        for part in parts {
            self.frame.extend_from_slice(part);
        }
        Ok(())
    }

    fn append(&mut self, payload: &[u8]) -> Result<(), ()> {
        match self.codec {
            VideoCodec::H264 => self.append_h264(payload),
            VideoCodec::H265 => self.append_h265(payload),
            VideoCodec::Av1 => self.append_av1(payload),
        }
    }

    fn append_h264(&mut self, payload: &[u8]) -> Result<(), ()> {
        let Some(&indicator) = payload.first() else {
            return Err(());
        };
        match indicator & 0x1f {
            1..=23 => {
                if self.fragmenting {
                    return Err(());
                }
                self.extend(&[&START_CODE, payload])
            }
            24 => {
                if self.fragmenting {
                    return Err(());
                }
                let mut at = 1;
                while at < payload.len() {
                    if at + 2 > payload.len() {
                        return Err(());
                    }
                    let size = usize::from(u16::from_be_bytes([payload[at], payload[at + 1]]));
                    at += 2;
                    if size == 0 || at + size > payload.len() {
                        return Err(());
                    }
                    self.extend(&[&START_CODE, &payload[at..at + size]])?;
                    at += size;
                }
                Ok(())
            }
            28 => {
                if payload.len() < 2 {
                    return Err(());
                }
                let header = payload[1];
                let start = header & 0x80 != 0;
                let end = header & 0x40 != 0;
                if start == self.fragmenting {
                    return Err(());
                }
                if start {
                    let nal_header = (indicator & 0xe0) | (header & 0x1f);
                    self.extend(&[&START_CODE, &[nal_header], &payload[2..]])?;
                } else {
                    self.extend(&[&payload[2..]])?;
                }
                self.fragmenting = !end;
                Ok(())
            }
            _ => Err(()),
        }
    }

    /// RFC 7798: Single NAL (0..=47), Aggregation Packet AP (48), Fragmentation Unit FU (49).
    fn append_h265(&mut self, payload: &[u8]) -> Result<(), ()> {
        if payload.len() < 2 {
            return Err(());
        }
        let nal_type = (payload[0] >> 1) & 0x3f;
        match nal_type {
            0..=47 => {
                if self.fragmenting {
                    return Err(());
                }
                self.extend(&[&START_CODE, payload])
            }
            48 => {
                if self.fragmenting {
                    return Err(());
                }
                let mut at = 2;
                while at < payload.len() {
                    if at + 2 > payload.len() {
                        return Err(());
                    }
                    let size = usize::from(u16::from_be_bytes([payload[at], payload[at + 1]]));
                    at += 2;
                    if size < 2 || at + size > payload.len() {
                        return Err(());
                    }
                    self.extend(&[&START_CODE, &payload[at..at + size]])?;
                    at += size;
                }
                Ok(())
            }
            49 => {
                if payload.len() < 3 {
                    return Err(());
                }
                let fu_header = payload[2];
                let start = fu_header & 0x80 != 0;
                let end = fu_header & 0x40 != 0;
                let fu_type = fu_header & 0x3f;
                if start == self.fragmenting {
                    return Err(());
                }
                if start {
                    let nal_h0 = (payload[0] & 0x81) | (fu_type << 1);
                    let nal_h1 = payload[1];
                    self.extend(&[&START_CODE, &[nal_h0, nal_h1], &payload[3..]])?;
                } else {
                    self.extend(&[&payload[3..]])?;
                }
                self.fragmenting = !end;
                Ok(())
            }
            _ => Err(()),
        }
    }

    /// AOM RTP Payload Format for AV1 (`Z | Y | W(2) | N | 000`).
    fn append_av1(&mut self, payload: &[u8]) -> Result<(), ()> {
        let Some(&aggr) = payload.first() else {
            return Err(());
        };
        let z = (aggr & 0x80) != 0;
        let y = (aggr & 0x40) != 0;
        let w = (aggr >> 4) & 0x03;
        if z != self.fragmenting {
            return Err(());
        }
        let mut at = 1usize;
        let mut index = 0u8;
        while at < payload.len() {
            let is_last_in_pkt = if w == 0 {
                false
            } else {
                index + 1 >= w
            };
            let chunk = if is_last_in_pkt {
                let slice = &payload[at..];
                at = payload.len();
                slice
            } else {
                let (len, used) = dc_media::av1_obu::read_leb128(&payload[at..]).ok_or(())?;
                at += used;
                let len = usize::try_from(len).map_err(|_| ())?;
                if at.checked_add(len).is_none_or(|end| end > payload.len()) {
                    return Err(());
                }
                let slice = &payload[at..at + len];
                at += len;
                slice
            };
            if self.av1_bytes.saturating_add(chunk.len()) > MAX_FRAME_BYTES {
                return Err(());
            }
            self.av1_bytes += chunk.len();
            if index == 0 && z {
                let last = self.av1_obus.last_mut().ok_or(())?;
                last.extend_from_slice(chunk);
            } else {
                if chunk.is_empty() {
                    return Err(());
                }
                self.av1_obus.push(chunk.to_vec());
            }
            index = index.saturating_add(1);
            if w != 0 && index >= w {
                break;
            }
        }
        if index == 0 || (w != 0 && index != w) || at != payload.len() {
            return Err(());
        }
        self.fragmenting = y;
        Ok(())
    }

    /// Reassembles collected AV1 OBU elements into a raw OBU temporal unit matching WebRTC / `davey`:
    /// every OBU except the final one carries `obu_has_size_field = 1` + LEB128 payload size; the final OBU clears
    /// `obu_has_size_field = 0` with no size field so DAVE's trailing supplemental footer stays intact.
    fn finish_av1(&mut self) -> Option<Vec<u8>> {
        if self.av1_obus.is_empty() {
            return None;
        }
        let mut out = Vec::with_capacity(self.av1_bytes + self.av1_obus.len() * 4);
        let last_idx = self.av1_obus.len() - 1;
        for (idx, obu) in self.av1_obus.iter().enumerate() {
            let &first = obu.first()?;
            if first & 0x80 != 0 {
                return None;
            }
            let has_ext = (first & 0x04) != 0;
            let header_len = 1 + usize::from(has_ext);
            if obu.len() < header_len {
                return None;
            }
            if idx < last_idx {
                let payload = &obu[header_len..];
                out.push(first | 0x02);
                if has_ext {
                    out.push(obu[1]);
                }
                dc_media::av1_obu::write_leb128(payload.len() as u64, &mut out);
                out.extend_from_slice(payload);
            } else {
                out.push(first & !0x02);
                out.extend_from_slice(&obu[1..]);
            }
        }
        if out.len() > MAX_FRAME_BYTES {
            return None;
        }
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::video::send::packetize_codec;

    #[test]
    fn single_stap_and_fragmented_nal_units_rebuild_annex_b() {
        let mut assembler = Assembler::default();
        // Single NAL (type 1), a STAP-A of two, and a FU-A of type 5 in three parts, one access unit.
        assert_eq!(assembler.push(1, 90, false, &[0x41, 9, 9]), None);
        let mut stap = vec![0x18];
        for nal in [&[0x67u8, 1][..], &[0x68, 2, 3][..]] {
            stap.extend((nal.len() as u16).to_be_bytes());
            stap.extend(nal);
        }
        assert_eq!(assembler.push(2, 90, false, &stap), None);
        assert_eq!(assembler.push(3, 90, false, &[0x7c, 0x85, 1, 2]), None);
        assert_eq!(assembler.push(4, 90, false, &[0x7c, 0x05, 3]), None);
        let unit = assembler.push(5, 90, true, &[0x7c, 0x45, 4]).unwrap();
        let expected: Vec<u8> = [
            &[0, 0, 0, 1, 0x41, 9, 9][..],
            &[0, 0, 0, 1, 0x67, 1],
            &[0, 0, 0, 1, 0x68, 2, 3],
            &[0, 0, 0, 1, 0x65, 1, 2, 3, 4],
        ]
        .concat();
        assert_eq!(unit, expected);
        assert!(!assembler.lost);
    }

    #[test]
    fn a_gap_or_a_bad_fragment_drops_the_picture_and_flags_loss() {
        let mut assembler = Assembler::default();
        assert_eq!(assembler.push(10, 1, false, &[0x7c, 0x85, 1]), None);
        // Sequence 11 never arrived.
        assert_eq!(assembler.push(12, 1, true, &[0x7c, 0x45, 2]), None);
        assert!(assembler.lost);
        // The next picture is clean again but loss stays flagged until the caller clears it.
        let unit = assembler.push(13, 2, true, &[0x65, 7]).unwrap();
        assert_eq!(unit, [0, 0, 0, 1, 0x65, 7]);
        assert!(assembler.lost);
        assembler.lost = false;

        // A new timestamp before the marker abandons the partial picture.
        let mut assembler = Assembler::default();
        assembler.push(1, 1, false, &[0x41, 1]);
        assert_eq!(
            assembler.push(2, 2, true, &[0x41, 2]).unwrap(),
            [0, 0, 0, 1, 0x41, 2]
        );
        assert!(assembler.lost);

        // Unsupported types, truncated STAP-A and a fragment end without a start.
        for payload in [&[0x1d, 0][..], &[0x18, 0, 5, 1][..], &[0x7c, 0x45, 1][..]] {
            let mut assembler = Assembler::default();
            assert_eq!(assembler.push(1, 1, true, payload), None);
            assert!(assembler.lost);
        }
    }

    #[test]
    fn padding_keeps_the_chain_when_in_order_and_breaks_it_when_not() {
        let mut assembler = Assembler::default();
        assembler.push(1, 1, false, &[0x41, 1]);
        assert_eq!(assembler.push(2, 1, false, &[]), None);
        assert_eq!(
            assembler.push(3, 1, true, &[0x41, 2]).unwrap(),
            [0, 0, 0, 1, 0x41, 1, 0, 0, 0, 1, 0x41, 2]
        );
        assert!(!assembler.lost);
        assembler.push(4, 2, false, &[]);
        assembler.push(9, 2, false, &[]);
        assert!(assembler.lost);
    }

    #[test]
    fn h265_single_ap_and_fragmented_nals_round_trip() {
        let mut frame = Vec::new();
        // VPS (32), SPS (33), PPS (34), and a large IDR_W_RADL (19) requiring multiple FU packets.
        frame.extend_from_slice(&[0, 0, 0, 1, 32 << 1, 0x01, 0x10, 0x11]);
        frame.extend_from_slice(&[0, 0, 0, 1, 33 << 1, 0x01, 0x20, 0x21, 0x22]);
        frame.extend_from_slice(&[0, 0, 0, 1, 34 << 1, 0x01, 0x30]);
        frame.extend_from_slice(&[0, 0, 0, 1, 19 << 1, 0x01]);
        frame.extend((0..3000u32).map(|i| ((i * 31 + 7) & 0xff) as u8));

        let mut seq = 100u16;
        let packets = packetize_codec(VideoCodec::H265, &frame, 103, true, &mut seq, 90_000, 42)
            .expect("packetize H.265");
        assert!(packets.len() >= 6, "expected VPS/SPS/PPS + 3 FU packets");

        let mut assembler = Assembler::new(VideoCodec::H265);
        let mut out = None;
        for pkt in &packets {
            let s = u16::from_be_bytes([pkt.header[2], pkt.header[3]]);
            let ts = u32::from_be_bytes([pkt.header[4], pkt.header[5], pkt.header[6], pkt.header[7]]);
            let marker = pkt.header[1] & 0x80 != 0;
            assert_eq!(pkt.header[1] & 0x7f, 103);
            out = assembler.push(s, ts, marker, &pkt.payload);
        }
        assert_eq!(out.unwrap(), frame);
        assert!(!assembler.lost);

        // Also test RFC 7798 AP (type 48) received from an external peer (e.g. official Discord).
        let mut ap = vec![48 << 1, 0x01];
        for nal in [&[32 << 1, 0x01, 0xaa][..], &[33 << 1, 0x01, 0xbb, 0xcc][..]] {
            ap.extend((nal.len() as u16).to_be_bytes());
            ap.extend_from_slice(nal);
        }
        let mut ap_asm = Assembler::new(VideoCodec::H265);
        let rebuilt = ap_asm.push(1, 100, true, &ap).unwrap();
        assert_eq!(
            rebuilt,
            [0, 0, 0, 1, 32 << 1, 0x01, 0xaa, 0, 0, 0, 1, 33 << 1, 0x01, 0xbb, 0xcc]
        );
    }

    #[test]
    fn av1_packetize_and_depacketize_handles_multi_obu_fragmentation_and_w0() {
        use dc_media::av1_obu;
        // Build a temporal unit with Sequence Header + Metadata + large Frame OBU (fragmented across packets).
        let mut frame = Vec::new();
        let seq_payload = [0x01, 0x02, 0x03, 0x04, 0x05];
        frame.push((av1_obu::OBU_SEQUENCE_HEADER << 3) | 0x02);
        av1_obu::write_leb128(seq_payload.len() as u64, &mut frame);
        frame.extend_from_slice(&seq_payload);

        let meta_payload = [0x0a, 0x0b, 0x0c];
        frame.push((av1_obu::OBU_METADATA << 3) | 0x02);
        av1_obu::write_leb128(meta_payload.len() as u64, &mut frame);
        frame.extend_from_slice(&meta_payload);

        let big_payload: Vec<u8> = (0..3200u32).map(|i| ((i * 17 + 3) & 0xff) as u8).collect();
        // Final OBU unsized (as davey emits).
        frame.push(av1_obu::OBU_FRAME << 3);
        frame.extend_from_slice(&big_payload);

        let mut seq = 500u16;
        let packets = packetize_codec(VideoCodec::Av1, &frame, 101, true, &mut seq, 180_000, 77)
            .expect("packetize AV1");
        assert!(packets.len() >= 3);
        // First packet of keyframe sets N bit (bit 3).
        assert_ne!(packets[0].payload[0] & 0x08, 0);

        let mut assembler = Assembler::new(VideoCodec::Av1);
        let mut out = None;
        for pkt in &packets {
            let s = u16::from_be_bytes([pkt.header[2], pkt.header[3]]);
            let ts = u32::from_be_bytes([pkt.header[4], pkt.header[5], pkt.header[6], pkt.header[7]]);
            let marker = pkt.header[1] & 0x80 != 0;
            assert_eq!(pkt.header[1] & 0x7f, 101);
            out = assembler.push(s, ts, marker, &pkt.payload);
        }
        assert_eq!(out.unwrap(), frame);
        assert!(!assembler.lost);

        // Also test W=0 (every element carries a LEB128 size prefix, as WebRTC emits for >= 4 OBUs).
        let mut w0_pkt = vec![0x00]; // Z=0, Y=0, W=0, N=0
        for elem in [
            &[av1_obu::OBU_SEQUENCE_HEADER << 3, 1, 2][..],
            &[av1_obu::OBU_METADATA << 3, 3][..],
            &[av1_obu::OBU_FRAME_HEADER << 3, 4, 5][..],
            &[av1_obu::OBU_TILE_GROUP << 3, 6, 7, 8][..],
        ] {
            av1_obu::write_leb128(elem.len() as u64, &mut w0_pkt);
            w0_pkt.extend_from_slice(elem);
        }
        let mut w0_asm = Assembler::new(VideoCodec::Av1);
        let rebuilt = w0_asm.push(1, 900, true, &w0_pkt).unwrap();
        let parsed = av1_obu::obus(&rebuilt);
        assert_eq!(parsed.len(), 4);
        assert!(parsed[0].has_size_field);
        assert!(parsed[1].has_size_field);
        assert!(parsed[2].has_size_field);
        assert!(!parsed[3].has_size_field, "final OBU stays unsized for DAVE");
        assert_eq!(parsed[3].payload, &[6, 7, 8]);
    }

    #[test]
    fn dave_encrypt_packetize_depacketize_decrypt_round_trip_for_h264_h265_and_av1() {
        use dc_media::av1_obu;
        let (mut alice, mut bob) = super::super::loopback::pair();

        // Build representative multi-unit frames for H.264, H.265, and AV1 (large enough to fragment across MTU).
        let mut h264_frame = vec![
            0, 0, 0, 1, 0x67, 0x42, 0x00, 0x1e, 0, 0, 0, 1, 0x68, 0xce, 0, 0, 0, 1, 0x65, 0x88,
        ];
        h264_frame.extend((0..2400u32).map(|i| ((i * 29 + 11) & 0xff) as u8));

        let mut h265_frame = vec![
            0, 0, 0, 1, 32 << 1, 0x01, 0x10, 0x11, 0, 0, 0, 1, 33 << 1, 0x01, 0x20, 0x21, 0, 0, 0,
            1, 34 << 1, 0x01, 0x30, 0, 0, 0, 1, 19 << 1, 0x01,
        ];
        h265_frame.extend((0..2400u32).map(|i| ((i * 37 + 13) & 0xff) as u8));

        let mut av1_frame = Vec::new();
        av1_frame.push((av1_obu::OBU_SEQUENCE_HEADER << 3) | 0x02);
        av1_obu::write_leb128(6, &mut av1_frame);
        av1_frame.extend_from_slice(&[0x08, 0x00, 0x00, 0x00, 0x42, 0x80]);
        av1_frame.push((av1_obu::OBU_FRAME << 3) | 0x02);
        let av1_body: Vec<u8> = (0..2400u32).map(|i| ((i * 41 + 5) & 0xff) as u8).collect();
        av1_obu::write_leb128(av1_body.len() as u64, &mut av1_frame);
        av1_frame.extend_from_slice(&av1_body);

        // For AV1, davey's process_frame_av1 clears `obu_has_size_field` on the final OBU so the supplemental footer
        // appends cleanly, and decrypt returns the frame with the final OBU unsized.
        let mut expected_av1 = Vec::new();
        expected_av1.push((av1_obu::OBU_SEQUENCE_HEADER << 3) | 0x02);
        av1_obu::write_leb128(6, &mut expected_av1);
        expected_av1.extend_from_slice(&[0x08, 0x00, 0x00, 0x00, 0x42, 0x80]);
        expected_av1.push(av1_obu::OBU_FRAME << 3);
        expected_av1.extend_from_slice(&av1_body);

        for (codec, plain, expected) in [
            (VideoCodec::H264, h264_frame.clone(), h264_frame),
            (VideoCodec::H265, h265_frame.clone(), h265_frame),
            (VideoCodec::Av1, av1_frame, expected_av1),
        ] {
            let encrypted = alice
                .encrypt(davey::MediaType::VIDEO, codec.to_davey(), &plain)
                .expect("real DAVE encrypt")
                .into_owned();
            let mut seq = 1u16;
            let pkts = packetize_codec(codec, &encrypted, 101, true, &mut seq, 90_000, 10)
                .expect("packetize");
            assert!(pkts.len() >= 2, "{codec:?} should fragment across MTU");

            let mut asm = Assembler::new(codec);
            let mut assembled = None;
            for pkt in &pkts {
                let s = u16::from_be_bytes([pkt.header[2], pkt.header[3]]);
                let ts =
                    u32::from_be_bytes([pkt.header[4], pkt.header[5], pkt.header[6], pkt.header[7]]);
                let m = pkt.header[1] & 0x80 != 0;
                assembled = asm.push(s, ts, m, &pkt.payload);
            }
            let assembled = assembled.expect("reassembled frame");
            assert_eq!(
                assembled, encrypted,
                "{codec:?} DAVE ciphertext must survive RTP packetize+depacketize byte-for-byte"
            );

            let decrypted = bob
                .decrypt(1, davey::MediaType::VIDEO, &assembled)
                .expect("real DAVE decrypt");
            assert_eq!(
                decrypted, expected,
                "{codec:?} DAVE decrypted plaintext must match original frame"
            );
        }
    }
}
