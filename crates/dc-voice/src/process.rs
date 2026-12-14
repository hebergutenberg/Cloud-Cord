//! Microphone processing on the audio worker, never in device callbacks: echo cancellation, then the room's echo
//! (gravecord's Reduce Room Echo, `dereverb.rs`), then noise suppression.
//!
//! The official client's Voice & Video settings choose `setEchoCancellation` and, in Noise Suppression, `KRISP`
//! (`setNoiseCancellation`), `STANDARD` (`setNoiseSuppression`) or `NONE` (module 158935). Krisp's SDK only runs in an
//! application Discord signed (`discord_krisp.node`), so Krisp is DeepFilterNet 3 here, under the same choice. Standard is WebRTC's noise suppressor and echo cancellation is WebRTC's AEC3, both through Sonora, a
//! pure Rust port of WebRTC's audio processing (BSD-3-Clause).
//!
//! The Sonora part is adapted from Serein `crates/discord-voice/src/audio/echo.rs` (`Echo::new`, `configure`,
//! `render`, `capture`), MIT OR Apache-2.0: 10 ms blocks, the speakers' frames as the echo reference, a zero stream
//! delay. DeepFilterNet is libDF (`deep_filter`, MIT OR Apache-2.0) with its bundled DeepFilterNet 3 model, loaded and
//! run on a thread of its own (`Deep`).
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering},
    mpsc,
};
use std::time::{Duration, Instant};

use sonora::{
    AudioProcessing, Config, StreamConfig,
    config::{
        AdaptiveDigital, EchoCanceller, FixedDigital, GainController2, NoiseSuppression,
        NoiseSuppressionLevel,
    },
};
use tracing::{debug, warn};

use crate::Frame;

/// 10 ms at 48 kHz: WebRTC's block, and DeepFilterNet 3's hop.
const BLOCK: usize = 480;

/// The Noise Suppression choice.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Suppression {
    /// `KRISP` in the official client; DeepFilterNet 3 here, and named so.
    DeepFilterNet,
    /// `STANDARD`: WebRTC's noise suppressor.
    Standard,
    /// `NONE`.
    None,
}

impl Suppression {
    fn to_u8(self) -> u8 {
        match self {
            Suppression::DeepFilterNet => 0,
            Suppression::Standard => 1,
            Suppression::None => 2,
        }
    }
    fn from_u8(value: u8) -> Self {
        match value {
            0 => Suppression::DeepFilterNet,
            1 => Suppression::Standard,
            _ => Suppression::None,
        }
    }
}

/// The two Voice & Video choices the worker reads before every frame.
pub struct ProcessingPrefs {
    suppression: AtomicU8,
    echo: AtomicBool,
    room_echo: AtomicBool,
    /// `automaticGainControl`.
    agc: AtomicBool,
    /// `mode`: push to talk rather than voice activity.
    push_to_talk: AtomicBool,
    /// The push to talk keybind is down.
    push_to_talk_held: AtomicBool,
    /// `modeOptions.delay`, ms.
    push_to_talk_delay: AtomicU32,
    /// `modeOptions.threshold`, dB, as f32 bits.
    threshold: AtomicU32,
    /// `modeOptions.autoThreshold`.
    auto_threshold: AtomicBool,
    /// `modeOptions.vadUseKrisp`: Advanced Voice Activity.
    advanced_voice_activity: AtomicBool,
    /// What the gate last measured, for the meters: the level in dB as f32 bits, and whether it is open.
    level: AtomicU32,
    voice: AtomicBool,
}

impl ProcessingPrefs {
    /// The official defaults: Krisp and echo cancellation on.
    pub(crate) const fn new() -> Self {
        Self {
            suppression: AtomicU8::new(0),
            echo: AtomicBool::new(true),
            room_echo: AtomicBool::new(false),
            agc: AtomicBool::new(true),
            push_to_talk: AtomicBool::new(false),
            push_to_talk_held: AtomicBool::new(false),
            push_to_talk_delay: AtomicU32::new(20),
            // -60.0f32: the official default threshold.
            threshold: AtomicU32::new(0xC270_0000),
            auto_threshold: AtomicBool::new(true),
            advanced_voice_activity: AtomicBool::new(true),
            // -100.0f32: the meters' floor.
            level: AtomicU32::new(0xC2C8_0000),
            voice: AtomicBool::new(false),
        }
    }
    pub fn suppression(&self) -> Suppression {
        Suppression::from_u8(self.suppression.load(Ordering::Acquire))
    }
    pub fn set_suppression(&self, suppression: Suppression) {
        self.suppression
            .store(suppression.to_u8(), Ordering::Release);
    }
    pub fn echo_cancellation(&self) -> bool {
        self.echo.load(Ordering::Acquire)
    }
    pub fn set_echo_cancellation(&self, on: bool) {
        self.echo.store(on, Ordering::Release);
    }
    /// gravecord's Reduce Room Echo, off unless turned on.
    pub fn room_echo(&self) -> bool {
        self.room_echo.load(Ordering::Acquire)
    }
    pub fn set_room_echo(&self, on: bool) {
        self.room_echo.store(on, Ordering::Release);
    }
    pub fn automatic_gain_control(&self) -> bool {
        self.agc.load(Ordering::Acquire)
    }
    pub fn set_automatic_gain_control(&self, on: bool) {
        self.agc.store(on, Ordering::Release);
    }
    pub fn push_to_talk(&self) -> bool {
        self.push_to_talk.load(Ordering::Acquire)
    }
    pub fn set_push_to_talk(&self, on: bool) {
        self.push_to_talk.store(on, Ordering::Release);
    }
    pub fn push_to_talk_held(&self) -> bool {
        self.push_to_talk_held.load(Ordering::Acquire)
    }
    /// The keybind went down or up (`PUSH_TO_TALK_STATE_CHANGE`).
    pub fn set_push_to_talk_held(&self, held: bool) {
        self.push_to_talk_held.store(held, Ordering::Release);
    }
    pub fn push_to_talk_delay_ms(&self) -> u32 {
        self.push_to_talk_delay.load(Ordering::Acquire)
    }
    pub fn set_push_to_talk_delay_ms(&self, ms: u32) {
        self.push_to_talk_delay
            .store(ms.min(2_000), Ordering::Release);
    }
    pub fn threshold_db(&self) -> f32 {
        f32::from_bits(self.threshold.load(Ordering::Acquire))
    }
    pub fn set_threshold_db(&self, db: f32) {
        self.threshold
            .store(db.clamp(-100.0, 0.0).to_bits(), Ordering::Release);
    }
    pub fn auto_threshold(&self) -> bool {
        self.auto_threshold.load(Ordering::Acquire)
    }
    pub fn set_auto_threshold(&self, on: bool) {
        self.auto_threshold.store(on, Ordering::Release);
    }
    pub fn advanced_voice_activity(&self) -> bool {
        self.advanced_voice_activity.load(Ordering::Acquire)
    }
    pub fn set_advanced_voice_activity(&self, on: bool) {
        self.advanced_voice_activity.store(on, Ordering::Release);
    }
    /// The microphone's level in dB (-100 when silent) and whether it is being sent: the official `VoiceActivity`
    /// event's level and `VOICE` flag.
    pub fn meter(&self) -> (f32, bool) {
        (
            f32::from_bits(self.level.load(Ordering::Acquire)),
            self.voice.load(Ordering::Acquire),
        )
    }
    pub(crate) fn set_meter(&self, level: f32, voice: bool) {
        self.level.store(level.to_bits(), Ordering::Release);
        self.voice.store(voice, Ordering::Release);
    }
}

/// What the processor is set to, compared each frame with the prefs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Settings {
    suppression: Suppression,
    echo: bool,
    room_echo: bool,
    agc: bool,
}

/// What the worker sends DeepFilterNet's thread. A frame goes by value through the bounded channel; boxing it would
/// allocate fifty times a second.
#[allow(clippy::large_enum_variant)]
enum ToDeep {
    Frame(u64, Frame),
    /// A gap in the microphone: forget what came before.
    Reset,
}

/// DeepFilterNet 3 on a thread of its own. libDF's model holds `Rc`s, so it is built, run and dropped on that
/// thread; the worker hands it each frame and takes the frame back. It loads there too, so choosing it never stalls
/// the call.
///
/// While the model loads, and while it cannot keep up, the voice goes through WebRTC's noise suppressor (Standard)
/// instead, on the same delayed frames so the timing stays one. A frame the model hands back late starts a hold:
/// the model is left alone for `HOLD_FRAMES` (twice as long each time it falls behind again soon after, up to
/// `MAX_HOLD_FRAMES`), then restarts, warms up on `WARM_FRAMES` frames, and takes over with a cross-fade. Switching
/// for every late frame (to the microphone, level-matched) swapped between suppressed and unsuppressed audio dozens
/// of times a minute on a busy machine: abrupt level changes, and noise let through at full level.
struct Deep {
    send: mpsc::SyncSender<ToDeep>,
    receive: mpsc::Receiver<(u64, Frame, u32)>,
    ready: Arc<AtomicBool>,
    failed: Arc<AtomicBool>,
    sequence: u64,
    /// The model's output delay in samples, set once it has loaded.
    delay: Arc<AtomicU32>,
    /// The captured frames delayed by as much as the model delays its output, for the standard suppressor: sent as
    /// captured, a frame jumped about 30 ms ahead of the model's frames around it and that much speech played twice.
    line: DelayLine,
    /// The gain the model's input is brought up by, and the microphone's speech level it follows.
    level: ModelLevel,
    /// The microphone is too quiet for the model (`QUIET_ENTER_DBFS`): the standard suppressor carries the voice while
    /// the model keeps running beside it. `None` until the level has settled; the standard suppressor carries it then.
    quiet: Option<bool>,
    /// The frame of the last hand-over between the model and the standard suppressor for the microphone's level.
    switched_at: u64,
    /// Frames the standard suppressor carried in the model's place, and hand-overs for the microphone's level.
    standard_frames: u64,
    handovers: u64,
    /// WebRTC's noise suppressor over the delayed frames, always running so it knows the noise when it is needed.
    standard: AudioProcessing,
    state: DeepState,
    reset_pending: bool,
    /// Frames since the model started.
    frame: u64,
    /// When the model last fell behind, and the hold it got then.
    last_behind: Option<(u64, u64)>,
    /// How long the model took per frame (microseconds) while it ran: the longest and the sum, with the count.
    took_max: u32,
    took_sum: u64,
    took_count: u32,
}

/// Who suppresses the noise now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DeepState {
    /// The model, every frame on time.
    Model,
    /// The standard suppressor until frame `until`; the model is left alone.
    Held { until: u64 },
    /// The standard suppressor while the restarted model warms up: `left` frames to go.
    Warming { left: u32 },
}

/// The microphone's speech level, and the gain that brings the model's input to the level it works at.
///
/// DeepFilterNet 3 judges speech by its absolute level: fed speech of -40 dBFS or quieter (active RMS), with the room
/// 30 dB under it or no noise at all, its local SNR estimate sits at the bottom of its range (-15 dB) and every hop,
/// speech included, leaves it at the attenuation limit (-18 dB); only from about -20 dBFS does it let clean speech
/// through whole (`quiet_lab::deepfilternet_against_input_level`). Gain control after it cannot make that up: its
/// speech detector does not trust the attenuated speech and its gain is capped by the noise floor. The input is
/// brought up by a gain that follows the microphone's speech level as WebRTC's AGC2 estimates it (its RNN voice
/// detector and speech level estimator, over speech only, so it holds through pauses and moves over seconds), and
/// the model's output is taken back down by the same gain, delayed as the model delays it, so what leaves the model
/// is at the microphone's level.
struct ModelLevel {
    vad: sonora_agc2::vad_wrapper::VoiceActivityDetectorWrapper,
    speech: sonora_agc2::speech_level_estimator::SpeechLevelEstimator,
    /// The gain on the last sample sent to the model, dB.
    gain_db: f32,
    /// The gain each sample went into the model with, delayed as the model delays its output.
    gains: DelayLine,
    /// 10 ms blocks in a row the voice detector put under even odds of speech.
    unvoiced_blocks: u32,
    /// 10 ms blocks since the estimator first trusted its level.
    settling_blocks: u32,
}

/// The speech level (dBFS, as AGC2's estimator reads it: the mean of 10 ms RMS levels over speech) the model's input
/// is brought to. AGC2's estimator reads the bench's talker about 11 dB under its active level, so this is about
/// -5 dBFS active, 15 dB above where the model starts passing clean speech whole: a sentence well under the estimate
/// is still passed. At -26 and -21 the quieter sentences of a talker whose level wanders fell back under that edge,
/// and voiced frames jumped by more than 10 dB 126 to 272 times in a minute; from -16 on, none did
/// (`capture_lab::sweep_model_level`). A calibration of the Krisp stand-in, not a value of the official client.
const MODEL_SPEECH_DBFS: f32 = -16.0;
/// The most the model's input is raised: a microphone whose speech reads -71 dBFS.
const MAX_MODEL_BOOST_DB: f32 = 45.0;
/// The most the gain moves per frame (a 20 ms ramp each time): the estimate moves over seconds, but its first
/// reliable reading can be tens of dB off its starting value.
const MODEL_GAIN_STEP_DB: f32 = 1.0;

#[cfg(test)]
pub(crate) static MODEL_SPEECH_OVERRIDE: std::sync::Mutex<Option<f32>> =
    std::sync::Mutex::new(None);

fn model_speech_dbfs() -> f32 {
    #[cfg(test)]
    if let Some(level) = *MODEL_SPEECH_OVERRIDE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
    {
        return level;
    }
    MODEL_SPEECH_DBFS
}

/// The model's boost and the microphone's speech level as the model's estimator reads it (dB, as f32 bits), and the
/// frames the standard suppressor carried in its place, for the call's tally.
pub(crate) static DEEP_BOOST: AtomicU32 = AtomicU32::new(0);
pub(crate) static DEEP_SPEECH_LEVEL: AtomicU32 = AtomicU32::new(0xC2C8_0000);
pub(crate) static DEEP_STANDARD_FRAMES: AtomicU64 = AtomicU64::new(0);
/// Hand-overs between the model and the standard suppressor for the microphone's level, process-wide.
pub(crate) static DEEP_LEVEL_HANDOVERS: AtomicU64 = AtomicU64::new(0);

/// A microphone whose speech the estimator reads under `QUIET_ENTER_DBFS` goes through the standard suppressor
/// instead of the model, until it reads over `QUIET_LEAVE_DBFS`; the first choice, once the level has settled, is
/// made against `QUIET_LEAVE_DBFS`. Even brought up to its level, the model sent every bench talker read at -41.6 dBFS
/// or under worse than the standard suppressor (`capture_lab::sweep_quiet_microphone`, `sweep_quiet_edge`): the quiet
/// call profile (-58.5) and -40 dBFS in a quiet room (-49.4) with a wider spread per five seconds and more dips,
/// -40 dBFS over -60 dBFS noise (-44.9) 3 dB quieter with more dips, -45 and -50 dBFS over -60 and -50 dBFS noise
/// (-47.8, -49.7, -41.8) with tens of level jumps the standard suppressor did not make. Read at -39.9 and over (-33
/// and -30 dBFS over -60 dBFS noise, -40 to -30 dBFS over -50 dBFS noise, every talker at -26 dBFS or louder) it
/// matched it within 3 dB, with less noise left. The edges are 4 dB apart: -30 dBFS in a quiet room reads about -41
/// over a two-minute call and crossed a 2 dB band five times. A calibration of the Krisp stand-in, not a value of the
/// official client.
const QUIET_ENTER_DBFS: f32 = -43.0;
const QUIET_LEAVE_DBFS: f32 = -39.0;
/// A hand-over between the model and the standard suppressor waits for a pause of 200 ms (20 blocks the voice
/// detector puts under even odds), at least 5 s after the last one.
const SWITCH_PAUSE_BLOCKS: u32 = 20;
const SWITCH_DWELL_FRAMES: u64 = 250;
/// The first choice between the model and the standard suppressor waits 3 s past the estimator's first 400 ms of
/// speech: decided at once, a sentence's loud opening put a bench talker read at -44.9 dBFS later on the model, to be
/// handed back 5 s after.
const SETTLE_BLOCKS: u32 = 300;

#[cfg(test)]
pub(crate) static QUIET_FALLBACK_OFF: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

fn quiet_fallback() -> bool {
    #[cfg(test)]
    if QUIET_FALLBACK_OFF.load(Ordering::Relaxed) {
        return false;
    }
    true
}

impl ModelLevel {
    fn new(delay: usize) -> Self {
        // AGC2's estimator starts from `-20 - initial_gain - headroom` dBFS: 0 and 0 start it at -20 dBFS, no boost.
        let config = sonora_agc2::speech_level_estimator::AdaptiveDigitalConfig {
            headroom_db: 0.0,
            max_gain_db: 0.0,
            initial_gain_db: 0.0,
            max_gain_change_db_per_second: 1.0,
            max_output_noise_level_dbfs: -50.0,
        };
        Self {
            vad: sonora_agc2::vad_wrapper::VoiceActivityDetectorWrapper::new(
                sonora_simd::detect_backend(),
                48_000,
            ),
            speech: sonora_agc2::speech_level_estimator::SpeechLevelEstimator::new(
                &config,
                sonora_agc2::common::ADJACENT_SPEECH_FRAMES_THRESHOLD,
            ),
            gain_db: 0.0,
            gains: DelayLine::new(delay),
            unvoiced_blocks: 0,
            settling_blocks: 0,
        }
    }

    /// Updates the level from the captured frame and gives back the frame at the model's level, with the gains the
    /// model's output frame (delayed) went in with.
    fn fit(&mut self, captured: &Frame) -> (Frame, Frame) {
        for block in captured.as_chunks::<BLOCK>().0 {
            let s16: [f32; BLOCK] = std::array::from_fn(|i| block[i] * 32768.0);
            let probability = self.vad.analyze(&s16);
            let power = s16.iter().map(|s| s * s).sum::<f32>() / BLOCK as f32;
            let rms_dbfs = sonora_agc2::common::float_s16_to_dbfs(power.sqrt());
            self.speech.update(rms_dbfs, probability);
            if self.speech.is_confident() {
                self.settling_blocks = self.settling_blocks.saturating_add(1);
            }
            self.unvoiced_blocks = if probability < 0.5 {
                self.unvoiced_blocks.saturating_add(1)
            } else {
                0
            };
        }
        DEEP_SPEECH_LEVEL.store(self.speech.level_dbfs().to_bits(), Ordering::Relaxed);
        // The estimate starts at -20 dBFS (no boost) and takes the microphone's level after 120 ms of speech.
        let target =
            (model_speech_dbfs() - self.speech.level_dbfs()).clamp(0.0, MAX_MODEL_BOOST_DB);
        let start = db_to_gain(self.gain_db);
        self.gain_db += (target - self.gain_db).clamp(-MODEL_GAIN_STEP_DB, MODEL_GAIN_STEP_DB);
        DEEP_BOOST.store(self.gain_db.to_bits(), Ordering::Relaxed);
        let end = db_to_gain(self.gain_db);
        let gains: Frame = std::array::from_fn(|i| start + (end - start) * (i + 1) as f32 / 960.0);
        let mut fitted = *captured;
        for (sample, gain) in fitted.iter_mut().zip(&gains) {
            *sample *= gain;
        }
        (fitted, self.gains.shift(&gains))
    }

    /// The estimator has heard enough speech (400 ms) to trust its level.
    fn confident(&self) -> bool {
        self.speech.is_confident()
    }

    /// The estimate has followed the talker for `SETTLE_BLOCKS` past its first 400 ms of speech: the opening of a
    /// sentence, louder than its end, no longer weighs on it alone.
    fn settled(&self) -> bool {
        self.settling_blocks >= SETTLE_BLOCKS
    }

    fn speech_dbfs(&self) -> f32 {
        self.speech.level_dbfs()
    }

    /// The talker has paused long enough for a hand-over.
    fn paused(&self) -> bool {
        self.unvoiced_blocks >= SWITCH_PAUSE_BLOCKS
    }
}

/// The model's output frame back at the microphone's level (the boost is never below 0 dB; the delay line's first
/// zeros are the silence before the first frame).
fn unfit(enhanced: &mut Frame, gains: &Frame) {
    for (sample, gain) in enhanced.iter_mut().zip(gains) {
        *sample /= gain.max(1.0);
    }
}

fn db_to_gain(db: f32) -> f32 {
    10f32.powf(db / 20.0)
}

/// The first hold after the model falls behind: two seconds.
const HOLD_FRAMES: u64 = 100;
/// The longest hold: thirty seconds.
const MAX_HOLD_FRAMES: u64 = 1_500;
/// Falling behind again within this many frames of the last hold's end (a minute) doubles the hold.
const RELAPSE_FRAMES: u64 = 3_000;
/// Frames a restarted model runs before it is heard: its recurrent state and look-ahead settle in about 100 ms.
const WARM_FRAMES: u32 = 5;

/// A fixed delay over frames: what went in `len` samples ago comes out.
struct DelayLine {
    samples: std::collections::VecDeque<f32>,
    len: usize,
}

impl DelayLine {
    fn new(len: usize) -> Self {
        Self {
            samples: std::iter::repeat_n(0.0, len).collect(),
            len,
        }
    }

    /// Changes the delay, keeping the newest history.
    fn set_len(&mut self, len: usize) {
        while self.samples.len() > len {
            self.samples.pop_front();
        }
        while self.samples.len() < len {
            self.samples.push_front(0.0);
        }
        self.len = len;
    }

    /// Takes `frame` in and gives back the frame from `len` samples before.
    fn shift(&mut self, frame: &Frame) -> Frame {
        self.samples.extend(frame.iter().copied());
        let mut out = [0.0; 960];
        for value in &mut out {
            *value = self.samples.pop_front().unwrap_or(0.0);
        }
        out
    }
}

/// DeepFilterNet 3's output delay at 48 kHz until the loaded model tells its own: the STFT's
/// `fft_size - hop_size` (960 - 480) and `lookahead` (2) hops of 480 (`libDF/src/tract.rs` `DfTract`).
const DEEP_DEFAULT_DELAY: usize = 1440;

/// How long the worker waits for a frame back: the model takes a few milliseconds of its 20.
const DEEP_WAIT: Duration = Duration::from_millis(15);

/// How DeepFilterNet is run: its attenuation limit, and the local SNR thresholds (dB) below which it treats a hop
/// as noise only (and applies its full attenuation), above which it leaves a hop as it is, and above which it skips
/// its second (deep filtering) stage.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct DeepTuning {
    pub atten_lim_db: f32,
    pub min_db_thresh: f32,
    pub max_db_erb_thresh: f32,
    pub max_db_df_thresh: f32,
}

impl DeepTuning {
    pub(crate) const CALL: DeepTuning = DeepTuning {
        atten_lim_db: 18.0,
        min_db_thresh: -10.0,
        max_db_erb_thresh: 30.0,
        max_db_df_thresh: 20.0,
    };
}

/// The bench's override of [`DeepTuning::CALL`] for the next model loaded.
#[cfg(test)]
pub(crate) static DEEP_TUNING: std::sync::Mutex<Option<DeepTuning>> = std::sync::Mutex::new(None);

fn deep_tuning() -> DeepTuning {
    #[cfg(test)]
    if let Some(tuning) = *DEEP_TUNING.lock().unwrap_or_else(|e| e.into_inner()) {
        return tuning;
    }
    DeepTuning::CALL
}

#[cfg(test)]
thread_local! {
    /// The bench's stall for models started on this thread: (every, ms), the model thread sleeping `ms` on one frame
    /// in every `every` (0: never), as a machine too busy to run it would.
    pub(crate) static DEEP_STALL: std::cell::Cell<(u32, u32)> = const { std::cell::Cell::new((0, 0)) };
}

/// Frames DeepFilterNet did not hand back in time, process-wide (the call's debug log and the level lab).
pub(crate) static DEEP_FALLBACKS: AtomicU64 = AtomicU64::new(0);

impl Deep {
    fn start() -> Option<Self> {
        let (send, frames) = mpsc::sync_channel::<ToDeep>(4);
        let (results, receive) = mpsc::sync_channel(4);
        let ready = Arc::new(AtomicBool::new(false));
        let failed = Arc::new(AtomicBool::new(false));
        let delay = Arc::new(AtomicU32::new(DEEP_DEFAULT_DELAY as u32));
        let (thread_ready, thread_failed) = (ready.clone(), failed.clone());
        let thread_delay = delay.clone();
        #[cfg(test)]
        let stall = DEEP_STALL.with(std::cell::Cell::get);
        std::thread::Builder::new()
            .name("dc-voice-denoise".into())
            .spawn(move || {
                // The worker waits on this thread every frame: it gets the worker's MMCSS "Pro Audio" class, or a
                // screen share's encoder and renderer at normal priority push it past its deadline.
                let _audio_priority = dc_media::throttle::AudioPriority::acquire();
                let tuning = deep_tuning();
                // Retain some of a consonant even if the model classifies it as noise.
                let params = df::tract::RuntimeParams::default_with_ch(1)
                    .with_atten_lim(tuning.atten_lim_db)
                    .with_thresholds(
                        tuning.min_db_thresh,
                        tuning.max_db_erb_thresh,
                        tuning.max_db_df_thresh,
                    );
                // The bundled DeepFilterNet 3 model (`default-model`); a bad archive panics here, which drops the
                // channels and leaves the standard suppressor in its place.
                let mut model =
                    match df::tract::DfTract::new(df::tract::DfParams::default(), &params) {
                        Ok(model) => model,
                        Err(error) => {
                            warn!("DeepFilterNet could not load: {error}");
                            thread_failed.store(true, Ordering::Release);
                            return;
                        }
                    };
                let model_delay = model.fft_size.saturating_sub(model.hop_size)
                    + model.lookahead * model.hop_size;
                thread_delay.store(model_delay as u32, Ordering::Release);
                // A restart starts again from this copy. `DfTract::init` refills the noisy-spectrum history without
                // emptying it, so each restart made the model read that history 50 ms further back (5 hops) while the
                // rest of its output stayed current: after a few unmutes the voice went out twice, a lagging copy
                // under the current one. A copy also restarts the recurrent and STFT state, which `init` keeps.
                let fresh = model.clone();
                thread_ready.store(true, Ordering::Release);
                // The worker dropping its end ends the thread.
                while let Ok(message) = frames.recv() {
                    match message {
                        ToDeep::Reset => model = fresh.clone(),
                        ToDeep::Frame(sequence, mut frame) => {
                            let started = Instant::now();
                            #[cfg(test)]
                            if stall.0 > 0 && sequence % u64::from(stall.0) == 0 {
                                std::thread::sleep(Duration::from_millis(u64::from(stall.1)));
                            }
                            for block in frame.as_chunks_mut::<BLOCK>().0 {
                                let mut output = [0.0; BLOCK];
                                let noisy = ndarray::ArrayView2::from_shape((1, BLOCK), &*block);
                                let enhanced =
                                    ndarray::ArrayViewMut2::from_shape((1, BLOCK), &mut output[..]);
                                if let (Ok(noisy), Ok(enhanced)) = (noisy, enhanced) {
                                    match model.process(noisy, enhanced) {
                                        Ok(_) => block.copy_from_slice(&output),
                                        Err(error) => {
                                            debug!(
                                                "DeepFilterNet could not process a block: {error}"
                                            )
                                        }
                                    }
                                }
                            }
                            let took =
                                started.elapsed().as_micros().min(u128::from(u32::MAX)) as u32;
                            if results.send((sequence, frame, took)).is_err() {
                                return;
                            }
                        }
                    }
                }
            })
            .ok()?;
        Some(Self {
            send,
            receive,
            ready,
            failed,
            sequence: 0,
            delay,
            line: DelayLine::new(DEEP_DEFAULT_DELAY),
            level: ModelLevel::new(DEEP_DEFAULT_DELAY),
            quiet: None,
            switched_at: 0,
            standard_frames: 0,
            handovers: 0,
            standard: webrtc(standard_config()),
            state: DeepState::Warming { left: WARM_FRAMES },
            reset_pending: false,
            frame: 0,
            last_behind: None,
            took_max: 0,
            took_sum: 0,
            took_count: 0,
        })
    }

    fn ready(&self) -> bool {
        self.ready.load(Ordering::Acquire) && !self.failed.load(Ordering::Acquire)
    }

    /// The frame through the model; or, while the model loads, warms up or is held after falling behind, through
    /// the standard suppressor, delayed as much as the model's output.
    fn process(&mut self, frame: &mut Frame) {
        self.frame += 1;
        let delay = self.delay.load(Ordering::Acquire) as usize;
        if delay != self.line.len {
            self.line.set_len(delay);
            self.level.gains.set_len(delay);
        }
        let captured = *frame;
        *frame = self.line.shift(&captured);
        let (captured, gains) = self.level.fit(&captured);
        apply_gain(&mut self.standard, frame);
        // Late answers are dropped, so the model can catch up.
        while self.receive.try_recv().is_ok() {}
        if !self.ready() {
            self.count_standard();
            return;
        }
        // The model's frame, and how much of it was heard at the end of the last frame (0: the standard suppressor's).
        let mut model: Option<(Frame, f32)> = None;
        match self.state {
            DeepState::Held { until } => {
                if self.frame >= until {
                    self.reset_pending = true;
                    self.state = DeepState::Warming { left: WARM_FRAMES };
                }
            }
            // Until the microphone's speech level is known (400 ms of speech), the model's input could not be brought
            // to its level and a quiet microphone would come out of it at the attenuation limit: the standard
            // suppressor carries the voice, and the model starts afresh once the level is known.
            DeepState::Warming { .. } if !self.level.confident() => self.reset_pending = true,
            DeepState::Warming { left } => match self.enhance(captured) {
                Some(mut enhanced) if left == 0 => {
                    unfit(&mut enhanced, &gains);
                    if self.last_behind.is_some() {
                        debug!("DeepFilterNet keeps up again; standard noise suppression off");
                    }
                    self.state = DeepState::Model;
                    model = Some((enhanced, 0.0));
                }
                Some(_) => self.state = DeepState::Warming { left: left - 1 },
                None => self.fall_behind(),
            },
            DeepState::Model => match self.enhance(captured) {
                Some(mut enhanced) => {
                    unfit(&mut enhanced, &gains);
                    let heard = if self.quiet == Some(false) { 1.0 } else { 0.0 };
                    model = Some((enhanced, heard));
                }
                None => self.fall_behind(),
            },
        }
        let Some((enhanced, from)) = model else {
            self.count_standard();
            return;
        };
        self.follow_level();
        let to = if self.quiet == Some(false) { 1.0 } else { 0.0 };
        if from == 1.0 && to == 1.0 {
            *frame = enhanced;
        } else {
            // A 20 ms cross-fade between the standard suppressor and the model, either way.
            for (i, (out, wet)) in frame.iter_mut().zip(enhanced).enumerate() {
                let mix = from + (to - from) * (i + 1) as f32 / 960.0;
                *out = mix * wet + (1.0 - mix) * *out;
            }
        }
        if to == 0.0 {
            self.count_standard();
        }
    }

    fn count_standard(&mut self) {
        self.standard_frames += 1;
        DEEP_STANDARD_FRAMES.fetch_add(1, Ordering::Relaxed);
    }

    /// Hands the voice to the standard suppressor while the microphone is too quiet for the model, and back once it
    /// is not: first once its level has settled (the standard suppressor carries the voice until then), each time in
    /// a pause, and not within `SWITCH_DWELL_FRAMES` of the last hand-over.
    fn follow_level(&mut self) {
        let level = self.level.speech_dbfs();
        let Some(quiet) = self.quiet else {
            if quiet_fallback() && !(self.level.settled() && self.level.paused()) {
                return;
            }
            let quiet = quiet_fallback() && level < QUIET_LEAVE_DBFS;
            debug!(
                speech_db = level,
                standard = quiet,
                "DeepFilterNet: microphone speech level known"
            );
            self.quiet = Some(quiet);
            self.switched_at = self.frame;
            return;
        };
        if !self.level.paused() || self.frame < self.switched_at + SWITCH_DWELL_FRAMES {
            return;
        }
        let now = if quiet {
            level < QUIET_LEAVE_DBFS
        } else {
            quiet_fallback() && level < QUIET_ENTER_DBFS
        };
        if now != quiet {
            self.quiet = Some(now);
            self.switched_at = self.frame;
            DEEP_LEVEL_HANDOVERS.fetch_add(1, Ordering::Relaxed);
            self.handovers += 1;
            debug!(
                speech_db = level,
                standard = now,
                handovers = self.handovers,
                standard_frames = self.standard_frames,
                "DeepFilterNet: microphone speech level crossed; hand-over"
            );
        }
    }

    /// The model missed a frame: the standard suppressor (already in `frame`) takes over for a hold.
    fn fall_behind(&mut self) {
        DEEP_FALLBACKS.fetch_add(1, Ordering::Relaxed);
        let hold = match self.last_behind {
            Some((at, hold)) if self.frame.saturating_sub(at + hold) < RELAPSE_FRAMES => {
                (hold * 2).min(MAX_HOLD_FRAMES)
            }
            _ => HOLD_FRAMES,
        };
        let mean = self.took_sum / u64::from(self.took_count.max(1));
        debug!(
            hold_ms = hold * 20,
            model_mean_us = mean,
            model_max_us = self.took_max,
            frames = self.took_count,
            "DeepFilterNet fell behind; standard noise suppression for a while"
        );
        (self.took_max, self.took_sum, self.took_count) = (0, 0, 0);
        self.last_behind = Some((self.frame, hold));
        self.state = DeepState::Held {
            until: self.frame + hold,
        };
    }

    fn enhance(&mut self, captured: Frame) -> Option<Frame> {
        if self.reset_pending {
            self.send.try_send(ToDeep::Reset).ok()?;
            self.reset_pending = false;
        }
        self.sequence += 1;
        self.send
            .try_send(ToDeep::Frame(self.sequence, captured))
            .ok()?;
        let deadline = Instant::now() + DEEP_WAIT;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.receive.recv_timeout(left) {
                Ok((sequence, done, took)) if sequence == self.sequence => {
                    self.took_max = self.took_max.max(took);
                    self.took_sum += u64::from(took);
                    self.took_count = self.took_count.saturating_add(1);
                    return Some(done);
                }
                // A frame that came back too late for its turn is dropped.
                Ok(_) => continue,
                Err(_) => return None,
            }
        }
    }

    /// A gap in the microphone: the model and the standard suppressor start again, and the model warms up.
    fn reset(&mut self) {
        self.line = DelayLine::new(self.line.len);
        // The microphone's level carries across the gap; the gains in flight belong to the model's old frames.
        self.level.gains = DelayLine::new(self.line.len);
        let config = StreamConfig::new(48_000, 1);
        self.standard.initialize(config, config, config, config);
        self.reset_pending = true;
        if !matches!(self.state, DeepState::Held { .. }) {
            self.state = DeepState::Warming { left: WARM_FRAMES };
        }
    }
}

pub(crate) struct Processor {
    webrtc: AudioProcessing,
    room: Option<crate::dereverb::Dereverb>,
    deep: Option<Deep>,
    /// WebRTC's AGC2, adaptive digital only, last in the chain.
    gain: Option<AudioProcessing>,
    settings: Option<Settings>,
    /// Energy after echo cancellation and noise suppression, before gain control, since the last
    /// [`Processor::take_suppressed_energy`].
    suppressed: f64,
}

pub(crate) fn webrtc(config: Config) -> AudioProcessing {
    AudioProcessing::builder()
        .config(config)
        .capture_config(StreamConfig::new(48_000, 1))
        .render_config(StreamConfig::new(48_000, 1))
        .build()
}

/// The desktop client's AGC2 parameters (754712 `eQ`), which its `nn()` applies whenever automatic gain control
/// is on, whatever noise suppression is chosen. AGC2 raises its gain only after a run of frames its voice detector
/// is confident are speech (sonora-agc2 `AdaptiveDigitalGainController`), so a pause after a denoiser does not build
/// up a boost; a slower, lower-capped AGC behind the denoiser left speech 10-12 dB quieter than the desktop client
/// for the first seconds of a call.
pub(crate) fn gain_config() -> Config {
    Config {
        gain_controller2: Some(GainController2 {
            input_volume_controller: false,
            adaptive_digital: Some(AdaptiveDigital {
                headroom_db: 5.0,
                max_gain_db: 50.0,
                initial_gain_db: 15.0,
                max_gain_change_db_per_second: 6.0,
                max_output_noise_level_dbfs: -50.0,
            }),
            fixed_digital: FixedDigital { gain_db: 0.0 },
        }),
        ..Default::default()
    }
}

fn webrtc_config(settings: Settings) -> Config {
    Config {
        echo_canceller: settings.echo.then_some(EchoCanceller {
            enforce_high_pass_filtering: true,
            transparent_mode: sonora::config::TransparentModeType::Hmm,
        }),
        noise_suppression: (settings.suppression == Suppression::Standard)
            .then(standard_suppression),
        ..Default::default()
    }
}

/// Standard: WebRTC's noise suppressor.
fn standard_suppression() -> NoiseSuppression {
    NoiseSuppression {
        // The high (18 dB) setting can mistake the quiet part of a word for
        // background, then release it at full level. WebRTC's default is 12 dB.
        level: NoiseSuppressionLevel::Moderate,
        ..Default::default()
    }
}

/// The standard suppressor alone, DeepFilterNet's stand-in while it cannot run.
fn standard_config() -> Config {
    Config {
        noise_suppression: Some(standard_suppression()),
        ..Default::default()
    }
}

/// The frame through a capture-only processor (gain control, or the standard suppressor), in place.
fn apply_gain(gain: &mut AudioProcessing, frame: &mut Frame) {
    for block in frame.as_chunks_mut::<BLOCK>().0 {
        let mut output = [0.0; BLOCK];
        if gain
            .process_capture_f32(&[&block[..]], &mut [&mut output])
            .is_ok()
        {
            block.copy_from_slice(&output);
        }
    }
}

fn clean(sample: &mut f32) {
    *sample = if sample.is_finite() {
        sample.clamp(-1.0, 1.0)
    } else {
        0.0
    };
}

impl Processor {
    pub fn new() -> Self {
        Self {
            webrtc: webrtc(Config::default()),
            room: None,
            deep: None,
            gain: None,
            settings: None,
            suppressed: 0.0,
        }
    }

    /// The energy between noise suppression and gain control since the last call, for the call's debug log.
    pub fn take_suppressed_energy(&mut self) -> f64 {
        std::mem::take(&mut self.suppressed)
    }

    /// Follows the prefs: WebRTC's config when echo or Standard changes, DeepFilterNet loaded for Krisp and
    /// dropped when another choice is made.
    fn follow(&mut self, prefs: &ProcessingPrefs) {
        let settings = Settings {
            suppression: prefs.suppression(),
            echo: prefs.echo_cancellation(),
            room_echo: prefs.room_echo(),
            agc: prefs.automatic_gain_control(),
        };
        if self.settings == Some(settings) {
            return;
        }
        debug!(?settings, "voice microphone processing");
        let webrtc_changed = self.settings.is_none_or(|old| {
            old.echo != settings.echo
                || (old.suppression == Suppression::Standard)
                    != (settings.suppression == Suppression::Standard)
        });
        if webrtc_changed {
            self.webrtc.apply_config(webrtc_config(settings));
        }
        if !settings.agc {
            self.gain = None;
        } else if self.gain.is_none() {
            self.gain = Some(webrtc(gain_config()));
        }
        if !settings.room_echo {
            self.room = None;
        } else if self.room.is_none() {
            self.room = Some(crate::dereverb::Dereverb::new());
        }
        if settings.suppression == Suppression::DeepFilterNet {
            if self.deep.is_none() {
                self.deep = Deep::start();
            }
        } else {
            self.deep = None;
            DEEP_BOOST.store(0f32.to_bits(), Ordering::Relaxed);
        }
        self.settings = Some(settings);
    }

    /// A gap in the microphone (mute, a reopened device): the processors forget what came before.
    pub fn reset(&mut self) {
        let config = StreamConfig::new(48_000, 1);
        self.webrtc.initialize(config, config, config, config);
        if self.room.is_some() {
            self.room = Some(crate::dereverb::Dereverb::new());
        }
        if let Some(deep) = &mut self.deep {
            deep.reset();
        }
    }

    /// What the speakers are about to play, the echo canceller's reference.
    pub fn render(&mut self, frame: &Frame, prefs: &ProcessingPrefs) {
        self.follow(prefs);
        if !self.settings.is_some_and(|settings| settings.echo) {
            return;
        }
        let mut output = [0.0; BLOCK];
        for block in frame.as_chunks::<BLOCK>().0 {
            if self
                .webrtc
                .process_render_f32(&[block], &mut [&mut output])
                .is_err()
            {
                debug!("echo cancellation could not take the speakers' audio");
                return;
            }
        }
    }

    /// The microphone's frame, processed in place.
    pub fn capture(&mut self, frame: &mut Frame, prefs: &ProcessingPrefs) {
        self.follow(prefs);
        let Some(settings) = self.settings else {
            return;
        };
        frame.iter_mut().for_each(clean);
        let use_webrtc = settings.echo || settings.suppression == Suppression::Standard;
        for block in frame.as_chunks_mut::<BLOCK>().0 {
            if use_webrtc {
                let mut output = [0.0; BLOCK];
                let processed = self
                    .webrtc
                    .process_capture_f32(&[&block[..]], &mut [&mut output]);
                match processed {
                    Ok(()) => block.copy_from_slice(&output),
                    Err(_) => debug!("WebRTC could not process the microphone"),
                }
            }
            if let Some(room) = &mut self.room {
                room.block(block);
            }
        }
        if let Some(deep) = &mut self.deep {
            deep.process(frame);
        }
        self.suppressed += frame
            .iter()
            .map(|s| f64::from(*s) * f64::from(*s))
            .sum::<f64>();
        if let Some(gain) = &mut self.gain {
            apply_gain(gain, frame);
        }
        frame.iter_mut().for_each(clean);
    }

    /// DeepFilterNet is loaded and running (tests, and the log).
    #[cfg(test)]
    pub(crate) fn deep_ready(&self) -> bool {
        self.deep.as_ref().is_some_and(Deep::ready)
    }

    /// The microphone's speech level as DeepFilterNet's estimator reads it, the frames the standard suppressor
    /// carried in its place and the hand-overs for the microphone's level (the bench).
    #[cfg(test)]
    pub(crate) fn deep_counts(&self) -> Option<(f32, u64, u64)> {
        self.deep.as_ref().map(|deep| {
            (
                deep.level.speech_dbfs(),
                deep.standard_frames,
                deep.handovers,
            )
        })
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_delay_line_gives_back_what_went_in_its_length_before() {
        let mut line = super::DelayLine::new(1440);
        let frame = |n: usize| -> crate::Frame { std::array::from_fn(|i| (n * 960 + i) as f32) };
        // 1440 samples of silence first, then sample k of the input comes out 1440 samples later.
        let first = line.shift(&frame(0));
        assert!(first.iter().all(|value| *value == 0.0));
        let second = line.shift(&frame(1));
        assert!(second[..480].iter().all(|value| *value == 0.0));
        assert_eq!(second[480], 0.0);
        assert_eq!(second[481], 1.0);
        let third = line.shift(&frame(2));
        assert_eq!(third[0], 480.0);
        // A shorter delay keeps the newest history and stays continuous.
        line.set_len(960);
        let fourth = line.shift(&frame(3));
        assert_eq!(fourth[0], 1920.0);
    }

    use super::*;

    /// The desktop client's AGC2 (754712 `eQ`): adaptive digital only, 5 dB headroom, up to 50 dB of gain starting
    /// at 15 dB and moving at most 6 dB a second, noise held under -50 dBFS, no fixed gain.
    #[test]
    fn gain_control_follows_the_desktop_clients_agc2() {
        let gain = gain_config().gain_controller2.unwrap();
        assert!(!gain.input_volume_controller, "enableAnalog: false");
        let adaptive = gain.adaptive_digital.unwrap();
        assert_eq!(adaptive.headroom_db, 5.0);
        assert_eq!(adaptive.max_gain_db, 50.0);
        assert_eq!(adaptive.initial_gain_db, 15.0);
        assert_eq!(adaptive.max_gain_change_db_per_second, 6.0);
        assert_eq!(adaptive.max_output_noise_level_dbfs, -50.0);
        assert_eq!(gain.fixed_digital.gain_db, 0.0);
    }

    /// Every suppression choice gets the same gain control, and turning AGC off drops it.
    #[test]
    fn every_suppression_choice_gets_the_same_gain_control() {
        for suppression in [
            Suppression::None,
            Suppression::Standard,
            Suppression::DeepFilterNet,
        ] {
            let prefs = ProcessingPrefs::new();
            prefs.set_suppression(suppression);
            prefs.set_automatic_gain_control(true);
            let mut processor = Processor::new();
            processor.follow(&prefs);
            assert!(processor.gain.is_some(), "{suppression:?}");
            prefs.set_automatic_gain_control(false);
            processor.follow(&prefs);
            assert!(processor.gain.is_none(), "{suppression:?}");
        }
    }

    /// A model that does not answer in time: the standard suppressor carries the voice from that frame on, the model
    /// is left alone (and not waited on) for the hold, and falling behind again soon after doubles the hold.
    #[test]
    fn a_late_denoiser_hands_over_to_the_standard_suppressor_for_a_hold() {
        let (send, requests) = mpsc::sync_channel(64);
        let (_results, receive) = mpsc::sync_channel(1);
        // A restarted model is fed once the microphone's speech level is known.
        let mut level = ModelLevel::new(0);
        let talk = crate::level_lab::scaled(&crate::level_lab::speech(2.0), -26.0);
        for chunk in talk.as_chunks::<960>().0 {
            level.fit(chunk);
        }
        assert!(level.confident());
        let mut deep = Deep {
            send,
            receive,
            ready: Arc::new(AtomicBool::new(true)),
            failed: Arc::new(AtomicBool::new(false)),
            sequence: 0,
            delay: Arc::new(AtomicU32::new(0)),
            line: DelayLine::new(0),
            level,
            quiet: None,
            switched_at: 0,
            standard_frames: 0,
            handovers: 0,
            standard: webrtc(standard_config()),
            state: DeepState::Model,
            reset_pending: false,
            frame: 0,
            last_behind: None,
            took_max: 0,
            took_sum: 0,
            took_count: 0,
        };
        let mut reference = webrtc(standard_config());
        let mut seed = 5u32;
        let mut next = move || -> Frame {
            std::array::from_fn(|_| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                ((seed >> 8) as f32 / (1u32 << 24) as f32 - 0.5) * 0.2
            })
        };
        let mut step = |deep: &mut Deep| {
            let input = next();
            let (mut frame, mut expected) = (input, input);
            deep.process(&mut frame);
            apply_gain(&mut reference, &mut expected);
            assert_eq!(frame, expected, "the standard suppressor's frame goes out");
        };
        step(&mut deep);
        assert_eq!(
            deep.state,
            DeepState::Held {
                until: 1 + HOLD_FRAMES
            }
        );
        assert_eq!(requests.try_iter().count(), 1);
        let started = Instant::now();
        for _ in 1..HOLD_FRAMES {
            step(&mut deep);
        }
        assert_eq!(
            requests.try_iter().count(),
            0,
            "the held model is left alone"
        );
        assert!(
            started.elapsed() < Duration::from_millis(500),
            "nothing waits on a held model"
        );
        // The hold ends, the model restarts and misses again: twice the hold.
        step(&mut deep);
        assert_eq!(deep.state, DeepState::Warming { left: WARM_FRAMES });
        step(&mut deep);
        assert_eq!(
            deep.state,
            DeepState::Held {
                until: 2 + 3 * HOLD_FRAMES
            }
        );
        assert!(matches!(
            requests.try_iter().collect::<Vec<_>>()[..],
            [ToDeep::Reset, ToDeep::Frame(..)]
        ));
    }

    fn energy(frames: &[Frame]) -> f32 {
        frames
            .iter()
            .flat_map(|frame| frame.iter())
            .map(|sample| sample * sample)
            .sum()
    }

    /// A tone the speakers play comes back into the microphone quieter and later; with echo cancellation on,
    /// once AEC3 has adapted, far less of it is sent than without.
    #[test]
    fn echo_cancellation_takes_out_what_the_speakers_played() {
        let prefs = ProcessingPrefs::new();
        prefs.set_suppression(Suppression::None);
        let run = |echo: bool| {
            prefs.set_echo_cancellation(echo);
            let mut processor = Processor::new();
            let mut seed = 1u32;
            let mut noise = move || {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (seed >> 8) as f32 / (1u32 << 24) as f32 - 0.5
            };
            let mut played: Vec<f32> = Vec::new();
            let mut sent = Vec::new();
            for index in 0..300 {
                let mut speaker = [0.0f32; 960];
                for sample in &mut speaker {
                    *sample = noise() * 0.5;
                }
                processor.render(&speaker, &prefs);
                played.extend_from_slice(&speaker);
                // 10 ms of delay and half the level, as a room would send it back.
                let mut microphone = [0.0f32; 960];
                for (offset, sample) in microphone.iter_mut().enumerate() {
                    let at = played.len() as isize - 960 + offset as isize - 480;
                    if at >= 0 {
                        *sample = played[at as usize] * 0.5;
                    }
                }
                processor.capture(&mut microphone, &prefs);
                if index >= 200 {
                    sent.push(microphone);
                }
            }
            energy(&sent)
        };
        let without = run(false);
        let with = run(true);
        assert!(
            with < without * 0.1,
            "echo left: {with} of {without} without cancellation"
        );
    }

    /// Krisp's stand-in loads off the worker, then turns steady noise down.
    #[test]
    fn deepfilternet_loads_and_turns_noise_down() {
        let prefs = ProcessingPrefs::new();
        prefs.set_echo_cancellation(false);
        prefs.set_suppression(Suppression::DeepFilterNet);
        let mut processor = Processor::new();
        let mut seed = 7u32;
        let mut noise = move || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            ((seed >> 8) as f32 / (1u32 << 24) as f32 - 0.5) * 0.05
        };
        let deadline = Instant::now() + Duration::from_secs(120);
        while !processor.deep_ready() {
            let mut frame = [0.0f32; 960];
            processor.capture(&mut frame, &prefs);
            let deep = processor.deep.as_ref().expect("Krisp starts DeepFilterNet");
            assert!(
                !deep.failed.load(Ordering::Acquire),
                "DeepFilterNet failed to load"
            );
            assert!(
                Instant::now() < deadline,
                "DeepFilterNet did not load in time"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        // The model is heard once the microphone's speech level has settled: eight seconds of a talker first.
        let talk = crate::level_lab::scaled(&crate::level_lab::speech(8.0), -26.0);
        for chunk in talk.as_chunks::<960>().0 {
            let mut frame = *chunk;
            processor.capture(&mut frame, &prefs);
            std::thread::sleep(Duration::from_millis(20));
        }
        let deep = processor.deep.as_ref().unwrap();
        assert_eq!(deep.state, DeepState::Model);
        assert_eq!(
            deep.quiet,
            Some(false),
            "a -26 dBFS talker is heard through the model"
        );
        let mut input = Vec::new();
        let mut output = Vec::new();
        for index in 0..150 {
            let mut frame = [0.0f32; 960];
            for sample in &mut frame {
                *sample = noise();
            }
            let before = frame;
            processor.capture(&mut frame, &prefs);
            // Frames arrive every 20 ms in a call; fed faster, a loaded machine's model thread falls behind and
            // frames pass through unfiltered, which made this test fail only under load.
            std::thread::sleep(Duration::from_millis(20));
            if index >= 50 {
                input.push(before);
                output.push(frame);
            }
        }
        let (before, after) = (energy(&input), energy(&output));
        assert!(after < before * 0.1, "noise left: {after} of {before}");
    }

    /// Standard is WebRTC's suppressor: steady noise comes out quieter once it has learned it.
    #[test]
    fn standard_suppression_turns_steady_noise_down() {
        let prefs = ProcessingPrefs::new();
        prefs.set_echo_cancellation(false);
        prefs.set_suppression(Suppression::Standard);
        let mut processor = Processor::new();
        let mut seed = 11u32;
        let mut noise = move || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            ((seed >> 8) as f32 / (1u32 << 24) as f32 - 0.5) * 0.05
        };
        let (mut input, mut output) = (Vec::new(), Vec::new());
        for index in 0..300 {
            let mut frame = [0.0f32; 960];
            for sample in &mut frame {
                *sample = noise();
            }
            let before = frame;
            processor.capture(&mut frame, &prefs);
            if index >= 150 {
                input.push(before);
                output.push(frame);
            }
        }
        let (before, after) = (energy(&input), energy(&output));
        assert!(after < before * 0.5, "noise left: {after} of {before}");
    }

    /// A gap in the microphone (each unmute) restarts DeepFilterNet, and the voice keeps the model's delay. It used to
    /// fall 50 ms further behind with every restart, and went out twice: a lagging copy under the current one.
    #[test]
    fn deepfilternet_keeps_its_delay_across_restarts() {
        let prefs = ProcessingPrefs::new();
        prefs.set_echo_cancellation(false);
        prefs.set_automatic_gain_control(false);
        prefs.set_suppression(Suppression::DeepFilterNet);
        let mut processor = Processor::new();
        let deadline = Instant::now() + Duration::from_secs(120);
        while !processor.deep_ready() {
            let mut frame = [0.0f32; 960];
            processor.capture(&mut frame, &prefs);
            assert!(
                Instant::now() < deadline,
                "DeepFilterNet did not load in time"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        // The model is heard once the microphone's speech level has settled.
        let talk = crate::level_lab::scaled(&crate::level_lab::speech(8.0), -26.0);
        for chunk in talk.as_chunks::<960>().0 {
            let mut frame = *chunk;
            processor.capture(&mut frame, &prefs);
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(processor.deep.as_ref().unwrap().quiet, Some(false));
        let mut seed = 3u32;
        let mut noise = move || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            ((seed >> 8) as f32 / (1u32 << 24) as f32 - 0.5) * 0.15
        };
        // Half a second of a voiced sound (150 Hz and its harmonics, its loudness wavering) over a noise floor, the
        // processors restarted before each, as an unmute does.
        const FRAMES: usize = 25;
        let mut lags = Vec::new();
        for _ in 0..6 {
            processor.reset();
            let (mut input, mut output) = (Vec::new(), Vec::new());
            for index in 0..FRAMES {
                let mut frame = [0.0f32; 960];
                for (i, sample) in frame.iter_mut().enumerate() {
                    let t = (index * 960 + i) as f32 / 48_000.0;
                    let envelope = 0.15 * (1.0 + (2.0 * std::f32::consts::PI * 3.0 * t).sin());
                    *sample = noise()
                        + envelope
                            * (1..8)
                                .map(|h| {
                                    (2.0 * std::f32::consts::PI * 150.0 * h as f32 * t).sin()
                                        / h as f32
                                })
                                .sum::<f32>();
                }
                input.extend_from_slice(&frame);
                processor.capture(&mut frame, &prefs);
                output.extend_from_slice(&frame);
                std::thread::sleep(Duration::from_millis(20));
            }
            // The delay at which the output's loudness best follows the input's, in 10 ms steps up to 400 ms.
            let envelope = |signal: &[f32]| -> Vec<f32> {
                signal
                    .chunks(480)
                    .map(|block| block.iter().map(|s| s * s).sum::<f32>().sqrt())
                    .collect()
            };
            let (a, b) = (envelope(&input), envelope(&output));
            let mean = |x: &[f32]| x.iter().sum::<f32>() / x.len() as f32;
            let (ma, mb) = (mean(&a), mean(&b));
            let best = (0..40)
                .max_by(|&x, &y| {
                    let score = |lag: usize| -> f32 {
                        (0..a.len() - lag)
                            .map(|i| (a[i] - ma) * (b[i + lag] - mb))
                            .sum::<f32>()
                    };
                    score(x).total_cmp(&score(y))
                })
                .unwrap();
            lags.push(best * 10);
        }
        assert!(
            lags.iter().all(|ms| *ms <= 60),
            "the voice fell behind across restarts (ms after each restart): {lags:?}"
        );
    }

    #[test]
    fn choosing_another_suppression_drops_deepfilternet() {
        let prefs = ProcessingPrefs::new();
        let mut processor = Processor::new();
        let mut frame = [0.0f32; 960];
        processor.capture(&mut frame, &prefs);
        assert!(processor.deep.is_some());
        prefs.set_suppression(Suppression::Standard);
        processor.capture(&mut frame, &prefs);
        assert!(processor.deep.is_none());
    }
}
