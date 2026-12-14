//! ScreenRecorder (Equicord `src/equicordplugins/screenRecorder.equibop`, GPL-3.0-or-later):
//! captures encoded H.264 screen frames and system audio Opus packets and muxes a playable MP4 file
//! ready to attach in the composer.

use dc_clips::audio::TrackEncoder;
use dc_clips::mp4::{
    self, AudioInput, VIDEO_TIMESCALE, VideoInput, VideoSample, to_length_prefixed,
};
use dc_clips::sps;
use dc_media::{EncodedFrame, h264};
use std::fs;
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

const DEFAULT_FRAME_TICKS: u32 = VIDEO_TIMESCALE / 60;

#[derive(Clone)]
pub(crate) struct RecordingCollector {
    inner: Arc<Mutex<BufferState>>,
}

struct BufferState {
    origin: Instant,
    audio_enabled: bool,
    frames: Vec<(u64, EncodedFrame)>,
    audio: Option<TrackEncoder>,
    audio_packets: Vec<Vec<u8>>,
}

impl RecordingCollector {
    pub(crate) fn new(audio_enabled: bool) -> Self {
        let audio = if audio_enabled {
            TrackEncoder::new(2).ok()
        } else {
            None
        };
        Self {
            inner: Arc::new(Mutex::new(BufferState {
                origin: Instant::now(),
                audio_enabled,
                frames: Vec::new(),
                audio,
                audio_packets: Vec::new(),
            })),
        }
    }

    pub(crate) fn push_video(&self, frame: EncodedFrame) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let ms = inner.origin.elapsed().as_millis() as u64;
        inner.frames.push((ms, frame));
    }

    pub(crate) fn push_audio(&self, samples: &[f32]) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if !inner.audio_enabled {
            return;
        }
        let now_ms = inner.origin.elapsed().as_millis() as u64;
        if let Some(encoder) = inner.audio.as_mut() {
            for packet in encoder.push(samples, now_ms) {
                inner.audio_packets.push(packet.data);
            }
        }
    }

    pub(crate) fn finish(self, output_dir: &Path) -> Result<PathBuf, String> {
        let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        write_recording_mp4(&inner.frames, &inner.audio_packets, output_dir)
    }
}

pub(crate) fn recordings_dir() -> PathBuf {
    std::env::temp_dir().join("cloudcord-screen-recorder")
}

/// Builds `VideoInput` and optional `AudioInput` and atomically writes `recording-<ts>.mp4`.
pub(crate) fn write_recording_mp4(
    frames: &[(u64, EncodedFrame)],
    audio_packets: &[Vec<u8>],
    output_dir: &Path,
) -> Result<PathBuf, String> {
    let first_key = frames
        .iter()
        .position(|(_, f)| f.keyframe)
        .ok_or_else(|| "Recording captured no video keyframes.".to_owned())?;
    let relevant = &frames[first_key..];
    let (sps, pps) = extract_parameter_sets(&relevant[0].1.data)
        .ok_or_else(|| "Recording keyframe has no H.264 parameter sets.".to_owned())?;
    let info = sps::parse(&sps).ok_or_else(|| "Could not parse recording H.264 SPS.".to_owned())?;

    let mut samples = Vec::with_capacity(relevant.len());
    for (idx, (_, frame)) in relevant.iter().enumerate() {
        let delta_ticks = if idx + 1 < relevant.len() {
            let next_ts = relevant[idx + 1].1.timestamp;
            let raw = next_ts.wrapping_sub(frame.timestamp);
            if raw == 0 || raw > VIDEO_TIMESCALE * 5 {
                DEFAULT_FRAME_TICKS
            } else {
                raw
            }
        } else {
            DEFAULT_FRAME_TICKS
        };
        let data = to_length_prefixed(&frame.data);
        if data.is_empty() {
            continue;
        }
        samples.push(VideoSample {
            data,
            duration: delta_ticks,
            sync: frame.keyframe,
        });
    }
    if samples.is_empty() {
        return Err("Recording produced no video samples.".to_owned());
    }

    let video = VideoInput {
        sps,
        pps,
        info,
        samples,
    };
    let audio: Vec<AudioInput> = if audio_packets.is_empty() {
        Vec::new()
    } else {
        vec![AudioInput {
            name: "application".to_owned(),
            channels: 2,
            pre_skip: 312,
            packets: audio_packets.to_vec(),
        }]
    };

    fs::create_dir_all(output_dir).map_err(|e| format!("Could not create folder: {e}"))?;
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    let path = output_dir.join(format!("recording-{stamp}.mp4"));
    let part = path.with_extension("mp4.part");
    let write_res = (|| -> std::io::Result<()> {
        let file = fs::File::create(&part)?;
        let mut writer = BufWriter::new(file);
        mp4::write(&mut writer, &video, &audio, b"{}")?;
        use std::io::Write;
        writer.flush()?;
        writer
            .into_inner()
            .map_err(|e| e.into_error())?
            .sync_all()?;
        fs::rename(&part, &path)?;
        Ok(())
    })();
    if let Err(err) = write_res {
        let _ = fs::remove_file(&part);
        return Err(format!("Failed to write recording MP4: {err}"));
    }
    Ok(path)
}

fn extract_parameter_sets(annex_b: &[u8]) -> Option<(Vec<u8>, Vec<u8>)> {
    let mut sps = None;
    let mut pps = None;
    for nal in h264::nals(annex_b) {
        match nal.first().map(|b| b & 31) {
            Some(7) if sps.is_none() => sps = Some(nal.to_vec()),
            Some(8) if pps.is_none() => pps = Some(nal.to_vec()),
            _ => {}
        }
    }
    Some((sps?, pps?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collector_writes_valid_mp4_from_h264_and_pcm() {
        // Encode a synthetic H.264 IDR frame with OpenH264 so SPS/PPS + slice NALs are authentic.
        let mut api = openh264::encoder::Encoder::with_api_config(
            openh264::OpenH264API::from_source(),
            openh264::encoder::EncoderConfig::new(),
        )
        .expect("openh264");
        let yuv_buf = vec![128u8; 64 * 64 * 3 / 2];
        let yuv = openh264::formats::YUVSlices::new(
            (
                &yuv_buf[..64 * 64],
                &yuv_buf[64 * 64..64 * 64 + 32 * 32],
                &yuv_buf[64 * 64 + 32 * 32..],
            ),
            (64, 64),
            (64, 32, 32),
        );
        let bs = api.encode(&yuv).expect("encode");
        let data = bs.to_vec();

        let collector = RecordingCollector::new(true);
        collector.push_video(EncodedFrame {
            data: data.clone(),
            keyframe: true,
            timestamp: 0,
            codec: dc_media::VideoCodec::H264,
        });
        collector.push_video(EncodedFrame {
            data,
            keyframe: false,
            timestamp: 1500,
            codec: dc_media::VideoCodec::H264,
        });
        // Push 40ms stereo PCM (1920 * 2 = 3840 f32 samples).
        collector.push_audio(&vec![0.05f32; 3840]);

        let dir =
            std::env::temp_dir().join(format!("cloudcord-screen-rec-test-{}", std::process::id()));
        let path = collector.finish(&dir).expect("write mp4");
        let bytes = fs::read(&path).expect("read mp4");
        assert!(bytes.len() > 64);
        assert_eq!(&bytes[4..8], b"ftyp");
        assert!(bytes.windows(4).any(|w| w == b"avc1"));
        assert!(bytes.windows(4).any(|w| w == b"Opus"));
        let _ = fs::remove_dir_all(&dir);
    }
}
