//! Animalese (`src/equicordplugins/animalese/index.ts`, GPL-3.0-or-later):
//! syllable tokenization and fixed-slot resampled / synthesized babble PCM builder.

use std::collections::HashMap;

pub(crate) const EQUIBORED_ANIMALES_BASE: &str =
    "https://raw.githubusercontent.com/Equicord/Equibored/main/sounds/animalese";

/// Maps normalized message text into Equibored Animalese clip names (`sound01`..`sound30`),
/// honoring `sh` -> `sound27`, `th` -> `sound28`, `,`/`?` -> `sound30`, adjacent deduplication,
/// and the configured maximum character count.
pub(crate) fn extract_syllables(text: &str, max_len: usize) -> Vec<&'static str> {
    if max_len == 0 || contains_url(text) {
        return Vec::new();
    }
    let truncated: String = text.chars().take(max_len).collect();
    let lower: Vec<char> = truncated.to_lowercase().chars().collect();
    let mut out = Vec::with_capacity(lower.len());
    let mut i = 0;
    while i < lower.len() {
        let ch = lower[i];
        let prev = i.checked_sub(1).and_then(|k| lower.get(k).copied());
        let next = lower.get(i + 1).copied();
        if ch == 's' && next == Some('h') {
            out.push("sound27");
            i += 2;
            continue;
        }
        if ch == 't' && next == Some('h') {
            out.push("sound28");
            i += 2;
            continue;
        }
        if ch == 'h' && matches!(prev, Some('s') | Some('t')) {
            i += 1;
            continue;
        }
        if ch == ',' || ch == '?' {
            out.push("sound30");
            i += 1;
            continue;
        }
        if Some(ch) == prev {
            i += 1;
            continue;
        }
        if ch.is_ascii_lowercase() {
            let idx = (ch as u8 - b'a') as usize;
            out.push(LETTER_SOUNDS[idx]);
        }
        i += 1;
    }
    out
}

pub(crate) fn contains_url(text: &str) -> bool {
    text.contains("http://") || text.contains("https://")
}

pub(crate) fn sound_url(quality: &str, name: &str) -> String {
    let dir = match quality {
        "med" => "med",
        "low" => "low",
        _ => "high",
    };
    format!("{EQUIBORED_ANIMALES_BASE}/{dir}/{name}.wav")
}

pub(crate) fn all_syllable_names() -> Vec<&'static str> {
    let mut names: Vec<&'static str> = LETTER_SOUNDS.to_vec();
    names.push("sound27");
    names.push("sound28");
    names.push("sound30");
    names
}

/// Renders mono PCM samples at `sample_rate` Hz by resampling cached WAV syllable buffers
/// (or generating a smooth vowel-formant tone per letter if clips are still downloading).
pub(crate) fn render_babble(
    syllables: &[&str],
    clips: &HashMap<String, Vec<f32>>,
    clip_rate: u32,
    sample_rate: u32,
    speed: f32,
    pitch: f32,
    is_question: bool,
) -> Vec<f32> {
    if syllables.is_empty() || sample_rate == 0 {
        return Vec::new();
    }
    let speed = speed.clamp(0.5, 1.5);
    let pitch = pitch.clamp(0.75, 1.5);
    let slot_len = ((sample_rate as f32) * (0.09 / speed)).round().max(1.0) as usize;
    let tail_len = (sample_rate as usize / 20).max(1);
    let mut out = vec![0.0f32; syllables.len() * slot_len + tail_len];
    let rate_ratio = clip_rate.max(1) as f32 / sample_rate as f32;

    for (idx, &sym) in syllables.iter().enumerate() {
        let offset = idx * slot_len;
        let detune = 1.0 + (((idx * 7) % 11) as f32 - 5.0) * 0.015;
        let mut pitch_shift = (2.8 * pitch) * detune;
        if is_question && (idx as f32) >= (syllables.len() as f32) * 0.8 {
            let denom = ((syllables.len() as f32) * 0.2).max(1.0);
            let progress = ((idx as f32) - (syllables.len() as f32) * 0.8) / denom;
            pitch_shift += progress * 0.1 + 0.1;
        }
        if let Some(src) = clips.get(sym).filter(|s| !s.is_empty()) {
            let step = pitch_shift * rate_ratio;
            let max_out = (((src.len() as f32) / step) as usize).min(slot_len);
            for j in 0..max_out {
                let pos = (j as f32) * step;
                let lo = pos as usize;
                let frac = pos - (lo as f32);
                let s0 = src.get(lo).copied().unwrap_or(0.0);
                let s1 = src.get(lo + 1).copied().unwrap_or(s0);
                let sample = s0 + (s1 - s0) * frac;
                if let Some(cell) = out.get_mut(offset + j) {
                    *cell = (*cell + sample).clamp(-1.0, 1.0);
                }
            }
        } else {
            // Pure synthesized babble fallback when WAV clips are not cached yet.
            let seed = sym
                .strip_prefix("sound")
                .and_then(|s| s.parse::<u32>().ok())
                .unwrap_or(1);
            let freq = (240.0 + (seed as f32) * 18.0) * pitch * detune;
            let len = (slot_len * 4 / 5).max(1);
            for j in 0..len {
                let t = (j as f32) / (sample_rate as f32);
                let env = ((j as f32) / 32.0).min(1.0) * (1.0 - (j as f32) / (len as f32)).max(0.0);
                let tone = (std::f32::consts::TAU * freq * t).sin() * 0.35
                    + (std::f32::consts::TAU * freq * 2.0 * t).sin() * 0.15;
                if let Some(cell) = out.get_mut(offset + j) {
                    *cell = (*cell + tone * env * 0.6).clamp(-1.0, 1.0);
                }
            }
        }
    }
    out
}

const LETTER_SOUNDS: [&str; 26] = [
    "sound01", "sound02", "sound03", "sound04", "sound05", "sound06", "sound07", "sound08",
    "sound09", "sound10", "sound11", "sound12", "sound13", "sound14", "sound15", "sound16",
    "sound17", "sound18", "sound19", "sound20", "sound21", "sound22", "sound23", "sound24",
    "sound25", "sound26",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_digraphs_punctuation_and_dedupes_adjacent_letters() {
        assert_eq!(
            extract_syllables("Shh, the?", 50),
            ["sound27", "sound30", "sound28", "sound05", "sound30"]
        );
        assert_eq!(
            extract_syllables("boop", 50),
            ["sound02", "sound15", "sound16"]
        );
        assert!(extract_syllables("look https://example.com", 50).is_empty());
        assert_eq!(extract_syllables("abcdef", 3).len(), 3);
    }

    #[test]
    fn synthesizes_non_empty_samples_without_clips() {
        let samples = render_babble(
            &["sound08", "sound09"],
            &HashMap::new(),
            48_000,
            48_000,
            1.0,
            1.0,
            false,
        );
        assert!(samples.len() > 4_000);
        assert!(samples.iter().any(|&v| v.abs() > 0.01));
    }
}
