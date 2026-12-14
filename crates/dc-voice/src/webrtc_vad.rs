//! WebRTC's voice activity detector (`common_audio/vad`, BSD-3-Clause, The WebRTC project authors), the detector
//! automatic input sensitivity uses in the official voice engine when Advanced Voice Activity is off: `discord_voice.node`
//! sets it up through `WebRtcVad_set_mode` (0x180363990) with `vadAutoThreshold` (`VERY_AGGRESSIVE`, 3) and asks
//! `WebRtcVad_Process` (0x1803639b0) about every processed 10 ms capture frame.
//!
//! A 48 kHz frame is taken down to 8 kHz (`WebRtcSpl_Resample48khzTo8khz`), split into six bands whose log energies are
//! scored against a two-Gaussian noise model and a two-Gaussian speech model (`WebRtcVad_CalcVad8khz`,
//! `GmmProbability`), and the models follow the signal. Every table and constant below is the one in the official
//! module (`WebRtcVad_InitCore` 0x18052b520, the 8 kHz detector 0x18052b9e0, the filter bank 0x1807559c0, the
//! resampler 0x1807558e0), which match upstream's.

const CHANNELS: usize = 6;
const GAUSSIANS: usize = 2;
const TABLE: usize = CHANNELS * GAUSSIANS;
/// 10 ms at 48 kHz and at 8 kHz.
pub(crate) const BLOCK_48K: usize = 480;
const BLOCK_8K: usize = 80;

const SPECTRUM_WEIGHT: [i16; CHANNELS] = [6, 8, 10, 12, 14, 16];
const NOISE_UPDATE: i32 = 655;
const SPEECH_UPDATE: i32 = 6554;
const BACK_ETA: i32 = 154;
const MINIMUM_DIFFERENCE: [i16; CHANNELS] = [544, 544, 576, 576, 576, 576];
const MAXIMUM_SPEECH: [i16; CHANNELS] = [11392, 11392, 11520, 11520, 11520, 11520];
const MINIMUM_MEAN: [i16; GAUSSIANS] = [640, 768];
const MAXIMUM_NOISE: [i16; CHANNELS] = [9216, 9088, 8960, 8832, 8704, 8576];
const NOISE_WEIGHTS: [i16; TABLE] = [34, 62, 72, 66, 53, 25, 94, 66, 56, 62, 75, 103];
const SPEECH_WEIGHTS: [i16; TABLE] = [48, 82, 45, 87, 50, 47, 80, 46, 83, 41, 78, 81];
const NOISE_MEANS: [i16; TABLE] = [
    6738, 4892, 7065, 6715, 6771, 3369, 7646, 3863, 7820, 7266, 5020, 4362,
];
const SPEECH_MEANS: [i16; TABLE] = [
    8306, 10085, 10078, 11823, 11843, 6309, 9473, 9571, 10879, 7581, 8180, 7483,
];
const NOISE_STDS: [i16; TABLE] = [378, 1064, 493, 582, 688, 593, 474, 697, 475, 688, 421, 455];
const SPEECH_STDS: [i16; TABLE] = [
    555, 505, 567, 524, 585, 1231, 509, 828, 492, 1540, 1079, 850,
];
const MAX_SPEECH_FRAMES: i16 = 6;
const MIN_STD: i16 = 384;
const MIN_ENERGY: i16 = 10;

/// `VERY_AGGRESSIVE` for 10 ms frames: the hangover after short and after long speech, and the local and global
/// likelihood thresholds.
const OVER_HANG_MAX_1: i16 = 6;
const OVER_HANG_MAX_2: i16 = 9;
const INDIVIDUAL: i16 = 94;
const TOTAL: i16 = 1100;

const HP_ZERO: [i32; 3] = [6631, -13262, 6631];
const HP_POLE: [i32; 3] = [16384, -7756, 5620];
const ALL_PASS_Q15: [i32; 2] = [20972, 5571];
const OFFSET_VECTOR: [i16; CHANNELS] = [368, 368, 272, 176, 176, 176];
const LOG_CONST: i32 = 24660;
const LOG_ENERGY_INT_PART: i16 = 14336;

const RESAMPLE_ALLPASS: [[i32; 3]; 2] = [[821, 6110, 12382], [3050, 9368, 15063]];
const COEFFICIENTS_48_TO_32: [[i32; 8]; 2] = [
    [778, -2050, 1087, 23285, 12903, -3783, 441, 222],
    [222, 441, -3783, 12903, 23285, 1087, -2050, 778],
];

/// `WebRtcSpl_NormW32`: left shifts that normalise `a`, 0 for 0.
fn norm_w32(a: i32) -> i16 {
    if a == 0 {
        return 0;
    }
    let v = if a < 0 { !a } else { a } as u32;
    (v.leading_zeros() as i16) - 1
}

/// `WebRtcSpl_NormU32`.
fn norm_u32(a: u32) -> i32 {
    if a == 0 { 0 } else { a.leading_zeros() as i32 }
}

/// `WebRtcSpl_DivW32W16`.
fn div_w32_w16(num: i32, den: i16) -> i32 {
    if den != 0 {
        num / i32::from(den)
    } else {
        i32::MAX
    }
}

/// `WebRtcSpl_Energy` with `WebRtcSpl_GetScalingSquare`: the energy of `data`, right shifted so the sum fits.
fn energy(data: &[i16]) -> (i32, i32) {
    let bits = 32 - (data.len() as u32).leading_zeros() as i32;
    // `sabs` is an int16_t: the absolute value of -32768 wraps back to -32768 and never wins.
    let max = data
        .iter()
        .map(|s| if *s > 0 { *s } else { s.wrapping_neg() })
        .fold(-1i16, i16::max);
    let t = i32::from(norm_w32(i32::from(max).wrapping_mul(i32::from(max))));
    let scaling = if max == 0 || t > bits { 0 } else { bits - t };
    let sum = data.iter().fold(0i32, |sum, s| {
        sum.wrapping_add(i32::from(*s).wrapping_mul(i32::from(*s)) >> scaling)
    });
    (sum, scaling)
}

/// One step of the resampler's all-pass sections: `state` holds `[x1, y1, x2, y2]`-style delay pairs.
#[inline]
fn allpass(input: i32, state: &mut [i32], coefs: &[i32; 3]) -> i32 {
    let mut diff = input.wrapping_sub(state[1]);
    diff = (diff.wrapping_add(1 << 13)) >> 14;
    let tmp1 = state[0].wrapping_add(diff.wrapping_mul(coefs[0]));
    state[0] = input;
    diff = tmp1.wrapping_sub(state[2]);
    diff >>= 14;
    if diff < 0 {
        diff += 1;
    }
    let tmp0 = state[1].wrapping_add(diff.wrapping_mul(coefs[1]));
    state[1] = tmp1;
    diff = tmp0.wrapping_sub(state[3]);
    diff >>= 14;
    if diff < 0 {
        diff += 1;
    }
    state[3] = state[2].wrapping_add(diff.wrapping_mul(coefs[2]));
    state[2] = tmp0;
    state[3]
}

/// `WebRtcSpl_DownBy2ShortToInt`.
fn down_by_2_short_to_int(input: &[i16], out: &mut [i32], state: &mut [i32; 8]) {
    let half = input.len() / 2;
    for i in 0..half {
        let x = (i32::from(input[2 * i]) << 15) + (1 << 14);
        out[i] = allpass(x, &mut state[0..4], &RESAMPLE_ALLPASS[1]) >> 1;
    }
    for i in 0..half {
        let x = (i32::from(input[2 * i + 1]) << 15) + (1 << 14);
        out[i] = out[i].wrapping_add(allpass(x, &mut state[4..8], &RESAMPLE_ALLPASS[0]) >> 1);
    }
}

/// `WebRtcSpl_LPBy2IntToInt`: a half-band low pass at the same rate.
fn lp_by_2_int_to_int(input: &[i32], out: &mut [i32], state: &mut [i32; 16]) {
    let half = input.len() / 2;
    // Lower all-pass: odd input to even output.
    let mut tmp0 = state[12];
    for i in 0..half {
        out[2 * i] = allpass(tmp0, &mut state[0..4], &RESAMPLE_ALLPASS[1]) >> 1;
        tmp0 = input[2 * i + 1];
    }
    // Upper all-pass: even input to even output.
    for i in 0..half {
        let y = allpass(input[2 * i], &mut state[4..8], &RESAMPLE_ALLPASS[0]) >> 1;
        out[2 * i] = (out[2 * i].wrapping_add(y)) >> 15;
    }
    // Lower all-pass: even input to odd output.
    for i in 0..half {
        out[2 * i + 1] = allpass(input[2 * i], &mut state[8..12], &RESAMPLE_ALLPASS[1]) >> 1;
    }
    // Upper all-pass: odd input to odd output.
    for i in 0..half {
        let y = allpass(input[2 * i + 1], &mut state[12..16], &RESAMPLE_ALLPASS[0]) >> 1;
        out[2 * i + 1] = (out[2 * i + 1].wrapping_add(y)) >> 15;
    }
}

/// `WebRtcSpl_Resample48khzTo32khz`: three samples in, two out, over `blocks` blocks.
fn resample_48_to_32(input: &[i32], out: &mut [i32], blocks: usize) {
    for m in 0..blocks {
        let x = &input[3 * m..3 * m + 9];
        let mut a = 1i32 << 14;
        let mut b = 1i32 << 14;
        for k in 0..8 {
            a = a.wrapping_add(COEFFICIENTS_48_TO_32[0][k].wrapping_mul(x[k]));
            b = b.wrapping_add(COEFFICIENTS_48_TO_32[1][k].wrapping_mul(x[k + 1]));
        }
        out[2 * m] = a;
        out[2 * m + 1] = b;
    }
}

/// `WebRtcSpl_DownBy2IntToShort`.
fn down_by_2_int_to_short(input: &mut [i32], out: &mut [i16], state: &mut [i32; 8]) {
    let half = input.len() / 2;
    for i in 0..half {
        input[2 * i] = allpass(input[2 * i], &mut state[0..4], &RESAMPLE_ALLPASS[1]) >> 1;
    }
    for i in 0..half {
        input[2 * i + 1] = allpass(input[2 * i + 1], &mut state[4..8], &RESAMPLE_ALLPASS[0]) >> 1;
    }
    for i in 0..half {
        let sum = input[2 * i].wrapping_add(input[2 * i + 1]) >> 15;
        out[i] = sum.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16;
    }
}

#[derive(Clone, Default)]
struct Resampler48To8 {
    s_48_24: [i32; 8],
    s_24_24: [i32; 16],
    s_24_16: [i32; 8],
    s_16_8: [i32; 8],
}

impl Resampler48To8 {
    /// `WebRtcSpl_Resample48khzTo8khz` over one 10 ms block.
    fn run(&mut self, input: &[i16; BLOCK_48K], out: &mut [i16; BLOCK_8K]) {
        let mut tmp = [0i32; 480 + 256];
        let (low, high) = tmp.split_at_mut(256);
        // 48 -> 24
        down_by_2_short_to_int(input, &mut high[..240], &mut self.s_48_24);
        // 24 -> 24, low passed
        let mut lp = [0i32; 240];
        lp_by_2_int_to_int(&high[..240], &mut lp, &mut self.s_24_24);
        low[16..256].copy_from_slice(&lp);
        // 24 -> 16: eight samples of history in front
        low[8..16].copy_from_slice(&self.s_24_16);
        self.s_24_16.copy_from_slice(&low[248..256]);
        let mut sixteen = [0i32; 160];
        resample_48_to_32(&low[8..256], &mut sixteen, 80);
        // 16 -> 8
        down_by_2_int_to_short(&mut sixteen, out, &mut self.s_16_8);
    }
}

/// The detector: `VadInstT` in `VERY_AGGRESSIVE` mode at 48 kHz.
#[derive(Clone)]
pub(crate) struct WebRtcVad {
    resampler: Resampler48To8,
    noise_means: [i16; TABLE],
    speech_means: [i16; TABLE],
    noise_stds: [i16; TABLE],
    speech_stds: [i16; TABLE],
    frame_counter: i32,
    over_hang: i16,
    num_of_speech: i16,
    low_value_vector: [i16; 16 * CHANNELS],
    index_vector: [i16; 16 * CHANNELS],
    mean_value: [i16; CHANNELS],
    upper_state: [i16; 5],
    lower_state: [i16; 5],
    hp_filter_state: [i16; 4],
}

impl Default for WebRtcVad {
    fn default() -> Self {
        Self::new()
    }
}

impl WebRtcVad {
    /// `WebRtcVad_InitCore` followed by `WebRtcVad_set_mode(3)`.
    pub(crate) fn new() -> Self {
        Self {
            resampler: Resampler48To8::default(),
            noise_means: NOISE_MEANS,
            speech_means: SPEECH_MEANS,
            noise_stds: NOISE_STDS,
            speech_stds: SPEECH_STDS,
            frame_counter: 0,
            over_hang: 0,
            num_of_speech: 0,
            low_value_vector: [10000; 16 * CHANNELS],
            index_vector: [0; 16 * CHANNELS],
            mean_value: [1600; CHANNELS],
            upper_state: [0; 5],
            lower_state: [0; 5],
            hp_filter_state: [0; 4],
        }
    }

    /// `WebRtcVad_Process` on one 10 ms block at 48 kHz: whether it is speech (the hangover included).
    pub(crate) fn process(&mut self, block: &[i16; BLOCK_48K]) -> bool {
        let mut narrow = [0i16; BLOCK_8K];
        self.resampler.run(block, &mut narrow);
        let mut features = [0i16; CHANNELS];
        let total = self.features(&narrow, &mut features);
        self.gmm(&features, total) > 0
    }

    /// `WebRtcVad_CalculateFeatures`: the log energy of six bands (80-250, 250-500, 500-1000, 1000-2000, 2000-3000,
    /// 3000-4000 Hz) in Q4, and the frame's approximate total energy.
    fn features(&mut self, data: &[i16; BLOCK_8K], features: &mut [i16; CHANNELS]) -> i16 {
        let mut total = 0i16;
        let mut hp_120 = [0i16; 120];
        let mut lp_120 = [0i16; 120];
        let mut hp_60 = [0i16; 60];
        let mut lp_60 = [0i16; 60];
        let half = BLOCK_8K / 2;
        // Split at 2000 Hz.
        split(
            data,
            &mut self.upper_state[0],
            &mut self.lower_state[0],
            &mut hp_120[..half],
            &mut lp_120[..half],
        );
        // The upper band at 3000 Hz.
        let mut length = half;
        split(
            &hp_120[..length],
            &mut self.upper_state[1],
            &mut self.lower_state[1],
            &mut hp_60[..length / 2],
            &mut lp_60[..length / 2],
        );
        length >>= 1;
        log_of_energy(
            &hp_60[..length],
            OFFSET_VECTOR[5],
            &mut total,
            &mut features[5],
        );
        log_of_energy(
            &lp_60[..length],
            OFFSET_VECTOR[4],
            &mut total,
            &mut features[4],
        );
        // The lower band at 1000 Hz.
        length = half;
        let lower = lp_120;
        split(
            &lower[..length],
            &mut self.upper_state[2],
            &mut self.lower_state[2],
            &mut hp_60[..length / 2],
            &mut lp_60[..length / 2],
        );
        length >>= 1;
        log_of_energy(
            &hp_60[..length],
            OFFSET_VECTOR[3],
            &mut total,
            &mut features[3],
        );
        // 0-1000 Hz at 500 Hz.
        let lower = lp_60;
        split(
            &lower[..length],
            &mut self.upper_state[3],
            &mut self.lower_state[3],
            &mut hp_120[..length / 2],
            &mut lp_120[..length / 2],
        );
        length >>= 1;
        log_of_energy(
            &hp_120[..length],
            OFFSET_VECTOR[2],
            &mut total,
            &mut features[2],
        );
        // 0-500 Hz at 250 Hz.
        let lower = lp_120;
        split(
            &lower[..length],
            &mut self.upper_state[4],
            &mut self.lower_state[4],
            &mut hp_60[..length / 2],
            &mut lp_60[..length / 2],
        );
        length >>= 1;
        log_of_energy(
            &hp_60[..length],
            OFFSET_VECTOR[1],
            &mut total,
            &mut features[1],
        );
        // 80-250 Hz: the lowest band high passed.
        high_pass(
            &lp_60[..length],
            &mut self.hp_filter_state,
            &mut hp_120[..length],
        );
        log_of_energy(
            &hp_120[..length],
            OFFSET_VECTOR[0],
            &mut total,
            &mut features[0],
        );
        total
    }

    /// `GmmProbability` for a 10 ms frame: the decision, then the models' update, then the hangover.
    fn gmm(&mut self, features: &[i16; CHANNELS], total_power: i16) -> i32 {
        let mut vadflag = 0i32;
        if total_power > MIN_ENERGY {
            let mut delta_n = [0i16; TABLE];
            let mut delta_s = [0i16; TABLE];
            let mut ngprvec = [0i16; TABLE];
            let mut sgprvec = [0i16; TABLE];
            let mut sum_log_likelihood_ratios = 0i32;
            for channel in 0..CHANNELS {
                let (mut h0_test, mut h1_test) = (0i32, 0i32);
                let mut noise_probability = [0i32; GAUSSIANS];
                let mut speech_probability = [0i32; GAUSSIANS];
                for k in 0..GAUSSIANS {
                    let g = channel + k * CHANNELS;
                    let p = gaussian_probability(
                        features[channel],
                        self.noise_means[g],
                        self.noise_stds[g],
                        &mut delta_n[g],
                    );
                    noise_probability[k] = i32::from(NOISE_WEIGHTS[g]).wrapping_mul(p);
                    h0_test = h0_test.wrapping_add(noise_probability[k]);
                    let p = gaussian_probability(
                        features[channel],
                        self.speech_means[g],
                        self.speech_stds[g],
                        &mut delta_s[g],
                    );
                    speech_probability[k] = i32::from(SPEECH_WEIGHTS[g]).wrapping_mul(p);
                    h1_test = h1_test.wrapping_add(speech_probability[k]);
                }
                let shifts_h0 = if h0_test == 0 { 31 } else { norm_w32(h0_test) };
                let shifts_h1 = if h1_test == 0 { 31 } else { norm_w32(h1_test) };
                let log_likelihood_ratio = shifts_h0 - shifts_h1;
                sum_log_likelihood_ratios +=
                    i32::from(log_likelihood_ratio) * i32::from(SPECTRUM_WEIGHT[channel]);
                if i32::from(log_likelihood_ratio) * 4 > i32::from(INDIVIDUAL) {
                    vadflag = 1;
                }
                let h0 = (h0_test >> 12) as i16;
                if h0 > 0 {
                    let tmp = ((noise_probability[0] as u32 & 0xFFFF_F000) << 2) as i32;
                    ngprvec[channel] = div_w32_w16(tmp, h0) as i16;
                    ngprvec[channel + CHANNELS] = 16384 - ngprvec[channel];
                } else {
                    ngprvec[channel] = 16384;
                }
                let h1 = (h1_test >> 12) as i16;
                if h1 > 0 {
                    let tmp = ((speech_probability[0] as u32 & 0xFFFF_F000) << 2) as i32;
                    sgprvec[channel] = div_w32_w16(tmp, h1) as i16;
                    sgprvec[channel + CHANNELS] = 16384 - sgprvec[channel];
                }
            }
            vadflag |= i32::from(sum_log_likelihood_ratios >= i32::from(TOTAL));

            let mut maxspe: i16 = 12800;
            for channel in 0..CHANNELS {
                let feature_minimum = self.find_minimum(features[channel], channel);
                let noise_global_mean =
                    weighted_average(&mut self.noise_means, channel, 0, &NOISE_WEIGHTS);
                let tmp1_s16 = (noise_global_mean >> 6) as i16;
                for (k, minimum_mean) in MINIMUM_MEAN.iter().copied().enumerate() {
                    let g = channel + k * CHANNELS;
                    let nmk = self.noise_means[g];
                    let smk = self.speech_means[g];
                    let mut nsk = self.noise_stds[g];
                    let mut ssk = self.speech_stds[g];
                    let mut nmk2 = nmk;
                    if vadflag == 0 {
                        let delt = ((i32::from(ngprvec[g]) * i32::from(delta_n[g])) >> 11) as i16;
                        nmk2 = nmk.wrapping_add(((i32::from(delt) * NOISE_UPDATE) >> 22) as i16);
                    }
                    let ndelt = ((i32::from(feature_minimum) << 4) as i16).wrapping_sub(tmp1_s16);
                    let mut nmk3 = nmk2.wrapping_add(((i32::from(ndelt) * BACK_ETA) >> 9) as i16);
                    let low = ((k as i32 + 5) << 7) as i16;
                    if nmk3 < low {
                        nmk3 = low;
                    }
                    let high = ((72 + k as i32 - channel as i32) << 7) as i16;
                    if nmk3 > high {
                        nmk3 = high;
                    }
                    self.noise_means[g] = nmk3;

                    if vadflag != 0 {
                        let delt = ((i32::from(sgprvec[g]) * i32::from(delta_s[g])) >> 11) as i16;
                        let tmp_s16 = ((i32::from(delt) * SPEECH_UPDATE) >> 21) as i16;
                        let mut smk2 = smk.wrapping_add(((i32::from(tmp_s16) + 1) >> 1) as i16);
                        let maxmu = maxspe.wrapping_add(640);
                        if smk2 < minimum_mean {
                            smk2 = minimum_mean;
                        }
                        if smk2 > maxmu {
                            smk2 = maxmu;
                        }
                        self.speech_means[g] = smk2;
                        let tmp_s16 = ((i32::from(smk) + 4) >> 3) as i16;
                        let tmp_s16 = features[channel].wrapping_sub(tmp_s16);
                        let tmp1_s32 = (i32::from(delta_s[g]) * i32::from(tmp_s16)) >> 3;
                        let tmp2_s32 = tmp1_s32 - 4096;
                        let tmp_s16 = sgprvec[g] >> 2;
                        let tmp1_s32 = i32::from(tmp_s16).wrapping_mul(tmp2_s32);
                        let tmp2_s32 = tmp1_s32 >> 4;
                        let den = (i32::from(ssk) * 10) as i16;
                        let mut tmp_s16 = if tmp2_s32 > 0 {
                            div_w32_w16(tmp2_s32, den) as i16
                        } else {
                            (div_w32_w16(tmp2_s32.wrapping_neg(), den) as i16).wrapping_neg()
                        };
                        tmp_s16 = tmp_s16.wrapping_add(128);
                        ssk = ssk.wrapping_add(tmp_s16 >> 8);
                        if ssk < MIN_STD {
                            ssk = MIN_STD;
                        }
                        self.speech_stds[g] = ssk;
                    } else {
                        let tmp_s16 = features[channel].wrapping_sub(nmk >> 3);
                        let tmp1_s32 = ((i32::from(delta_n[g]) * i32::from(tmp_s16)) >> 3) - 4096;
                        let tmp_s16 = ((i32::from(ngprvec[g]) + 2) >> 2) as i16;
                        let tmp2_s32 = i32::from(tmp_s16).wrapping_mul(tmp1_s32);
                        let tmp1_s32 = tmp2_s32 >> 14;
                        let mut tmp_s16 = if tmp1_s32 > 0 {
                            div_w32_w16(tmp1_s32, nsk) as i16
                        } else {
                            (div_w32_w16(tmp1_s32.wrapping_neg(), nsk) as i16).wrapping_neg()
                        };
                        tmp_s16 = tmp_s16.wrapping_add(32);
                        nsk = nsk.wrapping_add(tmp_s16 >> 6);
                        if nsk < MIN_STD {
                            nsk = MIN_STD;
                        }
                        self.noise_stds[g] = nsk;
                    }
                }

                // Keep the two models apart.
                let mut noise_global_mean =
                    weighted_average(&mut self.noise_means, channel, 0, &NOISE_WEIGHTS);
                let mut speech_global_mean =
                    weighted_average(&mut self.speech_means, channel, 0, &SPEECH_WEIGHTS);
                let diff = ((speech_global_mean >> 9) as i16)
                    .wrapping_sub((noise_global_mean >> 9) as i16);
                if diff < MINIMUM_DIFFERENCE[channel] {
                    let tmp_s16 = i32::from(MINIMUM_DIFFERENCE[channel].wrapping_sub(diff));
                    let up = ((13 * tmp_s16) >> 2) as i16;
                    let down = ((3 * tmp_s16) >> 2) as i16;
                    speech_global_mean =
                        weighted_average(&mut self.speech_means, channel, up, &SPEECH_WEIGHTS);
                    noise_global_mean = weighted_average(
                        &mut self.noise_means,
                        channel,
                        down.wrapping_neg(),
                        &NOISE_WEIGHTS,
                    );
                }
                maxspe = MAXIMUM_SPEECH[channel];
                let mut tmp2_s16 = (speech_global_mean >> 7) as i16;
                if tmp2_s16 > maxspe {
                    tmp2_s16 -= maxspe;
                    for k in 0..GAUSSIANS {
                        let g = channel + k * CHANNELS;
                        self.speech_means[g] = self.speech_means[g].wrapping_sub(tmp2_s16);
                    }
                }
                let mut tmp2_s16 = (noise_global_mean >> 7) as i16;
                if tmp2_s16 > MAXIMUM_NOISE[channel] {
                    tmp2_s16 -= MAXIMUM_NOISE[channel];
                    for k in 0..GAUSSIANS {
                        let g = channel + k * CHANNELS;
                        self.noise_means[g] = self.noise_means[g].wrapping_sub(tmp2_s16);
                    }
                }
            }
            self.frame_counter += 1;
        }

        // The hangover.
        if vadflag == 0 {
            if self.over_hang > 0 {
                vadflag = 2 + i32::from(self.over_hang);
                self.over_hang -= 1;
            }
            self.num_of_speech = 0;
        } else {
            self.num_of_speech += 1;
            if self.num_of_speech > MAX_SPEECH_FRAMES {
                self.num_of_speech = MAX_SPEECH_FRAMES;
                self.over_hang = OVER_HANG_MAX_2;
            } else {
                self.over_hang = OVER_HANG_MAX_1;
            }
        }
        vadflag
    }

    /// `WebRtcVad_FindMinimum`: keeps the 16 smallest values of the last 100 frames of a band, and returns the
    /// smoothed median of the smallest five.
    fn find_minimum(&mut self, feature_value: i16, channel: usize) -> i16 {
        let offset = channel << 4;
        let age = &mut self.index_vector[offset..offset + 16];
        let smallest = &mut self.low_value_vector[offset..offset + 16];
        for i in 0..16 {
            if age[i] != 100 {
                age[i] += 1;
            } else {
                for j in i..15 {
                    smallest[j] = smallest[j + 1];
                    age[j] = age[j + 1];
                }
                age[15] = 101;
                smallest[15] = 10000;
            }
        }
        let position = (0..16).find(|&i| feature_value < smallest[i]);
        if let Some(position) = position {
            for i in (position + 1..16).rev() {
                smallest[i] = smallest[i - 1];
                age[i] = age[i - 1];
            }
            smallest[position] = feature_value;
            age[position] = 1;
        }
        let mut current_median: i16 = 1600;
        if self.frame_counter > 2 {
            current_median = smallest[2];
        } else if self.frame_counter > 0 {
            current_median = smallest[0];
        }
        let mut alpha: i32 = 0;
        if self.frame_counter > 0 {
            alpha = if current_median < self.mean_value[channel] {
                6553
            } else {
                32439
            };
        }
        let mut tmp32 = (alpha + 1) * i32::from(self.mean_value[channel]);
        tmp32 += (i32::from(i16::MAX) - alpha) * i32::from(current_median);
        tmp32 += 16384;
        self.mean_value[channel] = (tmp32 >> 15) as i16;
        self.mean_value[channel]
    }
}

/// `WeightedAverage`: moves both Gaussians of `channel` by `offset` and returns their weighted mean.
fn weighted_average(
    data: &mut [i16; TABLE],
    channel: usize,
    offset: i16,
    weights: &[i16; TABLE],
) -> i32 {
    let mut average = 0i32;
    for k in 0..GAUSSIANS {
        let g = channel + k * CHANNELS;
        data[g] = data[g].wrapping_add(offset);
        average = average.wrapping_add(i32::from(data[g]) * i32::from(weights[g]));
    }
    average
}

/// `WebRtcVad_GaussianProbability`: `(1 / s) * exp(-(x - m)^2 / (2 * s^2))` in Q20, and `(x - m) / s^2` in Q11.
fn gaussian_probability(input: i16, mean: i16, std: i16, delta: &mut i16) -> i32 {
    let tmp32 = 131072 + i32::from(std >> 1);
    let inv_std = div_w32_w16(tmp32, std) as i16;
    let tmp16 = inv_std >> 2;
    let inv_std2 = ((i32::from(tmp16) * i32::from(tmp16)) >> 2) as i16;
    let tmp16 = (input.wrapping_shl(3)).wrapping_sub(mean);
    *delta = ((i32::from(inv_std2) * i32::from(tmp16)) >> 10) as i16;
    let tmp32 = (i32::from(*delta) * i32::from(tmp16)) >> 9;
    let mut exp_value: i16 = 0;
    if tmp32 < 22005 {
        let mut tmp16 = ((5909 * tmp32) >> 12) as i16;
        tmp16 = tmp16.wrapping_neg();
        exp_value = 0x0400 | (tmp16 & 0x03FF);
        tmp16 = !tmp16;
        tmp16 >>= 10;
        tmp16 += 1;
        exp_value = ((i32::from(exp_value)) >> i32::from(tmp16)) as i16;
    }
    i32::from(inv_std) * i32::from(exp_value)
}

/// `AllPassFilter` over every other sample of `data`.
fn all_pass(data: &[i16], coefficient: i32, state: &mut i16, out: &mut [i16]) {
    let mut state32 = i32::from(*state) * (1 << 16);
    for (n, out) in out.iter_mut().enumerate() {
        let x = i32::from(data[2 * n]);
        let tmp32 = state32.wrapping_add(coefficient * x);
        let tmp16 = (tmp32 >> 16) as i16;
        *out = tmp16;
        state32 = (x * (1 << 14)).wrapping_sub(coefficient * i32::from(tmp16));
        state32 = state32.wrapping_mul(2);
    }
    *state = (state32 >> 16) as i16;
}

/// `SplitFilter`: the high and low halves of `data`, each at half the rate.
fn split(data: &[i16], upper: &mut i16, lower: &mut i16, hp: &mut [i16], lp: &mut [i16]) {
    all_pass(data, ALL_PASS_Q15[0], upper, hp);
    all_pass(&data[1..], ALL_PASS_Q15[1], lower, lp);
    for (h, l) in hp.iter_mut().zip(lp.iter_mut()) {
        let tmp = *h;
        *h = h.wrapping_sub(*l);
        *l = l.wrapping_add(tmp);
    }
}

/// `HighPassFilter`: an 80 Hz high pass at 500 Hz.
fn high_pass(data: &[i16], state: &mut [i16; 4], out: &mut [i16]) {
    for (x, out) in data.iter().zip(out.iter_mut()) {
        let mut tmp32 = HP_ZERO[0] * i32::from(*x);
        tmp32 += HP_ZERO[1] * i32::from(state[0]);
        tmp32 += HP_ZERO[2] * i32::from(state[1]);
        state[1] = state[0];
        state[0] = *x;
        tmp32 -= HP_POLE[1] * i32::from(state[2]);
        tmp32 -= HP_POLE[2] * i32::from(state[3]);
        state[3] = state[2];
        state[2] = (tmp32 >> 14) as i16;
        *out = state[2];
    }
}

/// `LogOfEnergy`: the band's energy in dB (Q4) plus `offset`, and the running total while it is small.
fn log_of_energy(data: &[i16], offset: i16, total: &mut i16, log_energy: &mut i16) {
    let (sum, mut tot_rshifts) = energy(data);
    let mut energy = sum as u32;
    if energy == 0 {
        *log_energy = offset;
        return;
    }
    let normalizing_rshifts = 17 - norm_u32(energy);
    let mut log2_energy = LOG_ENERGY_INT_PART;
    tot_rshifts += normalizing_rshifts;
    if normalizing_rshifts < 0 {
        energy <<= -normalizing_rshifts;
    } else {
        energy >>= normalizing_rshifts;
    }
    log2_energy = log2_energy.wrapping_add(((energy & 0x3FFF) >> 4) as i16);
    let mut value =
        (((LOG_CONST * i32::from(log2_energy)) >> 19) + ((tot_rshifts * LOG_CONST) >> 9)) as i16;
    if value < 0 {
        value = 0;
    }
    *log_energy = value.wrapping_add(offset);
    if *total <= MIN_ENERGY {
        if tot_rshifts >= 0 {
            *total = total.wrapping_add(MIN_ENERGY + 1);
        } else {
            *total = total.wrapping_add((energy >> -tot_rshifts) as i16);
        }
    }
}

/// A float frame block as the voice engine's 16-bit capture frame.
pub(crate) fn to_i16(block: &[f32]) -> [i16; BLOCK_48K] {
    std::array::from_fn(|i| {
        let s = block[i];
        if s.is_finite() {
            (s * 32_768.0).round().clamp(-32_768.0, 32_767.0) as i16
        } else {
            0
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(level: f32, hz: f32, phase: &mut f32) -> [i16; BLOCK_48K] {
        std::array::from_fn(|_| {
            *phase += std::f32::consts::TAU * hz / 48_000.0;
            ((*phase).sin() * level * 32_767.0) as i16
        })
    }

    #[test]
    fn silence_is_never_speech() {
        let mut vad = WebRtcVad::new();
        for _ in 0..200 {
            assert!(!vad.process(&[0; BLOCK_48K]));
        }
    }

    #[test]
    fn the_hangover_follows_the_very_aggressive_tables() {
        // Speech held longer than six blocks leaves nine blocks of hangover, shorter speech six.
        for (run, hangover) in [(7, OVER_HANG_MAX_2), (3, OVER_HANG_MAX_1)] {
            let mut vad = WebRtcVad::new();
            vad.num_of_speech = run - 1;
            vad.over_hang = 0;
            // Through the hysteresis alone: a voiced block, then blocks too quiet to score.
            vad.num_of_speech += 1;
            vad.over_hang = if vad.num_of_speech > MAX_SPEECH_FRAMES {
                OVER_HANG_MAX_2
            } else {
                OVER_HANG_MAX_1
            };
            let held = (0..20).filter(|_| vad.gmm(&[0; CHANNELS], 0) > 0).count();
            assert_eq!(held, hangover as usize);
        }
    }

    #[test]
    fn a_voiced_tone_over_a_quiet_room_is_speech() {
        let mut vad = WebRtcVad::new();
        let mut phase = 0.0;
        let mut rng = 1u32;
        let mut noise = || -> [i16; BLOCK_48K] {
            std::array::from_fn(|_| {
                rng = rng.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                ((rng >> 16) as i16) >> 9
            })
        };
        for _ in 0..100 {
            vad.process(&noise());
        }
        let voiced = (0..50)
            .filter(|_| {
                let t = tone(0.3, 220.0, &mut phase);
                let n = noise();
                let mixed: [i16; BLOCK_48K] = std::array::from_fn(|i| t[i].saturating_add(n[i]));
                vad.process(&mixed)
            })
            .count();
        assert!(voiced > 40, "voiced {voiced}");
    }
}
