//! Offline level measurements of both voice chains: how loud speech comes out of each stage, and whether the gain
//! moves on its own (a step of several dB within a few tens of milliseconds that is not in the input).
//!
//! Receive: speech is encoded as the call's sender encodes it (`session.rs` `encoder`: dual-mono stereo, 64 kb/s VBR,
//! in-band FEC), delivered on a schedule (clean, losses, a jitter burst, a second talker), and pulled through the
//! call's playout (`CallPlayout`: NetEq, mixer) and the speaker callback (`Playback`: output volume, resampling) as the
//! device would. The reference is a plain decode of the same packets, so the codec itself is not counted.
//!
//! Send: speech at several microphone levels through the worker's processors (echo cancellation, DeepFilterNet) and
//! then through gain control, with the gain control's state observed per 100 ms.
//!
//! The speech is `tests/fixtures/voice_message.ogg`, a real recorded voice. Nothing opens a device. Numbers are printed
//! with `cargo test -p dc-voice level_lab -- --include-ignored --nocapture`.
use crate::audio::TestSpeaker;
use crate::neteq::OUTPUT_SIZE;
use crate::playout::CallPlayout;
use crate::speech_lab::FRAME;
use opus2::{Application, Bitrate, Channels, Decoder, Encoder};
use std::sync::{Arc, atomic::AtomicU32};

const FIXTURE: &[u8] = include_bytes!("../../../tests/fixtures/voice_message.ogg");
/// 10 ms at 48 kHz.
const BLOCK: usize = 480;
/// Gain is measured over 100 ms windows, one every 20 ms.
const WINDOW: usize = 4_800;
const HOP: usize = 960;
/// Windows this far below the reference's loudest are pauses or the tails of words, left out of gain figures:
/// down there the codec's own noise, not the chain's gain, sets the ratio.
const VOICED_DB: f64 = -30.0;

/// The fixture's speech, repeated to at least `seconds`.
pub(crate) fn speech(seconds: f32) -> Vec<f32> {
    let once = crate::ogg_opus::decode(FIXTURE)
        .expect("fixture decodes")
        .samples;
    let total = (seconds * 48_000.0) as usize;
    let mut out = Vec::with_capacity(total + once.len());
    while out.len() < total {
        out.extend_from_slice(&once);
    }
    out.truncate(total);
    out
}

/// A small deterministic generator in `0..1`.
struct Lcg(u32);
impl Lcg {
    fn next(&mut self) -> f32 {
        self.0 = self.0.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (self.0 >> 8) as f32 / (1u32 << 24) as f32
    }
}

fn energy(samples: &[f32]) -> f64 {
    samples.iter().map(|s| f64::from(*s) * f64::from(*s)).sum()
}

fn db(power: f64) -> f64 {
    10.0 * power.max(1e-20).log10()
}

/// RMS level in dBFS of the 10 ms blocks within 40 dB of the loudest one: the level while someone talks.
pub(crate) fn active_db(samples: &[f32]) -> f64 {
    let blocks: Vec<f64> = samples
        .chunks(BLOCK)
        .map(|b| energy(b) / b.len() as f64)
        .collect();
    let loudest = blocks.iter().copied().fold(0.0, f64::max);
    let active: Vec<f64> = blocks.into_iter().filter(|p| *p > loudest * 1e-4).collect();
    db(active.iter().sum::<f64>() / active.len().max(1) as f64)
}

/// `signal` scaled so its active level is `target` dBFS.
pub(crate) fn scaled(signal: &[f32], target: f64) -> Vec<f32> {
    let factor = 10f64.powf((target - active_db(signal)) / 20.0) as f32;
    signal.iter().map(|s| s * factor).collect()
}

/// The call's voice encoder (`session.rs` `encoder`).
fn send_encoder() -> Encoder {
    let mut encoder = Encoder::new(48_000, Channels::Stereo, Application::Voip).unwrap();
    encoder.set_bitrate(Bitrate::Bits(64_000)).unwrap();
    encoder.set_vbr(true).unwrap();
    encoder.set_complexity(10).unwrap();
    encoder.set_signal(opus2::Signal::Voice).unwrap();
    encoder.set_inband_fec(true).unwrap();
    encoder.set_packet_loss_perc(30).unwrap();
    encoder.set_dtx(false).unwrap();
    encoder
}

/// 20 ms packets of `signal`, sent as the call sends a mono microphone: the same samples on both channels.
fn packets(signal: &[f32]) -> Vec<Vec<u8>> {
    let mut encoder = send_encoder();
    signal
        .as_chunks::<FRAME>()
        .0
        .iter()
        .map(|frame| {
            let stereo: Vec<f32> = frame.iter().flat_map(|s| [*s, *s]).collect();
            let mut out = [0u8; 1275];
            let n = encoder.encode_float(&stereo, &mut out).unwrap();
            out[..n].to_vec()
        })
        .collect()
}

/// Every packet decoded in order by a plain mono decoder: what the talker sounds like after the codec alone.
fn reference(packets: &[Vec<u8>]) -> Vec<f32> {
    let mut decoder = Decoder::new(48_000, Channels::Mono).unwrap();
    let mut out = Vec::with_capacity(packets.len() * FRAME);
    let mut frame = [0.0f32; FRAME];
    for packet in packets {
        let n = decoder.decode_float(packet, &mut frame, false).unwrap();
        out.extend_from_slice(&frame[..n]);
    }
    out
}

/// One talker on the call: its packets and, per packet, the 10 ms tick it arrives on (`None`: lost).
struct Talker<'a> {
    user: u64,
    ssrc: u32,
    packets: &'a [Vec<u8>],
    arrival: Vec<Option<usize>>,
    /// Removed from the call on this tick.
    leaves: Option<usize>,
}

/// Arrival on time: packet `n` on tick `2n + offset`.
fn on_time(count: usize, offset: usize) -> Vec<Option<usize>> {
    (0..count).map(|n| Some(2 * n + offset)).collect()
}

/// What the speaker callback hands the device, left channel, at 48 kHz stereo; and the largest |left - right|.
fn receive(talkers: &[Talker], ticks: usize) -> (Vec<f32>, f32) {
    let playout = CallPlayout::new(Arc::new(AtomicU32::new(0)));
    for talker in talkers {
        playout.announce(talker.user, talker.ssrc).unwrap();
    }
    let (reader, _tap) = playout.open_reader();
    let mut speaker = TestSpeaker::new(48_000, 2, reader);
    let mut left = Vec::with_capacity(ticks * OUTPUT_SIZE);
    let mut skew = 0.0f32;
    let mut block = [0.0f32; OUTPUT_SIZE * 2];
    for tick in 0..ticks {
        for talker in talkers {
            if talker.leaves == Some(tick) {
                playout.remove(talker.user);
            }
            for (n, at) in talker.arrival.iter().enumerate() {
                if *at == Some(tick) {
                    playout.push_packet(
                        talker.ssrc,
                        n as u16,
                        (n * FRAME) as u32,
                        &talker.packets[n],
                    );
                }
            }
        }
        speaker.render(&mut block);
        for pair in block.as_chunks::<2>().0 {
            left.push(pair[0]);
            skew = skew.max((pair[0] - pair[1]).abs());
        }
    }
    (left, skew)
}

/// The delay (samples, multiple of 10 ms up to 400 ms) at which `output`'s 10 ms envelope best follows `reference`'s.
fn envelope_lag(reference: &[f32], output: &[f32]) -> usize {
    let env = |s: &[f32]| -> Vec<f64> { s.chunks(BLOCK).map(|b| energy(b).sqrt()).collect() };
    let (a, b) = (env(reference), env(output));
    (0..40)
        .max_by(|&x, &y| {
            let score = |lag: usize| -> f64 {
                let n = a.len().min(b.len().saturating_sub(lag));
                let dot: f64 = (0..n).map(|i| a[i] * b[i + lag]).sum();
                let norm: f64 = (0..n).map(|i| b[i + lag] * b[i + lag]).sum();
                dot / norm.sqrt().max(1e-12)
            };
            score(x).total_cmp(&score(y))
        })
        .unwrap()
        * BLOCK
}

/// Gain over time of `output` against `reference` (aligned by `lag` samples, refined per window by up to 10 ms either
/// way, as time stretching moves it): the gain of every 100 ms window that voices in the reference, one every 20 ms.
/// Pauses are `None`. Without `search` the alignment is exactly `lag`.
fn gain_trace(reference: &[f32], output: &[f32], lag: usize, search: bool) -> Vec<Option<f64>> {
    gain_trace_above(reference, output, lag, search, VOICED_DB)
}

/// [`gain_trace`] counting only windows within `floor_db` of the reference's loudest.
fn gain_trace_above(
    reference: &[f32],
    output: &[f32],
    lag: usize,
    search: bool,
    floor_db: f64,
) -> Vec<Option<f64>> {
    let reach = if search { 2 * BLOCK } else { 0 };
    let back = if search { BLOCK } else { 0 };
    let loudest = reference
        .as_chunks::<HOP>()
        .0
        .windows(WINDOW / HOP)
        .map(|w| w.iter().map(|c| energy(c.as_slice())).sum::<f64>())
        .fold(0.0f64, f64::max);
    let mut trace = Vec::new();
    let mut start = 0;
    while start + WINDOW + lag + BLOCK <= output.len() && start + WINDOW <= reference.len() {
        let r = energy(&reference[start..start + WINDOW]);
        if db(r / loudest) < floor_db {
            trace.push(None);
        } else {
            let best = (0..=reach)
                .step_by(48)
                .filter_map(|d| {
                    let at = (start + lag + d).checked_sub(back)?;
                    output.get(at..at + WINDOW).map(energy)
                })
                .map(|o| db(o / r))
                .min_by(|x, y| x.abs().total_cmp(&y.abs()));
            trace.push(best);
        }
        start += HOP;
    }
    trace
}

/// Summary of a gain trace: mean gain, the spread, and the largest change between two windows 20 ms apart.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Gain {
    pub mean_db: f64,
    pub p05_db: f64,
    pub p95_db: f64,
    pub max_step_db: f64,
}

fn summarize(trace: &[Option<f64>]) -> Gain {
    let mut values: Vec<f64> = trace.iter().flatten().copied().collect();
    if values.is_empty() {
        values.push(f64::NAN);
    }
    let mut steps = 0.0f64;
    for pair in trace.windows(2) {
        if let [Some(a), Some(b)] = pair {
            steps = steps.max((b - a).abs());
        }
    }
    values.sort_by(f64::total_cmp);
    let at = |q: f64| values[((values.len() - 1) as f64 * q) as usize];
    Gain {
        mean_db: values.iter().sum::<f64>() / values.len().max(1) as f64,
        p05_db: at(0.05),
        p95_db: at(0.95),
        max_step_db: steps,
    }
}

fn show(label: &str, gain: Gain) {
    println!(
        "{label:<52} mean {:+6.2} dB  p05 {:+6.2}  p95 {:+6.2}  largest 20 ms step {:5.2} dB",
        gain.mean_db, gain.p05_db, gain.p95_db, gain.max_step_db
    );
}

/// The one talker of the receive scenarios at `level` dBFS, its packets and their plain decode.
fn talker_at(level: f64, seconds: f32) -> (Vec<Vec<u8>>, Vec<f32>) {
    let pcm = scaled(&speech(seconds), level);
    let packets = packets(&pcm);
    let reference = reference(&packets);
    (packets, reference)
}

/// A receive scenario against the plain decode: the gain over time of what the device got.
fn receive_gain(
    packets: &[Vec<u8>],
    reference: &[f32],
    arrival: Vec<Option<usize>>,
) -> (Gain, f32) {
    let ticks = packets.len() * 2 + 60;
    let (out, skew) = receive(
        &[Talker {
            user: 1,
            ssrc: 11,
            packets,
            arrival,
            leaves: None,
        }],
        ticks,
    );
    let lag = envelope_lag(reference, &out);
    (summarize(&gain_trace(reference, &out, lag, true)), skew)
}

/// A deterministic pseudo-random loss pattern of about `percent` %.
fn lossy(count: usize, percent: u32, seed: u32) -> Vec<Option<usize>> {
    let mut rng = Lcg(seed);
    (0..count)
        .map(|n| (rng.next() * 100.0 >= percent as f32).then_some(2 * n + 4))
        .collect()
}

/// Every two seconds the network holds packets back for `stall` ticks, then delivers them at once.
fn bursty(count: usize, stall: usize) -> Vec<Option<usize>> {
    (0..count)
        .map(|n| {
            let due = 2 * n + 4;
            let phase = due % 200;
            Some(if phase < stall {
                due - phase + stall
            } else {
                due
            })
        })
        .collect()
}

#[test]
fn one_talker_reaches_the_device_at_unity() {
    let (packets, reference) = talker_at(-20.0, 6.0);
    let (gain, skew) = receive_gain(&packets, &reference, on_time(packets.len(), 4));
    assert!(gain.mean_db.abs() < 0.5, "{gain:?}");
    assert!(gain.p05_db > -1.0 && gain.p95_db < 1.0, "{gain:?}");
    assert!(gain.max_step_db < 4.0, "{gain:?}");
    assert_eq!(skew, 0.0, "the voice is copied to both channels, not split");
}

/// A second talker coming and going leaves the first one's samples exactly as they were: no rescaling of the mix.
#[test]
fn a_second_talker_joining_and_leaving_does_not_move_the_first() {
    let (a, _) = talker_at(-20.0, 4.0);
    let (b, _) = talker_at(-24.0, 1.5);
    let ticks = a.len() * 2 + 40;
    let first = || Talker {
        user: 1,
        ssrc: 11,
        packets: &a,
        arrival: on_time(a.len(), 4),
        leaves: None,
    };
    let second = |leaves| Talker {
        user: 2,
        ssrc: 22,
        packets: &b,
        arrival: on_time(b.len(), 100),
        leaves,
    };
    let (alone, _) = receive(&[first()], ticks);
    let (other, _) = receive(&[second(Some(260))], ticks);
    let (both, _) = receive(&[first(), second(Some(260))], ticks);
    assert!(other.iter().any(|s| s.abs() > 0.01));
    let worst = alone
        .iter()
        .zip(&other)
        .zip(&both)
        .map(|((x, y), z)| ((x + y).clamp(-1.0, 1.0) - z).abs())
        .fold(0.0f32, f32::max);
    assert!(worst < 1e-6, "the mix is the plain sum: off by {worst}");
}

/// Losses concealed by FEC or the decoder's PLC, and a jitter burst stretched by NetEq, keep the level: no step that
/// is not in the speech.
#[test]
fn concealment_and_time_stretching_keep_the_level() {
    let (packets, reference) = talker_at(-20.0, 12.0);
    let (loss, _) = receive_gain(&packets, &reference, lossy(packets.len(), 5, 9));
    assert!(loss.mean_db.abs() < 1.0, "5 % loss: {loss:?}");
    let (jitter, _) = receive_gain(&packets, &reference, bursty(packets.len(), 12));
    assert!(jitter.mean_db.abs() < 1.0, "120 ms bursts: {jitter:?}");
}

/// One talker speaking in spurts, as a voice-activity sender sends them: `spurt` packets of speech, five Opus silence
/// frames that close the spurt, then nothing for each of `gaps` (in 20 ms frames). The RTP timestamps run on with the
/// wall clock across a gap when `wall_clock`, else they continue from the last packet. Per spurt: the jitter buffer's
/// target delay at its end, and the gain of its first 200 ms and of the rest against a plain decode.
fn spurts(gaps: &[usize], spurt: usize, wall_clock: bool) -> Vec<(i32, f64, f64)> {
    const SILENCE: [u8; 3] = [0xF8, 0xFF, 0xFE];
    let (packets, reference) =
        talker_at(-20.0, spurt as f32 * 0.02 * (gaps.len() + 1) as f32 + 1.0);
    let playout = CallPlayout::new(Arc::new(AtomicU32::new(0)));
    playout.announce(1, 1).unwrap();
    let (reader, _tap) = playout.open_reader();
    let mut speaker = TestSpeaker::new(48_000, 2, reader);
    let mut block = [0.0f32; OUTPUT_SIZE * 2];
    let mut out: Vec<f32> = Vec::new();
    let (mut sequence, mut timestamp, mut tick) = (0u16, 0u32, 4usize);
    let mut results = Vec::new();
    let mut next_packet = 0usize;
    let mut run = |until: usize, out: &mut Vec<f32>, tick_now: &mut usize| {
        while *tick_now < until {
            speaker.render(&mut block);
            out.extend(block.as_chunks::<2>().0.iter().map(|pair| pair[0]));
            *tick_now += 1;
        }
    };
    let mut now = 0usize;
    for (index, gap) in gaps.iter().copied().chain([0]).enumerate() {
        let first = next_packet;
        let start_tick = tick;
        for _ in 0..spurt {
            run(tick, &mut out, &mut now);
            playout.push_packet(1, sequence, timestamp, &packets[next_packet]);
            next_packet += 1;
            sequence = sequence.wrapping_add(1);
            timestamp = timestamp.wrapping_add(960);
            tick += 2;
        }
        for _ in 0..crate::capture::CLOSING_SILENCE {
            run(tick, &mut out, &mut now);
            playout.push_packet(1, sequence, timestamp, &SILENCE);
            sequence = sequence.wrapping_add(1);
            timestamp = timestamp.wrapping_add(960);
            tick += 2;
        }
        // Let the spurt play out.
        run(tick + 40, &mut out, &mut now);
        let report = playout.take_voice_report();
        // Where the spurt's sound starts in the output: the first 10 ms block after its first packet that is loud.
        let from = start_tick * OUTPUT_SIZE;
        let onset = out[from..]
            .chunks(OUTPUT_SIZE)
            .position(|b| energy(b) > 1e-6)
            .map(|b| from + b * OUTPUT_SIZE)
            .unwrap_or(from);
        let reference_spurt = &reference[first * FRAME..(first + spurt) * FRAME];
        let head = 9_600.min(reference_spurt.len());
        let take = |at: usize, len: usize| -> f64 { energy(out.get(at..at + len).unwrap_or(&[])) };
        let head_gain = db(take(onset, head) / energy(&reference_spurt[..head]).max(1e-12));
        let rest = reference_spurt.len() - head;
        let rest_gain = db(take(onset + head, rest) / energy(&reference_spurt[head..]).max(1e-12));
        results.push((report.target_delay_ms, head_gain, rest_gain));
        if index < gaps.len() {
            tick += 2 * gap;
            if wall_clock {
                timestamp = timestamp.wrapping_add(960 * gap as u32);
            }
            run(tick, &mut out, &mut now);
        }
    }
    results
}

/// Spurts of speech after pauses of one to six seconds, timestamped by the sender's clock across the pauses (as this
/// client's sender and WebRTC's do), keep their level, and the jitter buffer does not raise its delay over the pauses
/// on a network that delivers every packet on time. (A sender whose timestamps stop during pauses reads to NetEq as a
/// packet late by the whole pause, and the delay rises to it, as in WebRTC; the report shows it.)
#[test]
fn spurts_after_pauses_keep_their_level_and_delay() {
    let results = spurts(&[50, 100, 300, 75, 200], 100, true);
    for (index, (target, head, rest)) in results.iter().enumerate() {
        assert!(*target <= 80, "spurt {index}: target delay {target} ms");
        // The head may be up to 2.5 dB off: when the timestamps jump, the first packet's FEC copy of the frame before
        // it plays first (as in WebRTC's NetEq), and here that is a speech frame of the continuous fixture encoding
        // rather than the sender's closing silence, which shifts the head by 20 ms.
        assert!(
            head.abs() < 3.0 && rest.abs() < 1.0,
            "spurt {index}: first 200 ms {head:+.2} dB, rest {rest:+.2} dB"
        );
    }
}

/// The numbers behind the receive and send gain maps.
#[test]
#[ignore = "measurement report; prints numbers"]
fn report() {
    println!(
        "=== receive: talker -> NetEq -> mixer -> speaker callback (output volume 100 %), against plain decode"
    );
    for level in [-30.0, -20.0, -10.0] {
        let (packets, reference) = talker_at(level, 12.0);
        let (gain, skew) = receive_gain(&packets, &reference, on_time(packets.len(), 4));
        show(
            &format!("clean, talker at {level} dBFS (L/R skew {skew})"),
            gain,
        );
    }
    let (packets, reference) = talker_at(-20.0, 12.0);
    let count = packets.len();
    for (label, arrival) in [
        ("2 % random loss", lossy(count, 2, 3)),
        ("5 % random loss", lossy(count, 5, 9)),
        ("15 % random loss", lossy(count, 15, 5)),
        ("80 ms stall every 2 s", bursty(count, 8)),
        ("200 ms stall every 2 s", bursty(count, 20)),
    ] {
        let (gain, _) = receive_gain(&packets, &reference, arrival);
        show(label, gain);
    }
    let mut burst = on_time(count, 4);
    for n in (100..count).step_by(150) {
        for slot in burst.iter_mut().skip(n).take(3) {
            *slot = None;
        }
    }
    show(
        "3 lost in a row every 3 s",
        receive_gain(&packets, &reference, burst).0,
    );
    for wall_clock in [true, false] {
        for (index, (target, head, rest)) in spurts(&[50, 100, 300, 75, 200], 100, wall_clock)
            .iter()
            .enumerate()
        {
            println!(
                "spurt {index} after a pause (timestamps on the wall clock {wall_clock}): target delay {target} ms,                  first 200 ms {head:+.2} dB, rest {rest:+.2} dB"
            );
        }
    }
    send::report();
}

/// The microphone chain.
mod send {
    use super::*;
    use crate::process::{DEEP_FALLBACKS, ProcessingPrefs, Suppression, gain_config};
    use sonora::config::{AdaptiveDigital, Config};
    use std::sync::atomic::Ordering;
    use std::time::{Duration, Instant};

    fn prefs(echo: bool, suppression: Suppression) -> ProcessingPrefs {
        let prefs = ProcessingPrefs::new();
        prefs.set_echo_cancellation(echo);
        prefs.set_suppression(suppression);
        prefs.set_automatic_gain_control(false);
        prefs
    }

    /// `signal` through a processor, paced at the call's 20 ms (DeepFilterNet runs on its own thread).
    fn through(signal: &[f32], prefs: &ProcessingPrefs) -> Vec<f32> {
        let mut processor = crate::speech_lab::ready_processor(prefs);
        processor.reset();
        let mut out = Vec::with_capacity(signal.len());
        let pace = prefs.suppression() == Suppression::DeepFilterNet;
        let mut next = Instant::now();
        for frame in signal.as_chunks::<FRAME>().0 {
            let mut frame: crate::Frame = *frame;
            processor.capture(&mut frame, prefs);
            out.extend_from_slice(&frame);
            if pace {
                next += Duration::from_millis(20);
                std::thread::sleep(next.saturating_duration_since(Instant::now()));
            }
        }
        out
    }

    /// `signal` through gain control alone, as the processor runs it last.
    fn agc(signal: &[f32], config: Config) -> Vec<f32> {
        let mut gain = crate::process::webrtc(config);
        let mut out = Vec::with_capacity(signal.len());
        for block in signal.as_chunks::<BLOCK>().0 {
            let mut output = [0.0f32; BLOCK];
            gain.process_capture_f32(&[block.as_slice()], &mut [&mut output])
                .unwrap();
            out.extend_from_slice(&output);
        }
        out
    }

    /// What the processor used behind a denoiser before it followed `eQ`, kept for the comparison.
    fn earlier_config() -> Config {
        let mut config = gain_config();
        let adaptive: &mut AdaptiveDigital = config
            .gain_controller2
            .as_mut()
            .and_then(|gain| gain.adaptive_digital.as_mut())
            .unwrap();
        adaptive.max_gain_db = 24.0;
        adaptive.initial_gain_db = 0.0;
        adaptive.max_gain_change_db_per_second = 3.0;
        config
    }

    /// AGC's gain (output over input) per 100 ms window over time, its settling, and its largest 20 ms step.
    fn agc_trace(label: &str, input: &[f32], output: &[f32]) {
        let trace = gain_trace(input, output, 0, false);
        let gain = summarize(&trace);
        let seconds: Vec<String> = [1usize, 3, 5, 10, 20]
            .iter()
            .map(|s| {
                let at = s * 50;
                let near: Vec<f64> = trace
                    .iter()
                    .skip(at.saturating_sub(25))
                    .take(50)
                    .flatten()
                    .copied()
                    .collect();
                let mean = near.iter().sum::<f64>() / near.len().max(1) as f64;
                format!("{s}s {mean:+5.1}")
            })
            .collect();
        show(label, gain);
        println!("{:<52} gain at {}", "", seconds.join("  "));
    }

    pub(super) fn report() {
        println!(
            "=== send: microphone -> AEC -> DeepFilterNet -> AGC2 (no far end; levels are active speech RMS)"
        );
        for level in [-45.0, -35.0, -25.0] {
            let clean = scaled(&speech(24.0), level);
            let mut noise = Lcg(1);
            let mic: Vec<f32> = clean
                .iter()
                .map(|s| s + (noise.next() - 0.5) * 0.000_6)
                .collect();
            let before = DEEP_FALLBACKS.load(Ordering::Relaxed);
            let aec = through(&mic, &prefs(true, Suppression::None));
            let dfn = through(&mic, &prefs(true, Suppression::DeepFilterNet));
            let fallbacks = DEEP_FALLBACKS.load(Ordering::Relaxed) - before;
            let agc_current = agc(&dfn, earlier_config());
            let agc_official = agc(&dfn, gain_config());
            let agc_alone = agc(&aec, gain_config());
            println!(
                "-- microphone at {level} dBFS: in {:+.1}, after AEC {:+.1}, after AEC+DFN {:+.1}, \
                 + AGC earlier {:+.1}, + AGC official {:+.1}, AEC + AGC official (Krisp off) {:+.1}; \
                 DeepFilterNet late {fallbacks} times",
                active_db(&mic),
                active_db(&aec),
                active_db(&dfn),
                active_db(&agc_current),
                active_db(&agc_official),
                active_db(&agc_alone),
            );
            let lag = envelope_lag(&mic, &dfn);
            show(
                "DeepFilterNet against AEC output",
                summarize(&gain_trace(&aec, &dfn, lag, true)),
            );
            // Only the loudest stretch of each word: a cut here is a jump inside speech, not a quiet tail.
            show(
                "DeepFilterNet, windows within 10 dB of the loudest",
                summarize(&gain_trace_above(&aec, &dfn, lag, true, -10.0)),
            );
            agc_trace(
                "AGC earlier (filtered: 0 dB start, 24 max, 3 dB/s)",
                &dfn,
                &agc_current,
            );
            agc_trace(
                "AGC official eQ (15 dB start, 50 max, 6 dB/s)",
                &dfn,
                &agc_official,
            );
            agc_trace("AGC official, Krisp off", &aec, &agc_alone);
            // The whole send chain against the echo canceller's output: whether gain control behind the denoiser
            // widens the spread (a boost built while the denoiser held speech down, then a loud syllable).
            show(
                "DFN + AGC earlier against AEC output",
                summarize(&gain_trace(&aec, &agc_current, lag, true)),
            );
            show(
                "DFN + AGC eQ against AEC output",
                summarize(&gain_trace(&aec, &agc_official, lag, true)),
            );
        }
    }
}
