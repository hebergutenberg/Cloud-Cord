//! Gateway stream transport compression: `compress=zstd-stream` (default, one flushed block per
//! WebSocket message) and `compress=zlib-stream` (fallback, persistent zlib dictionary across
//! messages delimited by the `0x00 0x00 0xFF 0xFF` `Z_SYNC_FLUSH` trailer).

use flate2::{Decompress, FlushDecompress, Status};
use std::io;
use zstd::stream::raw::{Decoder, InBuffer, Operation, OutBuffer};

/// Frames larger than this (compressed or decompressed) are refused rather than buffered.
const MAX_MESSAGE: usize = 256 << 20;
/// Scratch buffer size per inflate step (64 KiB).
const SCRATCH_BYTES: usize = 1 << 16;
/// RFC 1950 / `Z_SYNC_FLUSH` suffix terminating each `zlib-stream` payload.
const ZLIB_SUFFIX: [u8; 4] = [0x00, 0x00, 0xFF, 0xFF];

/// Wire compression mode negotiated via the gateway query string (`compress=...`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Compression {
    #[default]
    ZstdStream,
    ZlibStream,
}

impl Compression {
    pub fn query_value(self) -> &'static str {
        match self {
            Self::ZstdStream => "zstd-stream",
            Self::ZlibStream => "zlib-stream",
        }
    }
}

enum Mode {
    Zstd(Decoder<'static>),
    Zlib {
        decoder: Decompress,
        pending: Vec<u8>,
    },
}

pub struct Inflater {
    mode: Mode,
    buffer: Vec<u8>,
    max_message: usize,
}

fn too_large() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "gateway message too large")
}

impl Inflater {
    pub fn new(compression: Compression) -> io::Result<Self> {
        let mode = match compression {
            Compression::ZstdStream => Mode::Zstd(Decoder::new()?),
            Compression::ZlibStream => Mode::Zlib {
                decoder: Decompress::new(true),
                pending: Vec::new(),
            },
        };
        Ok(Self {
            mode,
            buffer: vec![0; SCRATCH_BYTES],
            max_message: MAX_MESSAGE,
        })
    }

    #[cfg(test)]
    fn with_max_message(mut self, max_message: usize) -> Self {
        self.max_message = max_message;
        self
    }

    /// Feeds one WebSocket binary message. Returns `Ok(None)` while a `zlib-stream` message is
    /// still waiting for its trailing `0x00 0x00 0xFF 0xFF` flush marker.
    pub fn feed(&mut self, compressed: &[u8]) -> io::Result<Option<Vec<u8>>> {
        match &mut self.mode {
            Mode::Zstd(decoder) => {
                feed_zstd(decoder, &mut self.buffer, self.max_message, compressed).map(Some)
            }
            Mode::Zlib { decoder, pending } => feed_zlib(
                decoder,
                pending,
                &mut self.buffer,
                self.max_message,
                compressed,
            ),
        }
    }
}

fn feed_zstd(
    decoder: &mut Decoder<'static>,
    buffer: &mut [u8],
    max_message: usize,
    compressed: &[u8],
) -> io::Result<Vec<u8>> {
    let mut input = InBuffer::around(compressed);
    let mut message = Vec::new();
    loop {
        let mut output = OutBuffer::around(buffer);
        decoder.run(&mut input, &mut output)?;
        let written = output.pos();
        let filled = written == output.capacity();
        if message.len().saturating_add(written) > max_message {
            return Err(too_large());
        }
        message.extend_from_slice(&buffer[..written]);
        // A full buffer can hide more output even after the input has run out.
        if input.pos() == compressed.len() && !filled {
            return Ok(message);
        }
    }
}

fn feed_zlib(
    decoder: &mut Decompress,
    pending: &mut Vec<u8>,
    buffer: &mut [u8],
    max_message: usize,
    compressed: &[u8],
) -> io::Result<Option<Vec<u8>>> {
    if pending.len().saturating_add(compressed.len()) > max_message {
        pending.clear();
        return Err(too_large());
    }
    pending.extend_from_slice(compressed);
    if !pending.ends_with(&ZLIB_SUFFIX) {
        return Ok(None);
    }
    let input = std::mem::take(pending);
    let mut message = Vec::new();
    let mut offset = 0;
    loop {
        let before_in = decoder.total_in();
        let before_out = decoder.total_out();
        let status = decoder
            .decompress(&input[offset..], buffer, FlushDecompress::Sync)
            .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
        let consumed = (decoder.total_in() - before_in) as usize;
        let written = (decoder.total_out() - before_out) as usize;
        offset += consumed;
        if message.len().saturating_add(written) > max_message {
            return Err(too_large());
        }
        message.extend_from_slice(&buffer[..written]);
        match status {
            Status::Ok => {
                if offset == input.len() && written < buffer.len() {
                    return Ok(Some(message));
                }
                if consumed == 0 && written == 0 {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "zlib-stream decompression made no progress",
                    ));
                }
            }
            Status::BufError => {
                if offset == input.len() && written == 0 {
                    return Ok(Some(message));
                }
                if consumed == 0 && written == 0 {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "truncated or stalled zlib-stream frame",
                    ));
                }
            }
            Status::StreamEnd => {
                if offset == input.len() {
                    return Ok(Some(message));
                }
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "unexpected trailing bytes after zlib-stream end",
                ));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::{Compress, Compression as ZlibLevel, FlushCompress};
    use zstd::stream::raw::Encoder;

    fn flushed_block(encoder: &mut Encoder<'static>, data: &[u8]) -> Vec<u8> {
        let mut scratch = vec![0; data.len() + (1 << 17)];
        let mut input = InBuffer::around(data);
        let mut output = OutBuffer::around(scratch.as_mut_slice());
        while input.pos() < data.len() {
            encoder.run(&mut input, &mut output).unwrap();
        }
        while encoder.flush(&mut output).unwrap() != 0 {}
        let written = output.pos();
        scratch.truncate(written);
        scratch
    }

    fn zlib_sync_block(compressor: &mut Compress, data: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut scratch = vec![0u8; SCRATCH_BYTES];
        let mut offset = 0;
        loop {
            let before_in = compressor.total_in();
            let before_out = compressor.total_out();
            let status = compressor
                .compress(&data[offset..], &mut scratch, FlushCompress::Sync)
                .unwrap();
            let consumed = (compressor.total_in() - before_in) as usize;
            let written = (compressor.total_out() - before_out) as usize;
            offset += consumed;
            out.extend_from_slice(&scratch[..written]);
            if offset == data.len() && (written < scratch.len() || status == Status::BufError) {
                break;
            }
        }
        assert!(out.ends_with(&ZLIB_SUFFIX), "missing Z_SYNC_FLUSH trailer");
        out
    }

    #[test]
    fn decodes_each_message_of_one_continuous_stream() {
        let mut encoder = Encoder::new(3).unwrap();
        let mut inflater = Inflater::new(Compression::ZstdStream).unwrap();
        for text in [
            "first message",
            "second message, which reuses the window",
            "third",
        ] {
            let block = flushed_block(&mut encoder, text.as_bytes());
            assert_eq!(inflater.feed(&block).unwrap().unwrap(), text.as_bytes());
        }
    }

    #[test]
    fn decodes_a_message_larger_than_the_buffer() {
        let data: Vec<u8> = (0..400_000u32)
            .flat_map(|value| value.to_le_bytes())
            .collect();
        let mut encoder = Encoder::new(3).unwrap();
        let block = flushed_block(&mut encoder, &data);
        assert_eq!(
            Inflater::new(Compression::ZstdStream)
                .unwrap()
                .feed(&block)
                .unwrap()
                .unwrap(),
            data
        );
    }

    #[test]
    fn refuses_garbage() {
        assert!(
            Inflater::new(Compression::ZstdStream)
                .unwrap()
                .feed(&[1, 2, 3, 4, 5, 6, 7, 8])
                .is_err()
        );
    }

    #[test]
    fn zlib_stream_decodes_multi_frame_persistent_dictionary() {
        let mut compressor = Compress::new(ZlibLevel::default(), true);
        let mut inflater = Inflater::new(Compression::ZlibStream).unwrap();
        let repeated = "gateway event payload with shared dictionary context ".repeat(8);
        let first = zlib_sync_block(&mut compressor, repeated.as_bytes());
        let second = zlib_sync_block(&mut compressor, repeated.as_bytes());
        assert!(
            second.len() < first.len(),
            "second message should reuse the persistent zlib window ({} vs {})",
            second.len(),
            first.len()
        );
        assert_eq!(inflater.feed(&first).unwrap().unwrap(), repeated.as_bytes());
        assert_eq!(
            inflater.feed(&second).unwrap().unwrap(),
            repeated.as_bytes()
        );
        let third_text = b"final frame on the same socket";
        let third = zlib_sync_block(&mut compressor, third_text);
        assert_eq!(inflater.feed(&third).unwrap().unwrap(), third_text);
    }

    #[test]
    fn zlib_stream_buffers_split_chunks_including_split_trailer() {
        let mut compressor = Compress::new(ZlibLevel::default(), true);
        let mut inflater = Inflater::new(Compression::ZlibStream).unwrap();
        let payload = b"{\"op\":0,\"t\":\"READY\",\"s\":1,\"d\":{\"v\":9,\"session_id\":\"abc\"}}";
        let block = zlib_sync_block(&mut compressor, payload);
        // Split body in the middle AND split the 4-byte 0x00 0x00 0xFF 0xFF trailer across frames.
        let mid = block.len() / 2;
        let trailer_mid = block.len() - 2;
        assert_eq!(inflater.feed(&block[..mid]).unwrap(), None);
        assert_eq!(inflater.feed(&block[mid..trailer_mid]).unwrap(), None);
        assert_eq!(
            inflater.feed(&block[trailer_mid..]).unwrap().unwrap(),
            payload
        );
        // Also cover a message whose suffix is delivered one byte at a time.
        let second_payload = b"second split payload";
        let second = zlib_sync_block(&mut compressor, second_payload);
        for &byte in &second[..second.len() - 1] {
            assert_eq!(inflater.feed(&[byte]).unwrap(), None);
        }
        assert_eq!(
            inflater.feed(&second[second.len() - 1..]).unwrap().unwrap(),
            second_payload
        );
    }

    #[test]
    fn zlib_stream_decodes_exact_buffer_multiple_and_large_messages() {
        let mut compressor = Compress::new(ZlibLevel::default(), true);
        let mut inflater = Inflater::new(Compression::ZlibStream).unwrap();
        let exact: Vec<u8> = (0..(SCRATCH_BYTES * 2)).map(|i| (i % 251) as u8).collect();
        let exact_block = zlib_sync_block(&mut compressor, &exact);
        assert_eq!(inflater.feed(&exact_block).unwrap().unwrap(), exact);

        let large: Vec<u8> = (0..400_000u32)
            .flat_map(|value| value.to_le_bytes())
            .collect();
        let large_block = zlib_sync_block(&mut compressor, &large);
        assert_eq!(inflater.feed(&large_block).unwrap().unwrap(), large);
    }

    #[test]
    fn zlib_stream_enforces_max_message_limit_and_refuses_garbage() {
        assert_eq!(MAX_MESSAGE, 256 << 20);
        // Decompressed expansion exceeding max_message (zip-bomb protection).
        let mut compressor = Compress::new(ZlibLevel::best(), true);
        let bomb = vec![0u8; 256 * 1024];
        let compressed = zlib_sync_block(&mut compressor, &bomb);
        assert!(compressed.len() < 4096);
        let mut inflater = Inflater::new(Compression::ZlibStream)
            .unwrap()
            .with_max_message(64 * 1024);
        let err = inflater.feed(&compressed).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);

        // Unterminated pending chunks cannot grow beyond max_message either.
        let mut pending_limited = Inflater::new(Compression::ZlibStream)
            .unwrap()
            .with_max_message(16);
        assert_eq!(pending_limited.feed(&[1u8; 10]).unwrap(), None);
        assert_eq!(
            pending_limited.feed(&[2u8; 7]).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );

        // Corrupt payload ending with a valid trailer is rejected.
        let mut garbage = vec![1, 2, 3, 4, 5, 6, 7, 8];
        garbage.extend_from_slice(&ZLIB_SUFFIX);
        assert!(
            Inflater::new(Compression::ZlibStream)
                .unwrap()
                .feed(&garbage)
                .is_err()
        );
    }
}
