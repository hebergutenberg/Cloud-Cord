//! Offline measurements of the voice gate at the ends of phrases: the recorded speech
//! (`tests/fixtures/voice_message.ogg`) in sentences trailing off, through the worker's chain, with the speech
//! detector's verdicts compared per 10 ms against the clean speech. Numbers are printed with `--nocapture`.
use crate::capture_lab::{Chain, Far, Scene, quiet_call_scene, scene};
use crate::process::ProcessingPrefs;
use crate::speech_lab::ready_processor;
use sonora_agc2::vad_wrapper::VoiceActivityDetectorWrapper;

const FRAME: usize = 960;
const BLOCK: usize = 480;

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

fn scaled_block(block: &[f32]) -> [f32; BLOCK] {
    std::array::from_fn(|i| (block[i] * 32_768.0).clamp(-32_768.0, 32_767.0))
}

/// Per 10 ms block: the clean speech's level, and the speech probability of each detector variant.
pub(crate) struct Trace {
    pub clean_db: Vec<f64>,
    pub post_db: Vec<f64>,
    pub variants: Vec<(&'static str, Vec<f32>)>,
}

pub(crate) fn trace(scene: &Scene, prefs: &ProcessingPrefs, far: Far) -> Trace {
    let mut processor = ready_processor(prefs);
    processor.reset();
    let backend = sonora_simd::detect_backend();
    let mut post_reset = VoiceActivityDetectorWrapper::new(backend, 48_000);
    let mut post_steady =
        VoiceActivityDetectorWrapper::with_reset_period(i32::MAX / 10 * 10, backend, 48_000);
    let mut pre_steady =
        VoiceActivityDetectorWrapper::with_reset_period(i32::MAX / 10 * 10, backend, 48_000);
    let mut gmm_post = crate::webrtc_vad::WebRtcVad::new();
    let mut gmm_pre = crate::webrtc_vad::WebRtcVad::new();
    let frames = scene.mic.len() / FRAME;
    let mut out = Trace {
        clean_db: Vec::new(),
        post_db: Vec::new(),
        variants: vec![
            ("rnn post, reset 1.5 s", Vec::new()),
            ("rnn post, no reset", Vec::new()),
            ("rnn pre, no reset", Vec::new()),
            ("webrtc vad post", Vec::new()),
            ("webrtc vad pre", Vec::new()),
        ],
    };
    for f in 0..frames {
        let span = f * FRAME..(f + 1) * FRAME;
        if !matches!(far, Far::Nobody) {
            let reference: crate::Frame = scene.far[span.clone()].try_into().unwrap();
            processor.render(&reference, prefs);
        }
        let mut frame: crate::Frame = scene.mic[span.clone()].try_into().unwrap();
        let before = frame;
        processor.capture(&mut frame, prefs);
        for half in 0..2 {
            let b = half * BLOCK..(half + 1) * BLOCK;
            out.clean_db.push(db(power(
                &scene.clean[f * FRAME + b.start..f * FRAME + b.end],
            )));
            out.post_db.push(db(power(&frame[b.clone()])));
            out.variants[0]
                .1
                .push(post_reset.analyze(&scaled_block(&frame[b.clone()])));
            out.variants[1]
                .1
                .push(post_steady.analyze(&scaled_block(&frame[b.clone()])));
            out.variants[2]
                .1
                .push(pre_steady.analyze(&scaled_block(&before[b.clone()])));
            let post = crate::webrtc_vad::to_i16(&frame[b.clone()]);
            out.variants[3]
                .1
                .push(f32::from(u8::from(gmm_post.process(&post))));
            let pre = crate::webrtc_vad::to_i16(&before[b]);
            out.variants[4]
                .1
                .push(f32::from(u8::from(gmm_pre.process(&pre))));
        }
    }
    out
}

/// The official gate's timing: open from the first block over `activation`, held 25 blocks (`vadTrailing`) after the
/// last one.
fn official_gate(probability: &[f32], activation: f32) -> Vec<bool> {
    let mut since = u32::MAX;
    probability
        .iter()
        .map(|p| {
            if *p > activation {
                since = 0;
            } else {
                since = since.saturating_add(1);
            }
            since < 25
        })
        .collect()
}

/// gravecord's gate as it is: a verdict per 20 ms (the higher half), open while any of the last ten was speech and
/// ten frames after.
fn current_gate(probability: &[f32], activation: f32) -> Vec<bool> {
    let mut history = [false; 10];
    let (mut index, mut counter, mut silent) = (0usize, 0usize, 10usize);
    let mut out = Vec::with_capacity(probability.len());
    for pair in probability.chunks(2) {
        let over = pair.iter().copied().fold(0.0, f32::max) >= activation;
        if history[index] {
            counter -= 1;
        }
        history[index] = over;
        if over {
            counter += 1;
        }
        index = (index + 1) % 10;
        if counter > 0 {
            silent = 0;
        } else {
            silent += 1;
        }
        let open = counter > 0 || silent < 10;
        out.extend(std::iter::repeat_n(open, pair.len()));
    }
    out
}

/// Blocks per talk period of the lab scenes: 3.4 s of talk, then 1.6 s of pause (`capture_lab::scene`).
const PERIOD: usize = 500;
const TALK: usize = 340;

/// What a gate did with the speech, per talk period: the share of voiced blocks it left closed by level below the
/// period's loudest (0-10, 10-20, 20-30, 30-40 dB), the share it left closed in the last second of talk, and the share
/// of pause blocks from 400 ms after the talk that it opened.
pub(crate) fn score(clean_db: &[f64], open: &[bool]) -> ([f64; 4], f64, f64) {
    let (mut missed, mut voiced) = ([0usize; 4], [0usize; 4]);
    let (mut tail_missed, mut tail) = (0usize, 0usize);
    let (mut false_open, mut pause) = (0usize, 0usize);
    for period in clean_db.chunks(PERIOD).zip(open.chunks(PERIOD)) {
        let (levels, gates) = period;
        let talk = TALK.min(levels.len());
        let peak = levels[..talk].iter().copied().fold(f64::MIN, f64::max);
        for (n, (level, gate)) in levels.iter().zip(gates).enumerate() {
            if n < talk {
                let below = peak - level;
                if below < 40.0 {
                    let band = (below / 10.0) as usize;
                    voiced[band] += 1;
                    if !gate {
                        missed[band] += 1;
                    }
                    if n + 100 >= talk {
                        tail += 1;
                        if !gate {
                            tail_missed += 1;
                        }
                    }
                }
            } else if n >= talk + 40 {
                pause += 1;
                if *gate {
                    false_open += 1;
                }
            }
        }
    }
    let shares = std::array::from_fn(|b| missed[b] as f64 / voiced[b].max(1) as f64);
    (
        shares,
        tail_missed as f64 / tail.max(1) as f64,
        false_open as f64 / pause.max(1) as f64,
    )
}

/// Runs of speech in the clean signal: blocks within 35 dB of the loudest, gaps shorter than 150 ms merged.
pub(crate) fn runs(clean_db: &[f64]) -> Vec<(usize, usize)> {
    let peak = clean_db.iter().copied().fold(f64::MIN, f64::max);
    let mut out: Vec<(usize, usize)> = Vec::new();
    for (n, level) in clean_db.iter().enumerate() {
        if peak - level < 35.0 {
            match out.last_mut() {
                Some((_, end)) if n - *end <= 15 => *end = n + 1,
                _ => out.push((n, n + 1)),
            }
        }
    }
    out.retain(|(start, end)| end - start >= 10);
    out
}

/// Per run of speech longer than 300 ms: how far before its end the gate closed (in ms, 0 when it stayed open to
/// the end), and the share of runs it cut by more than 50 ms.
fn ends(clean_db: &[f64], open: &[bool]) -> (f64, f64) {
    let mut cut = Vec::new();
    for (start, end) in runs(clean_db) {
        if end - start < 30 {
            continue;
        }
        let last_open = (start..end).rev().find(|n| open[*n]);
        cut.push(match last_open {
            Some(n) => (end - 1 - n) as f64 * 10.0,
            None => (end - start) as f64 * 10.0,
        });
    }
    let mean = cut.iter().sum::<f64>() / cut.len().max(1) as f64;
    let share = cut.iter().filter(|c| **c > 50.0).count() as f64 / cut.len().max(1) as f64;
    (mean, share)
}

fn line(label: &str, clean_db: &[f64], open: &[bool]) {
    let (missed, _, false_open) = score(clean_db, open);
    let (mean_cut, cut_share) = ends(clean_db, open);
    println!(
        "{label:34} missed by band {:>5.1?} ends cut {:>5.1} % (mean {:>5.0} ms) noise open {:>4.1}",
        missed.map(|m| m * 100.0),
        cut_share * 100.0,
        mean_cut,
        false_open * 100.0
    );
}

fn report(name: &str, trace: &Trace) {
    println!("== {name}");
    let rnn_reset = &trace.variants[0].1;
    let rnn = &trace.variants[1].1;
    let gmm = &trace.variants[3].1;
    line(
        "shipped: rnn+reset, 10/10 frames",
        &trace.clean_db,
        &current_gate(rnn_reset, 0.5),
    );
    line(
        "official: webrtc vad, 25 blocks",
        &trace.clean_db,
        &official_gate(gmm, 0.5),
    );
    line(
        "rnn+reset 0.5, 25 blocks",
        &trace.clean_db,
        &official_gate(rnn_reset, 0.5),
    );
    for activation in [0.5f32, 0.3, 0.2, 0.1, 0.05] {
        line(
            &format!("rnn {activation}, 25 blocks"),
            &trace.clean_db,
            &official_gate(rnn, activation),
        );
    }
    let union: Vec<f32> = rnn
        .iter()
        .zip(gmm)
        .map(|(r, g)| if *g > 0.5 { 1.0 } else { *r })
        .collect();
    line(
        "rnn 0.5 or webrtc vad, 25 blocks",
        &trace.clean_db,
        &official_gate(&union, 0.5),
    );
    line(
        "rnn opens, either holds",
        &trace.clean_db,
        &held_by_either(rnn, gmm, 0.5),
    );
}

/// The last 600 ms of a few runs, 10 ms per column: clean level under the loudest (tens of dB), the RNN's
/// probability (tenths), the WebRTC detector, and the shipped gate.
fn timeline(trace: &Trace) {
    let peak = trace.clean_db.iter().copied().fold(f64::MIN, f64::max);
    let shipped = current_gate(&trace.variants[0].1, 0.5);
    for (start, end) in runs(&trace.clean_db)
        .into_iter()
        .filter(|(s, e)| e - s >= 60)
        .take(6)
    {
        let from = end.saturating_sub(60).max(start);
        let to = (end + 30).min(trace.clean_db.len());
        let row = |f: &dyn Fn(usize) -> char| (from..to).map(f).collect::<String>();
        println!("run {start}..{end}");
        println!(
            " db  {}",
            row(&|n| char::from_digit(
                ((peak - trace.clean_db[n]) / 10.0).clamp(0.0, 9.0) as u32,
                10
            )
            .unwrap())
        );
        println!(
            " rnn {}",
            row(
                &|n| char::from_digit((trace.variants[1].1[n] * 10.0).clamp(0.0, 9.0) as u32, 10)
                    .unwrap()
            )
        );
        println!(
            " rst {}",
            row(
                &|n| char::from_digit((trace.variants[0].1[n] * 10.0).clamp(0.0, 9.0) as u32, 10)
                    .unwrap()
            )
        );
        println!(
            " vad {}",
            row(&|n| if trace.variants[3].1[n] > 0.5 {
                '#'
            } else {
                '.'
            })
        );
        println!(" now {}", row(&|n| if shipped[n] { '#' } else { '.' }));
    }
}

#[test]
#[ignore = "measurement; run with --ignored --nocapture"]
fn tails() {
    let prefs = Chain::DEFAULTS.prefs();
    let talk = scene(-30.0, true, Some(-62.0), false, Far::Nobody, 40.0);
    let talk_trace = trace(&talk, &prefs, Far::Nobody);
    report("trailing sentences, -30 dBFS, room -62", &talk_trace);
    timeline(&talk_trace);
    report(
        "quiet microphone",
        &trace(&quiet_call_scene(40.0), &prefs, Far::Nobody),
    );
    let noisy = scene(-26.0, true, Some(-45.0), true, Far::Nobody, 40.0);
    report(
        "trailing sentences, -26 dBFS, fan -45 and keys",
        &trace(&noisy, &prefs, Far::Nobody),
    );
    let loud_room = scene(-26.0, true, Some(-40.0), false, Far::Nobody, 40.0);
    report(
        "trailing sentences, -26 dBFS, fan -40",
        &trace(&loud_room, &prefs, Far::Nobody),
    );
}

/// The official timing where only the RNN opens the gate, and either detector keeps it open.
fn held_by_either(rnn: &[f32], gmm: &[f32], activation: f32) -> Vec<bool> {
    let mut since = 25u32;
    rnn.iter()
        .zip(gmm)
        .map(|(r, g)| {
            let open = since < 25;
            since = if *r > activation || (open && *g > 0.5) {
                0
            } else {
                since.saturating_add(1)
            };
            since < 25
        })
        .collect()
}

/// The shipped gate against the official timing with the RNN or WebRTC's detector, over every suppression choice and
/// gain control on and off, in noise with keys, on a quiet microphone, and with the far end through speakers.
#[test]
#[ignore = "measurement; run with --ignored --nocapture"]
fn matrix() {
    use crate::process::Suppression;
    let scenes = [
        (
            "fan -40 + keys",
            scene(-26.0, true, Some(-40.0), true, Far::Nobody, 30.0),
            Far::Nobody,
        ),
        ("quiet microphone", quiet_call_scene(30.0), Far::Nobody),
        (
            "speakers, room -50",
            scene(-26.0, true, Some(-50.0), false, Far::Speakers, 30.0),
            Far::Speakers,
        ),
    ];
    for (name, scene, far) in &scenes {
        for suppression in [
            Suppression::None,
            Suppression::Standard,
            Suppression::DeepFilterNet,
        ] {
            for agc in [true, false] {
                let chain = Chain {
                    suppression,
                    agc,
                    echo: true,
                };
                let t = trace(scene, &chain.prefs(), *far);
                println!("== {name}: {suppression:?} agc={agc}");
                let rnn = &t.variants[1].1;
                let gmm = &t.variants[3].1;
                let union: Vec<f32> = rnn
                    .iter()
                    .zip(gmm)
                    .map(|(r, g)| if *g > 0.5 { 1.0 } else { *r })
                    .collect();
                line("shipped", &t.clean_db, &current_gate(&t.variants[0].1, 0.5));
                line("rnn 0.5", &t.clean_db, &official_gate(rnn, 0.5));
                line("webrtc vad", &t.clean_db, &official_gate(gmm, 0.5));
                line(
                    "rnn 0.5 or webrtc vad",
                    &t.clean_db,
                    &official_gate(&union, 0.5),
                );
                line(
                    "rnn opens, either holds",
                    &t.clean_db,
                    &held_by_either(rnn, gmm, 0.5),
                );
                let deep = suppression == Suppression::DeepFilterNet;
                line(
                    "shipping now",
                    &t.clean_db,
                    &if deep {
                        official_gate(&union, 0.5)
                    } else {
                        held_by_either(rnn, gmm, 0.5)
                    },
                );
            }
        }
    }
}
