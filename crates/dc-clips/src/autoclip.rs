//! Real-time voice & game audio excitement detector for Nitro Auto Clipping.
//!
//! Tracks per-speaker 1-second RMS, adaptive speaking baselines, and sub-window burstiness so
//! sudden shouting, laughter bursts, and multi-speaker group reactions trigger an automatic
//! clip save after a 10-second post-trigger window (capturing the full reaction), with a
//! cooldown to suppress overlapping clips and smart RMS-based trim boundaries.

use serde_json::Value;
use std::collections::{BTreeMap, VecDeque};

/// Post-trigger delay before cutting the clip so the reaction after the hype moment is captured.
pub const POST_TRIGGER_DELAY_MS: u64 = 10_000;
/// Minimum time between two automatic clip saves.
pub const COOLDOWN_MS: u64 = 45_000;
/// Default auto-clip trimmed length around the peak moment (30 seconds).
pub const DEFAULT_TRIM_MS: u64 = 30_000;
/// Search radius around ideal trim boundaries to snap to the quietest second.
const SMART_TRIM_RADIUS_MS: u64 = 5_000;
/// Maximum rolling RMS history kept for smart trimming (2.5 minutes at 1 Hz).
const RMS_HISTORY_CAP: usize = 150;
/// Maximum per-user meters tracked simultaneously.
const MAX_USER_METERS: usize = 64;

/// What kind of audio highlight triggered an auto clip.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SignalKind {
    Shouting,
    Laughter,
}

impl SignalKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Shouting => "shouting",
            Self::Laughter => "laughter",
        }
    }

    pub const fn badge_label(self) -> &'static str {
        match self {
            Self::Shouting => "Shouting",
            Self::Laughter => "LOL",
        }
    }
}

/// A single detected audio event recorded on the clip timeline.
#[derive(Clone, Debug, PartialEq)]
pub struct DetectedAudioEvent {
    pub kind: SignalKind,
    pub timestamp_ms: u64,
    pub user_id: Option<u64>,
    pub confidence: f32,
}

/// A ready-to-save auto-clip trigger returned once its post-trigger delay has elapsed.
#[derive(Clone, Debug, PartialEq)]
pub struct AutoClipTrigger {
    pub kind: SignalKind,
    pub user_id: Option<u64>,
    pub trigger_ms: u64,
    pub due_ms: u64,
    pub trim_start_ms: u64,
    pub trim_end_ms: u64,
    pub confidence: f32,
    pub events: Vec<DetectedAudioEvent>,
}

impl AutoClipTrigger {
    /// Serializes detected events into official v6 `audioEvents` entries relative to `clip_start_ms`.
    pub fn audio_events_json(&self, clip_start_ms: u64, clip_length_ms: u64) -> Vec<Value> {
        let mut out = Vec::with_capacity(self.events.len().max(1));
        for event in &self.events {
            let rel_ms = event.timestamp_ms.saturating_sub(clip_start_ms);
            if clip_length_ms > 0 && rel_ms > clip_length_ms {
                continue;
            }
            out.push(serde_json::json!({
                "type": event.kind.as_str(),
                "timestamp": event.timestamp_ms,
                "offsetMs": rel_ms,
                "confidence": (event.confidence * 100.0).round() / 100.0,
                "userId": event.user_id.filter(|&id| id > 0).map(|id| id.to_string()),
            }));
        }
        if out.is_empty() {
            let rel_ms = self.trigger_ms.saturating_sub(clip_start_ms).min(clip_length_ms);
            out.push(serde_json::json!({
                "type": self.kind.as_str(),
                "timestamp": self.trigger_ms,
                "offsetMs": rel_ms,
                "confidence": (self.confidence * 100.0).round() / 100.0,
                "userId": self.user_id.filter(|&id| id > 0).map(|id| id.to_string()),
            }));
        }
        out
    }

    /// Official v6 `decision` JSON object for this auto clip.
    pub fn decision_json(&self, clip_end_ms: u64) -> Value {
        serde_json::json!({
            "signal": {
                "type": self.kind.as_str(),
                "userId": self.user_id.filter(|&id| id > 0).map(|id| id.to_string()),
                "confidence": (self.confidence * 100.0).round() / 100.0,
            },
            "timestamp": clip_end_ms,
        })
    }
}

#[derive(Clone, Debug)]
struct UserMeter {
    bucket_sec: u64,
    sum_sq: f64,
    samples: u64,
    // 100 ms sub-window burst tracker for laughter / rhythmic excitement.
    sub_bucket: u64,
    sub_sum_sq: f64,
    sub_samples: u64,
    burst_highs: u8,
    burst_lows: u8,
    last_sub_high: bool,
    // Adaptive baseline & streak counters.
    baseline_rms: f32,
    shout_streak: u8,
    laugh_streak: u8,
    elevated_sec: u64,
    last_rms: f32,
    last_seen_ms: u64,
}

impl UserMeter {
    fn new(now_ms: u64) -> Self {
        Self {
            bucket_sec: now_ms / 1_000,
            sum_sq: 0.0,
            samples: 0,
            sub_bucket: now_ms / 100,
            sub_sum_sq: 0.0,
            sub_samples: 0,
            burst_highs: 0,
            burst_lows: 0,
            last_sub_high: false,
            baseline_rms: 0.025,
            shout_streak: 0,
            laugh_streak: 0,
            elevated_sec: 0,
            last_rms: 0.0,
            last_seen_ms: now_ms,
        }
    }

    /// Feeds mono 48 kHz samples and returns `Some((sec_ms, rms, shout, laugh, elevated))`
    /// whenever a 1-second bucket finishes.
    fn push(&mut self, samples: &[f32], now_ms: u64) -> Option<(u64, f32, bool, bool, bool)> {
        self.last_seen_ms = now_ms;
        let sec = now_ms / 1_000;
        let sub = now_ms / 100;

        let mut finished = None;
        if sec != self.bucket_sec && self.samples > 0 {
            finished = Some(self.finish_second());
            self.bucket_sec = sec;
            self.sub_bucket = sub;
        } else if sec != self.bucket_sec {
            self.bucket_sec = sec;
            self.sub_bucket = sub;
        }

        if sub != self.sub_bucket && self.sub_samples > 0 {
            self.finish_sub_window();
            self.sub_bucket = sub;
        }

        let mut energy = 0.0f64;
        for &s in samples {
            let v = f64::from(s);
            energy += v * v;
        }
        self.sum_sq += energy;
        self.samples += samples.len() as u64;
        self.sub_sum_sq += energy;
        self.sub_samples += samples.len() as u64;
        finished
    }

    fn finish_sub_window(&mut self) {
        let sub_rms = (self.sub_sum_sq / self.sub_samples.max(1) as f64).sqrt() as f32;
        let high_thresh = (self.baseline_rms * 2.1).max(0.065);
        let low_thresh = (self.baseline_rms * 1.15).max(0.025);
        if sub_rms >= high_thresh {
            if !self.last_sub_high {
                self.burst_highs = self.burst_highs.saturating_add(1);
                self.last_sub_high = true;
            }
        } else if sub_rms <= low_thresh && self.last_sub_high {
            self.burst_lows = self.burst_lows.saturating_add(1);
            self.last_sub_high = false;
        }
        self.sub_sum_sq = 0.0;
        self.sub_samples = 0;
    }

    fn finish_second(&mut self) -> (u64, f32, bool, bool, bool) {
        if self.sub_samples > 0 {
            self.finish_sub_window();
        }
        let rms = (self.sum_sq / self.samples.max(1) as f64).sqrt() as f32;
        self.last_rms = rms;
        let sec_ms = self.bucket_sec.saturating_mul(1_000) + 500;

        let shout_thresh = (self.baseline_rms * 3.2).max(0.13);
        let laugh_thresh = (self.baseline_rms * 2.1).max(0.07);
        let elevated_thresh = (self.baseline_rms * 2.0).max(0.055);

        let is_loud_shout = rms >= shout_thresh;
        let is_burst_laugh = rms >= laugh_thresh && self.burst_highs >= 2 && self.burst_lows >= 1;
        let is_elevated = rms >= elevated_thresh;

        if is_loud_shout {
            self.shout_streak = self.shout_streak.saturating_add(1);
        } else {
            self.shout_streak = 0;
        }

        if is_burst_laugh {
            self.laugh_streak = self.laugh_streak.saturating_add(1);
        } else {
            self.laugh_streak = 0;
        }

        if is_elevated {
            self.elevated_sec = self.bucket_sec;
        }

        // Adapt baseline slowly on ordinary speech so loud moments remain distinct.
        if rms > 0.008 && !is_loud_shout {
            self.baseline_rms = (self.baseline_rms * 0.92 + rms * 0.08).clamp(0.015, 0.08);
        }

        let shout = self.shout_streak >= 2 || rms >= (self.baseline_rms * 5.0).max(0.28);
        let laugh = self.laugh_streak >= 2;

        self.sum_sq = 0.0;
        self.samples = 0;
        self.burst_highs = 0;
        self.burst_lows = 0;
        self.last_sub_high = false;

        (sec_ms, rms, shout, laugh, is_elevated)
    }
}

#[derive(Clone, Debug)]
struct PendingAutoClip {
    kind: SignalKind,
    user_id: Option<u64>,
    trigger_ms: u64,
    due_ms: u64,
    confidence: f32,
    events: Vec<DetectedAudioEvent>,
}

/// Stateful real-time detector owned by [`crate::Recorder`].
#[derive(Default)]
pub struct AutoClipDetector {
    enabled: bool,
    users: BTreeMap<u64, UserMeter>,
    app_bucket_sec: u64,
    app_sum_sq: f64,
    app_samples: u64,
    app_baseline: f32,
    app_peak_sec: u64,
    group_streak: u8,
    last_group_sec: u64,
    rms_history: VecDeque<(u64, f32)>,
    pending: Option<PendingAutoClip>,
    last_saved_ms: u64,
}

impl AutoClipDetector {
    pub fn set_enabled(&mut self, enabled: bool) {
        if self.enabled != enabled {
            self.enabled = enabled;
            if !enabled {
                self.reset();
            }
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    pub fn reset(&mut self) {
        self.users.clear();
        self.app_bucket_sec = 0;
        self.app_sum_sq = 0.0;
        self.app_samples = 0;
        self.app_baseline = 0.03;
        self.app_peak_sec = 0;
        self.group_streak = 0;
        self.last_group_sec = 0;
        self.rms_history.clear();
        self.pending = None;
    }

    /// Feeds stereo application/game audio to assist voice-reaction triggers and smart-trim RMS history.
    pub fn on_application_samples(&mut self, samples: &[f32], now_ms: u64) {
        if !self.enabled || samples.is_empty() {
            return;
        }
        let sec = now_ms / 1_000;
        if sec != self.app_bucket_sec && self.app_samples > 0 {
            let rms = (self.app_sum_sq / self.app_samples as f64).sqrt() as f32;
            let baseline = self.app_baseline.max(0.02);
            if rms >= (baseline * 2.8).max(0.16) {
                self.app_peak_sec = self.app_bucket_sec;
            }
            if rms > 0.005 {
                self.app_baseline = (baseline * 0.94 + rms * 0.06).clamp(0.02, 0.12);
            }
            self.record_rms(self.app_bucket_sec.saturating_mul(1_000) + 500, rms * 0.5);
            self.app_sum_sq = 0.0;
            self.app_samples = 0;
            self.app_bucket_sec = sec;
        } else if sec != self.app_bucket_sec {
            self.app_bucket_sec = sec;
        }
        // Stride by 2 to keep CPU cost negligible on stereo game audio.
        let mut energy = 0.0f64;
        let mut count = 0u64;
        for s in samples.iter().step_by(2) {
            let v = f64::from(*s);
            energy += v * v;
            count += 1;
        }
        self.app_sum_sq += energy;
        self.app_samples += count;
    }

    /// Feeds mono 48 kHz voice audio for `user_id` (`0` for legacy single voice track).
    pub fn on_voice_samples(&mut self, user_id: u64, samples: &[f32], now_ms: u64) {
        if !self.enabled || samples.is_empty() {
            return;
        }
        if self.users.len() >= MAX_USER_METERS && !self.users.contains_key(&user_id) {
            // Evict the stalest inactive speaker meter.
            if let Some(stale) = self
                .users
                .iter()
                .min_by_key(|(_, meter)| meter.last_seen_ms)
                .map(|(&id, _)| id)
            {
                self.users.remove(&stale);
            }
        }
        let finished = self
            .users
            .entry(user_id)
            .or_insert_with(|| UserMeter::new(now_ms))
            .push(samples, now_ms);

        let Some((sec_ms, rms, shout, laugh, elevated)) = finished else {
            return;
        };
        let finished_sec = sec_ms / 1_000;
        self.record_rms(sec_ms, rms);

        // Check multi-speaker group excitement/laughter when >= 2 users are elevated in the same second.
        let mut group_trigger = false;
        if elevated && finished_sec != self.last_group_sec {
            let active_elevated = self
                .users
                .values()
                .filter(|m| m.elevated_sec.abs_diff(finished_sec) <= 1)
                .count();
            if active_elevated >= 2 {
                self.group_streak = self.group_streak.saturating_add(1);
                self.last_group_sec = finished_sec;
                if self.group_streak >= 2 {
                    group_trigger = true;
                }
            } else {
                self.group_streak = 0;
            }
        }

        // Single-second game audio peak + loud voice reaction counts as a shout boost.
        let game_boosted_shout = elevated
            && rms >= 0.11
            && self.app_peak_sec > 0
            && self.app_peak_sec.abs_diff(finished_sec) <= 1;

        let detected = if shout || game_boosted_shout {
            let confidence = (rms / 0.25).clamp(0.55, 1.0);
            Some((SignalKind::Shouting, confidence))
        } else if group_trigger || laugh {
            let confidence = if group_trigger {
                0.88
            } else {
                (rms / 0.20).clamp(0.55, 0.95)
            };
            Some((SignalKind::Laughter, confidence))
        } else {
            None
        };

        if let Some((kind, confidence)) = detected {
            let event = DetectedAudioEvent {
                kind,
                timestamp_ms: sec_ms,
                user_id: (user_id > 0).then_some(user_id),
                confidence,
            };
            self.on_detected(event, now_ms);
        }
    }

    fn on_detected(&mut self, event: DetectedAudioEvent, now_ms: u64) {
        if let Some(pending) = self.pending.as_mut() {
            if pending.events.len() < 8
                && pending
                    .events
                    .last()
                    .is_none_or(|prev| event.timestamp_ms.saturating_sub(prev.timestamp_ms) >= 1_500)
            {
                pending.events.push(event.clone());
            }
            if event.confidence > pending.confidence {
                pending.confidence = event.confidence;
                pending.kind = event.kind;
                pending.user_id = event.user_id;
            }
            return;
        }
        if self.last_saved_ms > 0 && now_ms.saturating_sub(self.last_saved_ms) < COOLDOWN_MS {
            return;
        }
        self.pending = Some(PendingAutoClip {
            kind: event.kind,
            user_id: event.user_id,
            trigger_ms: event.timestamp_ms,
            due_ms: now_ms.saturating_add(POST_TRIGGER_DELAY_MS),
            confidence: event.confidence,
            events: vec![event],
        });
    }

    fn record_rms(&mut self, sec_ms: u64, rms: f32) {
        if let Some(last) = self.rms_history.back_mut()
            && last.0 / 1_000 == sec_ms / 1_000
        {
            last.1 = last.1.max(rms);
            return;
        }
        self.rms_history.push_back((sec_ms, rms));
        while self.rms_history.len() > RMS_HISTORY_CAP {
            self.rms_history.pop_front();
        }
    }

    /// Returns a due auto-clip trigger once its 10-second post-trigger window completes.
    pub fn take_due(&mut self, now_ms: u64) -> Option<AutoClipTrigger> {
        if !self.enabled {
            return None;
        }
        let due = self.pending.as_ref()?.due_ms;
        if now_ms < due {
            return None;
        }
        let pending = self.pending.take()?;
        self.last_saved_ms = now_ms;
        let ideal_end = pending.due_ms;
        let ideal_start = ideal_end.saturating_sub(DEFAULT_TRIM_MS);
        let trim_start_ms = self.quietest_near(ideal_start, SMART_TRIM_RADIUS_MS);
        let trim_end_ms = self
            .quietest_near(ideal_end, SMART_TRIM_RADIUS_MS)
            .max(trim_start_ms.saturating_add(5_000));
        Some(AutoClipTrigger {
            kind: pending.kind,
            user_id: pending.user_id,
            trigger_ms: pending.trigger_ms,
            due_ms: pending.due_ms,
            trim_start_ms,
            trim_end_ms,
            confidence: pending.confidence,
            events: pending.events,
        })
    }

    fn quietest_near(&self, target_ms: u64, radius_ms: u64) -> u64 {
        let min_ms = target_ms.saturating_sub(radius_ms);
        let max_ms = target_ms.saturating_add(radius_ms);
        self.rms_history
            .iter()
            .filter(|(t, _)| *t >= min_ms && *t <= max_ms)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map_or(target_ms, |(t, _)| *t)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn push_tone(detector: &mut AutoClipDetector, user: u64, start_ms: u64, secs: u64, amp: f32) {
        let chunk = vec![amp; 960]; // 20 ms at 48 kHz
        for step in 0..(secs * 50) {
            detector.on_voice_samples(user, &chunk, start_ms + step * 20);
        }
    }

    #[test]
    fn quiet_speech_does_not_trigger() {
        let mut detector = AutoClipDetector::default();
        detector.set_enabled(true);
        push_tone(&mut detector, 42, 10_000, 10, 0.03);
        assert!(detector.take_due(35_000).is_none());
    }

    #[test]
    fn sustained_shouting_schedules_and_fires_after_post_delay() {
        let mut detector = AutoClipDetector::default();
        detector.set_enabled(true);
        // Normal baseline speech for 5s, then 3s of shouting.
        push_tone(&mut detector, 42, 10_000, 5, 0.03);
        push_tone(&mut detector, 42, 15_000, 4, 0.22);
        // Not due yet immediately after the shout.
        assert!(detector.take_due(19_000).is_none());
        // Due after 10s post-trigger delay.
        let trigger = detector.take_due(30_000).expect("shout must trigger");
        assert_eq!(trigger.kind, SignalKind::Shouting);
        assert_eq!(trigger.user_id, Some(42));
        assert!(!trigger.events.is_empty());
    }

    #[test]
    fn group_excitement_triggers_laughter_and_respects_cooldown() {
        let mut detector = AutoClipDetector::default();
        detector.set_enabled(true);
        let quiet = vec![0.025; 960];
        let hype = vec![0.095; 960];
        for step in 0..200u64 {
            let t = 5_000 + step * 20;
            detector.on_voice_samples(1, &quiet, t);
            detector.on_voice_samples(2, &quiet, t);
        }
        for step in 0..160u64 {
            let t = 9_000 + step * 20;
            detector.on_voice_samples(1, &hype, t);
            detector.on_voice_samples(2, &hype, t);
        }
        let first = detector.take_due(25_000).expect("group hype must trigger");
        assert_eq!(first.kind, SignalKind::Laughter);

        // Immediate second hype burst within cooldown must not schedule another clip.
        for step in 0..160u64 {
            let t = 26_000 + step * 20;
            detector.on_voice_samples(1, &hype, t);
            detector.on_voice_samples(2, &hype, t);
        }
        assert!(detector.take_due(45_000).is_none());
    }

    #[test]
    fn smart_trim_snaps_to_quietest_second() {
        let mut detector = AutoClipDetector::default();
        detector.set_enabled(true);
        detector.record_rms(18_500, 0.20);
        detector.record_rms(19_500, 0.15);
        detector.record_rms(20_500, 0.01);
        detector.record_rms(21_500, 0.18);
        assert_eq!(detector.quietest_near(20_000, 5_000), 20_500);
    }
}
