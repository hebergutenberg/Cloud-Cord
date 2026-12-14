//! What the microphone sends: the input level, voice activity, and push to talk (the official `setInputMode` options:
//! `vadThreshold`, `vadAutoThreshold`, `vadUseKrisp`, `vadKrispActivationThreshold`, `vadTrailing`, `pttReleaseDelay`).
//!
//! The official voice engine (`discord_voice.node`) decides on every processed 10 ms capture frame, after echo
//! cancellation, noise suppression and gain control: the frame hook (0x1801595b0) runs where the capture path hands
//! each send stream its copy of the frame `ProcessStream` worked on (0x18013ded0, 0x1800f1a20). The voice activity
//! input mode (0x1800904c0) then works out a level for the frame (0x180197470): with automatic sensitivity, 0 dB when
//! the detector calls it speech and -100 dB when not, held against -50 dB; with a manual threshold, the measured level
//! held against `vadThreshold`. A frame at or over the threshold stamps the time (0x180090760), and the input is
//! speaking while less than `vadTrailing` x 10 ms have passed since the last stamp (0x180090860): it opens on the first
//! frame of speech and closes 250 ms (`vadTrailing` 25) after the last. The same answer drives the speaking flags and
//! the send stream (0x180147740), so what the ring shows and what listeners hear end together.
//!
//! The detector behind automatic sensitivity is WebRTC's (`webrtc_vad.rs`, mode `VERY_AGGRESSIVE`) when Advanced Voice
//! Activity is off, as in the official engine. With it on, the official engine asks Krisp's voice model, opens over
//! `vadKrispActivationThreshold`, and falls back to WebRTC's detector when the model is missing or overloaded. Krisp's
//! model is not available here. In its place WebRTC's RNN voice detector (`sonora-agc2`, BSD-3-Clause) opens the gate
//! (a calibration, not a port), and WebRTC's detector keeps it open: once open, a block either detector calls speech
//! holds it for another 250 ms. Behind DeepFilterNet (Krisp's noise suppression in the official client) WebRTC's
//! detector may open it too, for the quiet last words the RNN misses after a pause; behind standard suppression or
//! none it may not, as it takes fans and key clicks for speech there and Krisp's model would not (`vad_lab`).
//!
//! A manual threshold is decided before processing, not after as in the official engine (`audio::process_frame`): it is
//! calibrated against the microphone, and after noise suppression a change of filters could close it on a quiet
//! syllable at the same input level.
//!
//! The level shown on the meters, and the one a manual threshold is held against, follows the browser engine's
//! analyser (module 510098, class `F`): every 20 ms, the last 512 samples go through a Blackman window and an FFT,
//! magnitudes over N are smoothed in time by 0.1 (Web Audio's `AnalyserNode`, `fftSize` 512, `smoothingTimeConstant`
//! 0.1), and the level is the loudest bin from the fifth up that is below 0 dB.
use std::sync::Arc;
use std::time::{Duration, Instant};

use realfft::num_complex::Complex32;
use realfft::{RealFftPlanner, RealToComplex};
use sonora_agc2::vad_wrapper::VoiceActivityDetectorWrapper;

use crate::Frame;
use crate::process::{ProcessingPrefs, Suppression};
use crate::webrtc_vad::WebRtcVad;

/// No periodic reset for the RNN. Gain control resets its copy every 1.5 s (`VAD_RESET_PERIOD_MS`) to
/// follow a new talker; a gate that forgets the voice mid-sentence reads the next syllables as noise.
const NO_RESET_MS: i32 = i32::MAX / 10 * 10;

const FFT: usize = 512;
const BINS: usize = FFT / 2;
/// The first bin `getFloatFrequencyData`'s caller reads.
const FIRST_BIN: usize = 4;
const SMOOTHING: f32 = 0.1;
/// The level shown when nothing is measured: the official meters' floor.
pub const FLOOR_DB: f32 = -100.0;
/// One decision: 10 ms at 48 kHz, the voice engine's capture frame.
const BLOCK: usize = crate::webrtc_vad::BLOCK_48K;

/// `vadTrailing`: decisions (10 ms each) the input stays speaking after the last one that was speech. The official
/// default (`modeOptions.vadTrailing` 25, modules 754712 `e5` and 31595), multiplied by 10 ms in the engine
/// (`vadTrailing * 10000000` ns, 0x1800904c0 and 0x180090600).
const TRAILING: u32 = 25;

/// The RNN's speech probability from which a block is speech: Krisp's default `vadKrispActivationThreshold` (754712
/// `t3`). The official engine raises it to 0.8 while gain control is on, on Krisp's scale; this detector reads 0.7 to
/// 0.9 on most clear speech, so 0.8 closed the gate inside sentences.
const ACTIVATION: f32 = 0.5;

/// How the gate decides: the RNN's speech probability from which a block is speech, and the 10 ms decisions it
/// stays open after the last one that was speech.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Tuning {
    pub activation: f32,
    pub trailing: u32,
}

impl Default for Tuning {
    fn default() -> Self {
        Self {
            activation: ACTIVATION,
            trailing: TRAILING,
        }
    }
}

pub(crate) struct Gate {
    fft: Arc<dyn RealToComplex<f32>>,
    window: [f32; FFT],
    scratch: Vec<f32>,
    spectrum: Vec<Complex32>,
    smoothed: [f32; BINS],
    /// Opens the gate while Advanced Voice Activity is on.
    rnn: VoiceActivityDetectorWrapper,
    /// The official engine's own detector: alone with Advanced Voice Activity off; with it on, it holds the gate open,
    /// and opens it only behind DeepFilterNet.
    webrtc: WebRtcVad,
    tuning: Tuning,
    /// The RNN's last probability, for the bench.
    pub(crate) last_probability: f32,
    /// Decisions since the last one that was speech: the official engine's time since its last stamp, in 10 ms.
    since_speech: u32,
    /// When push to talk was let go, for its release delay.
    released_at: Option<Instant>,
    held_before: bool,
}

/// The browser engine's level: the loudest bin from `FIRST_BIN` up that is below 0 dB, or `-inf` when none is.
fn loudest(bins: &[f32]) -> f32 {
    bins.iter()
        .skip(FIRST_BIN)
        .copied()
        .filter(|db| *db < 0.0)
        .fold(f32::NEG_INFINITY, f32::max)
}

impl Gate {
    pub fn new() -> Self {
        Self::with_tuning(Tuning::default())
    }

    pub(crate) fn with_tuning(tuning: Tuning) -> Self {
        let fft = RealFftPlanner::<f32>::new().plan_fft_forward(FFT);
        // Web Audio's Blackman window (alpha 0.16).
        let window = std::array::from_fn(|index| {
            let phase = std::f32::consts::TAU * index as f32 / FFT as f32;
            0.42 - 0.5 * phase.cos() + 0.08 * (2.0 * phase).cos()
        });
        Self {
            scratch: vec![0.0; FFT],
            spectrum: fft.make_output_vec(),
            fft,
            window,
            smoothed: [0.0; BINS],
            rnn: VoiceActivityDetectorWrapper::with_reset_period(
                NO_RESET_MS,
                sonora_simd::detect_backend(),
                48_000,
            ),
            webrtc: WebRtcVad::new(),
            tuning,
            last_probability: 0.0,
            since_speech: tuning.trailing,
            released_at: None,
            held_before: false,
        }
    }

    /// `getFloatFrequencyData` over the frame's last 512 samples, then the level.
    fn level(&mut self, frame: &Frame) -> f32 {
        let tail = &frame[frame.len() - FFT..];
        for ((out, sample), weight) in self.scratch.iter_mut().zip(tail).zip(&self.window) {
            *out = sample * weight;
        }
        if self
            .fft
            .process(&mut self.scratch, &mut self.spectrum)
            .is_err()
        {
            return f32::NEG_INFINITY;
        }
        let mut decibels = [0.0f32; BINS];
        for ((smooth, bin), db) in self
            .smoothed
            .iter_mut()
            .zip(&self.spectrum)
            .zip(decibels.iter_mut())
        {
            *smooth = SMOOTHING * *smooth + (1.0 - SMOOTHING) * bin.norm() / FFT as f32;
            *db = 20.0 * smooth.log10();
        }
        loudest(&decibels)
    }

    /// The RNN's speech probability for one 10 ms block.
    fn rnn_probability(&mut self, block: &[f32; BLOCK]) -> f32 {
        // WebRTC's float audio runs at FloatS16 range [-32768.0, 32767.0].
        let scaled: [f32; BLOCK] = block.map(|sample| {
            if sample.is_finite() {
                (sample * 32_768.0).clamp(-32_768.0, 32_767.0)
            } else {
                0.0
            }
        });
        self.rnn.analyze(&scaled)
    }

    /// One frame through the detector: the level for the meters, and whether the frame goes out. The frame is two of
    /// the engine's 10 ms decisions; it goes out when the input is speaking at either.
    pub fn update(&mut self, frame: &Frame, prefs: &ProcessingPrefs) -> (f32, bool) {
        let level = self.level(frame);
        let shown = if level.is_finite() {
            level.max(FLOOR_DB)
        } else {
            FLOOR_DB
        };
        if prefs.push_to_talk() {
            // The engine's push to talk mode (0x1800902d0) has no detector.
            return (shown, self.push_to_talk(prefs));
        }
        let auto = prefs.auto_threshold();
        let advanced = prefs.advanced_voice_activity();
        let webrtc_opens = prefs.suppression() == Suppression::DeepFilterNet;
        let mut speaking = false;
        for block in frame.as_chunks::<BLOCK>().0 {
            let speech = if !auto {
                // 0x180090760: the frame counts when the threshold is at or under its level.
                prefs.threshold_db() <= level
            } else {
                // 0x180197470: `WebRtcVad_Process` returning 1.
                let webrtc = self.webrtc.process(&crate::webrtc_vad::to_i16(block));
                if advanced {
                    self.last_probability = self.rnn_probability(block);
                    let open = self.since_speech < self.tuning.trailing;
                    self.last_probability >= self.tuning.activation
                        || (webrtc && (open || webrtc_opens))
                } else {
                    webrtc
                }
            };
            self.since_speech = if speech {
                0
            } else {
                self.since_speech.saturating_add(1)
            };
            // 0x180090860: speaking while less than `vadTrailing` x 10 ms have passed since the last stamp.
            speaking |= self.since_speech < self.tuning.trailing;
        }
        (shown, speaking)
    }

    /// Push to talk: open while the keybind is held and for the release delay after (`pttReleaseDelay`).
    fn push_to_talk(&mut self, prefs: &ProcessingPrefs) -> bool {
        let held = prefs.push_to_talk_held();
        if self.held_before && !held {
            self.released_at = Some(Instant::now());
        }
        self.held_before = held;
        if held {
            self.released_at = None;
            return true;
        }
        self.released_at.is_some_and(|at| {
            at.elapsed() < Duration::from_millis(u64::from(prefs.push_to_talk_delay_ms()))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(level: f32) -> Frame {
        std::array::from_fn(|index| (index as f32 * 0.13).sin() * level)
    }

    #[test]
    fn the_level_is_the_loudest_bin_below_zero_from_the_fifth_up() {
        assert_eq!(loudest(&[-1.0, -2.0, -3.0, -4.0, -50.0, -20.0, 3.0]), -20.0);
        assert_eq!(loudest(&[-10.0; 4]), f32::NEG_INFINITY);
    }

    #[test]
    fn a_manual_threshold_opens_on_sound_and_holds_250_ms_after() {
        let prefs = ProcessingPrefs::new();
        prefs.set_auto_threshold(false);
        prefs.set_threshold_db(-60.0);
        let mut gate = Gate::new();
        let (quiet_level, open) = gate.update(&[0.0; 960], &prefs);
        assert_eq!(quiet_level, FLOOR_DB);
        assert!(!open);
        let (level, open) = gate.update(&tone(0.3), &prefs);
        assert!(level > -60.0 && level < 0.0, "level {level}");
        assert!(open);
        // The time smoothing (0.1) leaves the first silent frame 20 dB down, still over -60 dB: both its 10 ms
        // decisions count as speech too. Then 24 decisions (twelve frames) inside the 250 ms, and the 25th closes.
        let opened: Vec<bool> = (0..30)
            .map(|_| gate.update(&[0.0; 960], &prefs).1)
            .collect();
        assert_eq!(opened.iter().filter(|open| **open).count(), 13);
        assert!(opened[..13].iter().all(|open| *open));
    }

    /// A voiced sound (a 140 Hz buzz with harmonics) at `level` over a quiet room, or the room alone.
    fn voiced(level: f32, room: f32, phase: &mut f32, rng: &mut u32) -> Frame {
        std::array::from_fn(|_| {
            *phase += std::f32::consts::TAU * 140.0 / 48_000.0;
            let buzz: f32 = (1..12).map(|h| (*phase * h as f32).sin() / h as f32).sum();
            *rng = rng.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let noise = ((*rng >> 8) as f32 / (1 << 24) as f32 - 0.5) * 2.0;
            buzz * level + noise * room
        })
    }

    /// The decisions WebRTC's detector makes alone on `frames`, two per frame.
    fn detector_flags(frames: &[Frame]) -> Vec<bool> {
        let mut vad = WebRtcVad::new();
        frames
            .iter()
            .flat_map(|frame| frame.as_chunks::<BLOCK>().0.to_vec())
            .map(|block| vad.process(&crate::webrtc_vad::to_i16(&block)))
            .collect()
    }

    /// Two seconds of room, one of speech trailing off by 30 dB, two of room.
    fn trailing_phrase() -> Vec<Frame> {
        let (mut phase, mut rng) = (0.0, 7u32);
        let mut frames: Vec<Frame> = (0..100)
            .map(|_| voiced(0.0, 0.0005, &mut phase, &mut rng))
            .collect();
        for n in 0..50 {
            let level = 0.05 * 10f32.powf(-30.0 / 20.0 * n as f32 / 50.0);
            frames.push(voiced(level, 0.0005, &mut phase, &mut rng));
        }
        frames.extend((0..100).map(|_| voiced(0.0, 0.0005, &mut phase, &mut rng)));
        frames
    }

    /// The official timing over the detector's own decisions: speaking from the first block that is speech, while
    /// fewer than 25 blocks (250 ms) have passed since the last, and a frame goes out when either half is speaking.
    fn official_timeline(flags: &[bool]) -> Vec<bool> {
        let mut since = TRAILING;
        let blocks: Vec<bool> = flags
            .iter()
            .map(|speech| {
                since = if *speech { 0 } else { since.saturating_add(1) };
                since < TRAILING
            })
            .collect();
        blocks.chunks(2).map(|pair| pair[0] || pair[1]).collect()
    }

    #[test]
    fn automatic_sensitivity_opens_at_once_and_closes_250_ms_after_the_last_speech() {
        let prefs = ProcessingPrefs::new();
        prefs.set_auto_threshold(true);
        prefs.set_advanced_voice_activity(false);
        let frames = trailing_phrase();
        let mut gate = Gate::new();
        let open: Vec<bool> = frames
            .iter()
            .map(|frame| gate.update(frame, &prefs).1)
            .collect();
        let flags = detector_flags(&frames);
        assert_eq!(open, official_timeline(&flags));
        // Onset on the phrase's first frame, nothing on the room before it.
        assert!(!open[..100].iter().any(|open| *open));
        assert!(open[100], "{:?}", &open[95..110]);
        // Open until 250 ms after the detector's last speech (its own hangover included), then closed.
        let last_speech = flags.iter().rposition(|speech| *speech).unwrap();
        assert!(
            last_speech >= 200,
            "the detector let go at block {last_speech}"
        );
        let last_open = open.iter().rposition(|open| *open).unwrap();
        assert_eq!(last_open, (last_speech + TRAILING as usize - 1) / 2);
        assert!(!open[last_open + 1..].iter().any(|open| *open));
    }

    #[test]
    fn behind_standard_suppression_the_rnn_opens_and_either_detector_holds() {
        let prefs = ProcessingPrefs::new();
        prefs.set_auto_threshold(true);
        prefs.set_advanced_voice_activity(true);
        prefs.set_suppression(Suppression::Standard);
        let frames = trailing_phrase();
        let mut gate = Gate::new();
        let open: Vec<bool> = frames
            .iter()
            .map(|frame| gate.update(frame, &prefs).1)
            .collect();
        // The same detectors on their own, through the rule: the RNN opens, either holds.
        let webrtc = detector_flags(&frames);
        let mut rnn = Gate::new();
        let mut since = TRAILING;
        let mut by_rnn = false;
        let mut held_by_webrtc = false;
        let blocks: Vec<bool> = frames
            .iter()
            .flat_map(|frame| frame.as_chunks::<BLOCK>().0.to_vec())
            .zip(&webrtc)
            .map(|(block, webrtc)| {
                let was_open = since < TRAILING;
                let rnn_speech = rnn.rnn_probability(&block) >= ACTIVATION;
                by_rnn |= rnn_speech;
                held_by_webrtc |= was_open && *webrtc && !rnn_speech;
                since = if rnn_speech || (was_open && *webrtc) {
                    0
                } else {
                    since.saturating_add(1)
                };
                since < TRAILING
            })
            .collect();
        let expected: Vec<bool> = blocks.chunks(2).map(|pair| pair[0] || pair[1]).collect();
        assert_eq!(open, expected);
        assert!(by_rnn && held_by_webrtc, "both halves of the rule ran");
        assert!(!open[..100].iter().any(|open| *open));
        assert!(!open[200..].iter().any(|open| *open));
    }

    #[test]
    fn behind_deepfilternet_either_detector_opens() {
        let prefs = ProcessingPrefs::new();
        prefs.set_auto_threshold(true);
        prefs.set_advanced_voice_activity(true);
        prefs.set_suppression(Suppression::DeepFilterNet);
        let frames = trailing_phrase();
        let mut gate = Gate::new();
        let open: Vec<bool> = frames
            .iter()
            .map(|frame| gate.update(frame, &prefs).1)
            .collect();
        let fallback = official_timeline(&detector_flags(&frames));
        for (n, (open, fallback)) in open.iter().zip(&fallback).enumerate() {
            assert!(*open || !*fallback, "closed at frame {n}");
        }
        assert!(!open[..100].iter().any(|open| *open));
        assert!(!open[200..].iter().any(|open| *open));
    }

    /// The cost per 20 ms frame of each detector and of the whole gate; meaningful in an optimized build
    /// (`cargo test --release`).
    #[test]
    #[ignore = "measurement; run with --release --ignored --nocapture"]
    fn cpu() {
        let frames = trailing_phrase();
        let rounds = 40;
        let per_frame = |start: std::time::Instant| {
            start.elapsed().as_secs_f64() * 1e6 / (rounds * frames.len()) as f64
        };
        let mut webrtc = WebRtcVad::new();
        let start = Instant::now();
        for _ in 0..rounds {
            for frame in &frames {
                for block in frame.as_chunks::<BLOCK>().0 {
                    std::hint::black_box(webrtc.process(&crate::webrtc_vad::to_i16(block)));
                }
            }
        }
        println!(
            "webrtc vad            {:6.2} us per frame",
            per_frame(start)
        );
        let mut gate = Gate::new();
        let start = Instant::now();
        for _ in 0..rounds {
            for frame in &frames {
                for block in frame.as_chunks::<BLOCK>().0 {
                    std::hint::black_box(gate.rnn_probability(block));
                }
            }
        }
        println!(
            "rnn                   {:6.2} us per frame",
            per_frame(start)
        );
        for advanced in [false, true] {
            let prefs = ProcessingPrefs::new();
            prefs.set_auto_threshold(true);
            prefs.set_advanced_voice_activity(advanced);
            let mut gate = Gate::new();
            let start = Instant::now();
            for _ in 0..rounds {
                for frame in &frames {
                    std::hint::black_box(gate.update(frame, &prefs));
                }
            }
            println!(
                "gate, advanced {advanced:5}  {:6.2} us per frame",
                per_frame(start)
            );
        }
    }

    #[test]
    fn push_to_talk_follows_the_key_and_its_release_delay() {
        let prefs = ProcessingPrefs::new();
        prefs.set_push_to_talk(true);
        prefs.set_push_to_talk_delay_ms(0);
        let mut gate = Gate::new();
        assert!(!gate.update(&tone(0.3), &prefs).1, "loud but not held");
        prefs.set_push_to_talk_held(true);
        assert!(gate.update(&[0.0; 960], &prefs).1, "held, even silent");
        prefs.set_push_to_talk_held(false);
        assert!(!gate.update(&tone(0.3), &prefs).1, "released, no delay");
    }
}
