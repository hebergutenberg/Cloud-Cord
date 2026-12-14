//! A soundboard upload as the official client prepares it (module 903259): the decoded file cut to the chosen range
//! (`Yo`), encoded to Opus and written to an Ogg file by its own small muxer (`c` and class `l`).
//!
//! The muxer is ported byte for byte: pre-skip 0, serial bytes `0,0,0,1`, an `OpusTags` page with an empty vendor and
//! no comments, one packet per page and an empty end-of-stream page. The granule of each packet is its duration in
//! samples at the buffer's rate. The encoder itself is the browser's WebCodecs `AudioEncoder` configured with only
//! `{codec: "opus", sampleRate, numberOfChannels}`, so its bit rate, frame size and application are the browser's
//! defaults and are not in the snapshot; this port uses 48 kHz, 20 ms frames, `Application::Audio` and the automatic
//! bit rate.

use crate::sound::{Decoded, render};
use opus2::{Application, Bitrate, Channels, Encoder};

/// Opus runs at 48 kHz; the buffer is brought to that rate before it is cut and encoded.
pub const RATE: u32 = 48_000;
/// 20 ms at 48 kHz.
const FRAME: usize = 960;
/// The longest Opus packet.
const MAX_PACKET: usize = 1275;

/// `u` of module 903259: the Ogg page checksum table (polynomial 0x04C11DB7).
fn crc_table() -> &'static [u32; 256] {
    static TABLE: std::sync::OnceLock<[u32; 256]> = std::sync::OnceLock::new();
    TABLE.get_or_init(|| {
        let mut table = [0u32; 256];
        for (index, slot) in table.iter_mut().enumerate() {
            let mut value = (index as u32) << 24;
            for _ in 0..8 {
                value = if value & 0x8000_0000 != 0 {
                    0x04c1_1db7 ^ (value << 1)
                } else {
                    value << 1
                };
            }
            *slot = value;
        }
        table
    })
}

/// `reduce((e, t) => e << 8 >>> 0 ^ u[e >>> 24 ^ t], 0)`.
fn crc(bytes: &[u8]) -> u32 {
    let table = crc_table();
    bytes.iter().fold(0u32, |sum, byte| {
        (sum << 8) ^ table[((sum >> 24) as u8 ^ byte) as usize]
    })
}

/// Page kinds `addPage` writes in the header-type byte.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PageKind {
    Continuation = 0,
    Begin = 2,
    End = 4,
}

/// Class `l`: appends pages to one buffer, numbering them from 0.
#[derive(Default)]
pub struct OggWriter {
    buffer: Vec<u8>,
    sequence: u32,
}

impl OggWriter {
    /// `addPage`: at most 255 segments of at most 255 bytes, 65307 bytes in all.
    pub fn add_page(
        &mut self,
        kind: PageKind,
        granule: u32,
        segments: &[&[u8]],
    ) -> Result<(), &'static str> {
        if segments.len() > 255 {
            return Err("Too many segments");
        }
        if segments.iter().any(|segment| segment.len() > 255) {
            return Err("Segment too large");
        }
        let size = 27 + segments.len() + segments.iter().map(|s| s.len()).sum::<usize>();
        if size > 65_307 {
            return Err("Page too large");
        }
        let start = self.buffer.len();
        self.buffer.extend_from_slice(b"OggS");
        self.buffer.push(0);
        self.buffer.push(kind as u8);
        // Only the low 32 bits of the granule are written; the high four bytes are zero.
        self.buffer.extend_from_slice(&granule.to_le_bytes());
        self.buffer.extend_from_slice(&[0, 0, 0, 0]);
        self.buffer.extend_from_slice(&[0, 0, 0, 1]);
        self.buffer.extend_from_slice(&self.sequence.to_le_bytes());
        let checksum_at = self.buffer.len();
        self.buffer.extend_from_slice(&[0, 0, 0, 0]);
        self.buffer.push(segments.len() as u8);
        self.buffer
            .extend(segments.iter().map(|segment| segment.len() as u8));
        for segment in segments {
            self.buffer.extend_from_slice(segment);
        }
        let sum = crc(&self.buffer[start..]);
        self.buffer[checksum_at..checksum_at + 4].copy_from_slice(&sum.to_le_bytes());
        self.sequence += 1;
        Ok(())
    }

    /// `finalize`: an empty end-of-stream page, then the file.
    pub fn finalize(mut self, granule: u32) -> Result<Vec<u8>, &'static str> {
        self.add_page(PageKind::End, granule, &[])?;
        Ok(self.buffer)
    }
}

/// `OpusHead` with `outputGain: 0` and `channelMappingFamily: 0`; the pre-skip bytes are zero.
pub fn opus_head(channels: u8, input_rate: u32) -> [u8; 19] {
    let rate = input_rate.to_le_bytes();
    [
        79, 112, 117, 115, 72, 101, 97, 100, 1, channels, 0, 0, rate[0], rate[1], rate[2], rate[3],
        0, 0, 0,
    ]
}

/// `OpusTags` with an empty vendor string and no comments.
pub const OPUS_TAGS: [u8; 16] = [79, 112, 117, 115, 84, 97, 103, 115, 0, 0, 0, 0, 0, 0, 0, 0];

/// A packet's segments: 255-byte pieces and the remainder, which is empty when the length is a multiple of 255.
pub fn segments(packet: &[u8]) -> Vec<&[u8]> {
    let whole = packet.len() / 255;
    (0..=whole)
        .map(|index| {
            let start = index * 255;
            let end = if index == whole {
                packet.len()
            } else {
                (index + 1) * 255
            };
            &packet[start..end]
        })
        .collect()
}

/// The muxer of `c`: the head and tags pages, then a page per packet with the running granule.
pub fn mux(
    packets: &[(Vec<u8>, u32)],
    channels: u8,
    input_rate: u32,
) -> Result<Vec<u8>, &'static str> {
    let mut writer = OggWriter::default();
    writer.add_page(PageKind::Begin, 0, &[&opus_head(channels, input_rate)])?;
    writer.add_page(PageKind::Continuation, 0, &[&OPUS_TAGS])?;
    let mut granule = 0u32;
    for (packet, samples) in packets {
        granule = granule.wrapping_add(*samples);
        writer.add_page(PageKind::Continuation, granule, &segments(packet))?;
    }
    writer.finalize(granule)
}

/// `sampleRate` of the decoding context: the file at 48 kHz, its channels kept.
pub fn at_rate(decoded: &Decoded) -> Decoded {
    if decoded.rate == RATE {
        return Decoded {
            rate: decoded.rate,
            channels: decoded.channels,
            samples: decoded.samples.clone(),
        };
    }
    let channels = usize::from(decoded.channels.max(1));
    Decoded {
        rate: RATE,
        channels: decoded.channels.max(1),
        samples: render(decoded, RATE, channels, 1.0),
    }
}

/// The slice of `Yo`: unchanged when it starts at 0 and reaches the end, otherwise frames
/// `floor(start / total * length)` up to `floor(min(end, total) / total * length)`.
pub fn cut(decoded: &Decoded, start_ms: f64, end_ms: f64) -> Decoded {
    let frames = decoded.frames();
    let channels = usize::from(decoded.channels.max(1));
    let total = frames as f64 / f64::from(decoded.rate.max(1)) * 1000.;
    let end = end_ms.min(total);
    if start_ms == 0. && end == total {
        return Decoded {
            rate: decoded.rate,
            channels: decoded.channels,
            samples: decoded.samples.clone(),
        };
    }
    let first = ((start_ms / total * frames as f64).floor().max(0.) as usize).min(frames);
    let last = ((end / total * frames as f64).floor().max(0.) as usize).min(frames);
    let last = last.max(first);
    Decoded {
        rate: decoded.rate,
        channels: decoded.channels,
        samples: decoded.samples[first * channels..last * channels].to_vec(),
    }
}

/// `c`: one or two channels encoded to Opus and muxed; more channels are refused ("Only handles up to 2 channels").
pub fn encode(decoded: &Decoded) -> Result<Vec<u8>, &'static str> {
    let channels = match decoded.channels {
        1 => Channels::Mono,
        2 => Channels::Stereo,
        _ => return Err("Only handles up to 2 channels"),
    };
    if decoded.rate != RATE {
        return Err("The clip is not at 48 kHz");
    }
    let count = usize::from(decoded.channels);
    let mut encoder = Encoder::new(RATE, channels, Application::Audio)
        .map_err(|_| "The Opus encoder is unavailable")?;
    encoder
        .set_bitrate(Bitrate::Auto)
        .map_err(|_| "The Opus encoder refused its bit rate")?;
    let mut packets = Vec::new();
    let mut frame = vec![0f32; FRAME * count];
    let mut out = vec![0u8; MAX_PACKET];
    for chunk in decoded.samples.chunks(FRAME * count) {
        frame.fill(0.);
        frame[..chunk.len()].copy_from_slice(chunk);
        let size = encoder
            .encode_float(&frame, &mut out)
            .map_err(|_| "Audio encoding error")?;
        // `n.duration / 1e6 * e.sampleRate`: 20 ms of samples.
        packets.push((out[..size].to_vec(), FRAME as u32));
    }
    mux(&packets, decoded.channels as u8, RATE)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_checksum_is_the_ogg_crc() {
        // The CRC-32/MPEG-2 style check value without init/xorout for "123456789" is 0x89A1897F.
        assert_eq!(crc(b"123456789"), 0x89a1_897f);
    }

    #[test]
    fn pages_follow_the_official_layout() {
        let file = mux(&[(vec![7u8; 300], 960)], 2, 48_000).unwrap();
        // Head page: "OggS", version 0, type 2, granule 0, serial 0,0,0,1, sequence 0.
        assert_eq!(&file[..4], b"OggS");
        assert_eq!(file[4], 0);
        assert_eq!(file[5], 2);
        assert_eq!(&file[6..14], &[0; 8]);
        assert_eq!(&file[14..18], &[0, 0, 0, 1]);
        assert_eq!(&file[18..22], &[0, 0, 0, 0]);
        assert_eq!(file[26], 1);
        assert_eq!(file[27], 19);
        let head = &file[28..47];
        assert_eq!(&head[..8], b"OpusHead");
        assert_eq!(head[8], 1);
        assert_eq!(head[9], 2);
        assert_eq!(&head[10..12], &[0, 0], "pre-skip is zero");
        assert_eq!(&head[12..16], &48_000u32.to_le_bytes());
        // Tags page: type 0, sequence 1, one 16-byte segment.
        let tags = &file[47..];
        assert_eq!(tags[5], 0);
        assert_eq!(&tags[18..22], &1u32.to_le_bytes());
        assert_eq!(&tags[27..28], &[16]);
        assert_eq!(&tags[28..44], &OPUS_TAGS);
        // Packet page: 300 bytes as 255 + 45, granule 960.
        let packet = &tags[44..];
        assert_eq!(&packet[6..10], &960u32.to_le_bytes());
        assert_eq!(packet[26], 2);
        assert_eq!(&packet[27..29], &[255, 45]);
        // End page: type 4, granule 960, no segments.
        let end = &packet[29 + 300..];
        assert_eq!(end.len(), 27);
        assert_eq!(end[5], 4);
        assert_eq!(&end[6..10], &960u32.to_le_bytes());
        assert_eq!(&end[18..22], &3u32.to_le_bytes());
        assert_eq!(end[26], 0);
        // Every page's checksum is over the page with the checksum field zeroed.
        let mut zeroed = end.to_vec();
        zeroed[22..26].fill(0);
        assert_eq!(&end[22..26], &crc(&zeroed).to_le_bytes());
    }

    #[test]
    fn a_multiple_of_255_ends_with_an_empty_segment() {
        let packet = vec![1u8; 510];
        let pieces = segments(&packet);
        assert_eq!(
            pieces.iter().map(|piece| piece.len()).collect::<Vec<_>>(),
            [255, 255, 0]
        );
        assert_eq!(segments(&[]).len(), 1);
    }

    #[test]
    fn the_cut_keeps_whole_files_and_floors_the_range() {
        let decoded = Decoded {
            rate: 1000,
            channels: 2,
            samples: (0..2000).map(|value| value as f32).collect(),
        };
        // A second at 1 kHz: the whole file is kept as it is.
        assert_eq!(cut(&decoded, 0., 1000.).samples.len(), 2000);
        assert_eq!(cut(&decoded, 0., 5000.).samples.len(), 2000);
        let part = cut(&decoded, 250.5, 500.);
        assert_eq!(part.frames(), 250);
        assert_eq!(part.samples[0], 500.);
    }

    #[test]
    fn a_clip_encodes_to_an_ogg_opus_file_and_more_than_two_channels_are_refused() {
        let decoded = Decoded {
            rate: RATE,
            channels: 1,
            samples: vec![0.; 48_000 / 10 + 10],
        };
        let file = encode(&decoded).unwrap();
        assert_eq!(&file[..4], b"OggS");
        let pages = file.windows(4).filter(|window| window == b"OggS").count();
        // Head, tags, six 20 ms packets (the last one padded), end.
        assert_eq!(pages, 2 + 6 + 1);
        let surround = Decoded {
            rate: RATE,
            channels: 6,
            samples: vec![0.; 6 * 960],
        };
        assert!(encode(&surround).is_err());
    }
}
