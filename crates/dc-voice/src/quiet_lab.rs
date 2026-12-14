//! Why a quiet microphone goes out quieter through DeepFilterNet than through the standard suppressor: the chain up to
//! gain control is run with gain control off, and a copy of WebRTC's AGC2 built from its parts (as
//! `sonora::gain_controller2` puts them together) runs over what came out, recording what it saw every 10 ms.
#![allow(clippy::needless_range_loop)]
use crate::Frame;
use crate::capture_lab::{Chain, Far, scene};
use crate::gate::Gate;
use crate::process::Suppression;
use crate::speech_lab::{FRAME, ready_processor};
use sonora_agc2::adaptive_digital_gain_controller::{AdaptiveDigitalGainController, FrameInfo};
use sonora_agc2::common::{
    ADJACENT_SPEECH_FRAMES_THRESHOLD, SATURATION_PROTECTOR_INITIAL_HEADROOM_DB,
    VAD_RESET_PERIOD_MS, float_s16_to_dbfs,
};
use sonora_agc2::limiter::Limiter;
use sonora_agc2::noise_level_estimator::NoiseLevelEstimator;
use sonora_agc2::saturation_protector::SaturationProtector;
use sonora_agc2::speech_level_estimator::{AdaptiveDigitalConfig, SpeechLevelEstimator};
use sonora_agc2::vad_wrapper::VoiceActivityDetectorWrapper;

const BLOCK: usize = 480;

/// What AGC2 saw and did on one 10 ms block.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Seen {
    pub probability: f32,
    pub speech_dbfs: f32,
    pub noise_dbfs: f32,
    pub headroom_db: f32,
    pub gain_db: f32,
}

/// AGC2's adaptive digital path, from its parts.
pub(crate) struct Agc2Probe {
    vad: VoiceActivityDetectorWrapper,
    speech: SpeechLevelEstimator,
    noise: NoiseLevelEstimator,
    saturation: SaturationProtector,
    adaptive: AdaptiveDigitalGainController,
    limiter: Limiter,
}

impl Agc2Probe {
    pub(crate) fn new() -> Self {
        let config = AdaptiveDigitalConfig {
            headroom_db: 5.0,
            max_gain_db: 50.0,
            initial_gain_db: 15.0,
            max_gain_change_db_per_second: 6.0,
            max_output_noise_level_dbfs: -50.0,
        };
        Self {
            vad: VoiceActivityDetectorWrapper::with_reset_period(
                VAD_RESET_PERIOD_MS,
                sonora_simd::detect_backend(),
                48_000,
            ),
            speech: SpeechLevelEstimator::new(&config, ADJACENT_SPEECH_FRAMES_THRESHOLD),
            noise: NoiseLevelEstimator::default(),
            saturation: SaturationProtector::new(
                SATURATION_PROTECTOR_INITIAL_HEADROOM_DB,
                ADJACENT_SPEECH_FRAMES_THRESHOLD,
            ),
            adaptive: AdaptiveDigitalGainController::new(config, ADJACENT_SPEECH_FRAMES_THRESHOLD),
            limiter: Limiter::new(BLOCK),
        }
    }

    /// One 10 ms block in -1..1, processed in place.
    pub(crate) fn block(&mut self, block: &mut [f32]) -> Seen {
        let mut s16: Vec<f32> = block.iter().map(|s| s * 32768.0).collect();
        let probability = self.vad.analyze(&s16);
        let (peak, energy) = s16
            .iter()
            .fold((0.0f32, 0.0f32), |(p, e), x| (p.max(x.abs()), e + x * x));
        let rms_dbfs = float_s16_to_dbfs((energy / BLOCK as f32).sqrt());
        let peak_dbfs = float_s16_to_dbfs(peak);
        let noise_dbfs = self.noise.analyze(&[&s16]);
        self.speech.update(rms_dbfs, probability);
        let (confident, speech_dbfs) = (self.speech.is_confident(), self.speech.level_dbfs());
        self.saturation.analyze(probability, peak_dbfs, speech_dbfs);
        let headroom_db = self.saturation.headroom_db();
        let info = FrameInfo {
            speech_probability: probability,
            speech_level_dbfs: speech_dbfs,
            speech_level_reliable: confident,
            noise_rms_dbfs: noise_dbfs,
            headroom_db,
            limiter_envelope_dbfs: float_s16_to_dbfs(self.limiter.last_audio_level()),
        };
        let before = s16.clone();
        self.adaptive.process(&info, &mut [&mut s16[..]]);
        // The gain applier ramps within the block; its last sample carries the block's final gain.
        let gain_db = before
            .iter()
            .zip(&s16)
            .rev()
            .find(|(b, _)| b.abs() > 1e-3)
            .map_or(f32::NAN, |(b, a)| 20.0 * (a / b).abs().log10());
        self.limiter.process(&mut [&mut s16[..]]);
        for (out, s) in block.iter_mut().zip(&s16) {
            *out = s / 32768.0;
        }
        Seen {
            probability,
            speech_dbfs,
            noise_dbfs,
            headroom_db,
            gain_db,
        }
    }
}

fn power(samples: &[f32]) -> f64 {
    samples
        .iter()
        .map(|s| f64::from(*s) * f64::from(*s))
        .sum::<f64>()
        / samples.len().max(1) as f64
}

fn db(power: f64) -> f64 {
    10.0 * power.max(1e-20).log10()
}

fn median(mut values: Vec<f64>) -> f64 {
    values.retain(|v| v.is_finite());
    values.sort_by(f64::total_cmp);
    values.get(values.len() / 2).copied().unwrap_or(f64::NAN)
}

fn percentile(mut values: Vec<f64>, p: f64) -> f64 {
    values.retain(|v| v.is_finite());
    values.sort_by(f64::total_cmp);
    if values.is_empty() {
        return f64::NAN;
    }
    values[((values.len() - 1) as f64 * p).round() as usize]
}

/// Delay (in 10 ms blocks, up to 100 ms) at which `out`'s envelope best follows `clean`'s.
fn lag_blocks(clean: &[f32], out: &[f32]) -> usize {
    let env = |s: &[f32]| -> Vec<f64> { s.chunks(BLOCK).map(|b| power(b).sqrt()).collect() };
    let (a, b) = (env(clean), env(out));
    (0..10)
        .max_by(|&x, &y| {
            let score = |lag: usize| -> f64 {
                let n = a.len().min(b.len().saturating_sub(lag));
                let dot: f64 = (0..n).map(|i| a[i] * b[i + lag]).sum();
                let norm: f64 = (0..n).map(|i| b[i + lag] * b[i + lag]).sum();
                dot / norm.sqrt().max(1e-12)
            };
            score(x).total_cmp(&score(y))
        })
        .unwrap_or(0)
}

/// DeepFilterNet alone, as the call runs it, over the same speech and noise (30 dB under the speech, or the bench's
/// faint dither only) at every microphone level: what it does to strong speech and to the noise, and the local SNR
/// it estimates on strong speech.
#[test]
#[ignore = "measurement report; prints numbers"]
fn deepfilternet_against_input_level() {
    let base = scene(-26.0, true, None, false, Far::Nobody, 20.0);
    let noise = crate::capture_lab::background(base.clean.len(), -56.0, 17);
    let call = crate::process::DeepTuning::CALL;
    let no_floor = crate::process::DeepTuning {
        min_db_thresh: -100.0,
        ..call
    };
    for (tuning, with_noise) in [
        (call, false),
        (call, true),
        (no_floor, false),
        (no_floor, true),
    ] {
        println!(
            "=== noise {}, {tuning:?}",
            if with_noise {
                "30 dB under the speech"
            } else {
                "none (dither)"
            }
        );
        for level in [
            -60.0f32, -55.0, -50.0, -45.0, -40.0, -35.0, -30.0, -26.0, -20.0, -15.0, -10.0, -5.0,
            0.0, 5.0,
        ] {
            let scale = 10f32.powf((level + 26.0) / 20.0);
            let mic: Vec<f32> = base
                .mic
                .iter()
                .zip(&base.clean)
                .zip(&noise)
                .map(|((m, c), n)| c * scale + (m - c) + if with_noise { n * scale } else { 0.0 })
                .collect();
            let params = df::tract::RuntimeParams::default_with_ch(1)
                .with_atten_lim(tuning.atten_lim_db)
                .with_thresholds(
                    tuning.min_db_thresh,
                    tuning.max_db_erb_thresh,
                    tuning.max_db_df_thresh,
                );
            let mut model =
                df::tract::DfTract::new(df::tract::DfParams::default(), &params).unwrap();
            let delay =
                (model.fft_size - model.hop_size + model.lookahead * model.hop_size) / BLOCK;
            let mut out = vec![0.0f32; mic.len()];
            let mut lsnr = Vec::new();
            let outputs = out.as_chunks_mut::<BLOCK>().0;
            for (input, output) in mic.as_chunks::<BLOCK>().0.iter().zip(outputs) {
                let noisy = ndarray::ArrayView2::from_shape((1, BLOCK), &input[..]).unwrap();
                let enhanced =
                    ndarray::ArrayViewMut2::from_shape((1, BLOCK), &mut output[..]).unwrap();
                lsnr.push(model.process(noisy, enhanced).unwrap());
            }
            let blocks = mic.len() / BLOCK - delay;
            let clean_db: Vec<f64> = (0..blocks)
                .map(|b| db(power(&base.clean[b * BLOCK..(b + 1) * BLOCK])))
                .collect();
            let loudest = clean_db.iter().copied().fold(f64::MIN, f64::max);
            let strong: Vec<usize> = (200..blocks)
                .filter(|b| clean_db[*b] > loudest - 20.0)
                .collect();
            let pause: Vec<usize> = (200..blocks)
                .filter(|b| clean_db[*b] < loudest - 80.0)
                .collect();
            let gains: Vec<f64> = strong
                .iter()
                .map(|b| {
                    db(power(&out[(b + delay) * BLOCK..(b + delay + 1) * BLOCK]))
                        - db(power(&mic[b * BLOCK..(b + 1) * BLOCK]))
                })
                .collect();
            let snr: Vec<f64> = strong.iter().map(|b| f64::from(lsnr[b + delay])).collect();
            let sum = |s: &[f32], idx: &[usize], d: usize| {
                idx.iter()
                    .map(|b| power(&s[(b + d) * BLOCK..(b + d + 1) * BLOCK]))
                    .sum::<f64>()
            };
            let noise_left = db(sum(&out, &pause, delay)) - db(sum(&mic, &pause, 0));
            println!(
                "speech {level:+5.0} dBFS: strong speech gain median {:+6.1} p10 {:+6.1} p90 {:+6.1} | lsnr median {:+6.1} p10 {:+6.1} | noise left {noise_left:+6.1} dB",
                median(gains.clone()),
                percentile(gains.clone(), 0.1),
                percentile(gains, 0.9),
                median(snr.clone()),
                percentile(snr, 0.1),
            );
        }
    }
}

/// The chain with gain control off, then the probe over its output, then the same output through sonora's AGC2 to
/// check the probe against it.
#[test]
#[ignore = "measurement report; prints numbers"]
fn why_quiet_microphones_go_out_quiet() {
    let seconds = 30.0;
    for noise in [None, Some(-60.0), Some(-50.0)] {
        for level in [-50.0, -40.0, -26.0] {
            let scene = scene(level, true, noise, false, Far::Nobody, seconds);
            println!("=== speech {level} dBFS trailing off, background {noise:?}");
            for suppression in [Suppression::Standard, Suppression::DeepFilterNet] {
                let chain = Chain {
                    suppression,
                    agc: false,
                    ..Chain::DEFAULTS
                };
                let prefs = chain.prefs();
                let mut processor = ready_processor(&prefs);
                processor.reset();
                let mut gate = Gate::new();
                let mut suppressed = Vec::with_capacity(scene.mic.len());
                for f in 0..scene.mic.len() / FRAME {
                    let mut frame: Frame =
                        scene.mic[f * FRAME..(f + 1) * FRAME].try_into().unwrap();
                    crate::audio::process_frame(&mut frame, &mut processor, &mut gate, &prefs);
                    suppressed.extend_from_slice(&frame);
                }
                let mut probe = Agc2Probe::new();
                let mut probed = suppressed.clone();
                let seen: Vec<Seen> = probed.chunks_mut(BLOCK).map(|b| probe.block(b)).collect();
                let mut real = super::process::webrtc(super::process::gain_config());
                let mut agc = suppressed.clone();
                for block in agc.chunks_mut(BLOCK) {
                    let mut out = [0.0f32; BLOCK];
                    real.process_capture_f32(&[&block[..]], &mut [&mut out])
                        .unwrap();
                    block.copy_from_slice(&out);
                }
                let mismatch = probed
                    .iter()
                    .zip(&agc)
                    .map(|(a, b)| (a - b).abs())
                    .fold(0.0f32, f32::max);
                let lag = lag_blocks(&scene.clean, &suppressed);
                let blocks = (suppressed.len() / BLOCK).saturating_sub(lag);
                let clean_db: Vec<f64> = (0..blocks)
                    .map(|b| db(power(&scene.clean[b * BLOCK..(b + 1) * BLOCK])))
                    .collect();
                let loudest = clean_db.iter().copied().fold(f64::MIN, f64::max);
                // After 3 s of warm-up; strong voiced blocks: within 20 dB of the loudest.
                let counted: Vec<usize> = (300..blocks).collect();
                let strong: Vec<usize> = counted
                    .iter()
                    .copied()
                    .filter(|b| clean_db[*b] > loudest - 20.0)
                    .collect();
                let quiet: Vec<usize> = counted
                    .iter()
                    .copied()
                    .filter(|b| clean_db[*b] < loudest - 60.0)
                    .collect();
                let at = |signal: &[f32], b: usize| {
                    db(power(&signal[(b + lag) * BLOCK..(b + lag + 1) * BLOCK]))
                };
                let mic_at = |b: usize| db(power(&scene.mic[b * BLOCK..(b + 1) * BLOCK]));
                let sup_gain = median(
                    strong
                        .iter()
                        .map(|b| at(&suppressed, *b) - mic_at(*b))
                        .collect(),
                );
                let sup_gain_p10 = percentile(
                    strong
                        .iter()
                        .map(|b| at(&suppressed, *b) - mic_at(*b))
                        .collect(),
                    0.1,
                );
                let confident_share = strong
                    .iter()
                    .filter(|b| seen[*b + lag].probability >= 0.95)
                    .count() as f64
                    / strong.len().max(1) as f64;
                let prob_med = median(
                    strong
                        .iter()
                        .map(|b| f64::from(seen[*b + lag].probability))
                        .collect(),
                );
                let speech_est = median(
                    counted
                        .iter()
                        .map(|b| f64::from(seen[*b + lag].speech_dbfs))
                        .collect(),
                );
                let noise_est = median(
                    counted
                        .iter()
                        .map(|b| f64::from(seen[*b + lag].noise_dbfs))
                        .collect(),
                );
                let noise_max = percentile(
                    counted
                        .iter()
                        .map(|b| f64::from(seen[*b + lag].noise_dbfs))
                        .collect(),
                    0.9,
                );
                let headroom = median(
                    counted
                        .iter()
                        .map(|b| f64::from(seen[*b + lag].headroom_db))
                        .collect(),
                );
                let gain_med = median(
                    strong
                        .iter()
                        .map(|b| f64::from(seen[*b + lag].gain_db))
                        .collect(),
                );
                let gain_p10 = percentile(
                    strong
                        .iter()
                        .map(|b| f64::from(seen[*b + lag].gain_db))
                        .collect(),
                    0.1,
                );
                let gain_p90 = percentile(
                    strong
                        .iter()
                        .map(|b| f64::from(seen[*b + lag].gain_db))
                        .collect(),
                    0.9,
                );
                let strong_level = db(strong
                    .iter()
                    .map(|b| power(&suppressed[(b + lag) * BLOCK..(b + lag + 1) * BLOCK]))
                    .sum::<f64>()
                    / strong.len().max(1) as f64);
                let pause_level = db(quiet
                    .iter()
                    .map(|b| power(&suppressed[(b + lag) * BLOCK..(b + lag + 1) * BLOCK]))
                    .sum::<f64>()
                    / quiet.len().max(1) as f64);
                let zero_share = quiet
                    .iter()
                    .filter(|b| {
                        power(&suppressed[(*b + lag) * BLOCK..(*b + lag + 1) * BLOCK]) == 0.0
                    })
                    .count() as f64
                    / quiet.len().max(1) as f64;
                println!(
                    "{suppression:?}: lag {lag} | before AGC: strong speech {strong_level:+6.1} dBFS (gain {sup_gain:+5.1}, p10 {sup_gain_p10:+5.1}), pauses {pause_level:+6.1} ({:.0}% zero) | \
                     VAD p>=0.95 on strong {:.0}% (median {prob_med:.2}) | speech est {speech_est:+6.1} noise est {noise_est:+6.1} (p90 {noise_max:+6.1}) headroom {headroom:4.1} | \
                     AGC gain on strong {gain_med:+5.1} (p10 {gain_p10:+5.1} p90 {gain_p90:+5.1}) | probe vs AGC2 {mismatch:.1e}",
                    zero_share * 100.0,
                    confident_share * 100.0,
                );
            }
        }
    }
}
