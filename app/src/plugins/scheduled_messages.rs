//! ScheduledMessages persistent queue, rate limiter, and delay/time parser
//! (Equicord `src/equicordplugins/scheduledMessages`, GPL-3.0-or-later).

use chrono::{Local, NaiveDateTime, NaiveTime, TimeZone};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::sync::{LazyLock, Mutex};

const STORE_KEY: &str = "plugin-scheduled-messages";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScheduledMessage {
    pub id: String,
    pub channel_id: u64,
    pub content: String,
    pub scheduled_time_ms: i64,
    pub created_at_ms: i64,
}

#[derive(Default)]
struct SchedulerState {
    queue: Vec<ScheduledMessage>,
    recent_sends: HashMap<u64, VecDeque<i64>>,
    counter: u64,
}

fn state() -> &'static Mutex<SchedulerState> {
    static STATE: LazyLock<Mutex<SchedulerState>> = LazyLock::new(|| {
        let queue = crate::storage::get(STORE_KEY)
            .and_then(|value| serde_json::from_value::<Vec<ScheduledMessage>>(value).ok())
            .unwrap_or_default();
        Mutex::new(SchedulerState {
            queue,
            recent_sends: HashMap::new(),
            counter: 0,
        })
    });
    &STATE
}

fn persist(queue: &[ScheduledMessage]) {
    let value = serde_json::to_value(queue).unwrap_or(serde_json::Value::Array(Vec::new()));
    crate::storage::set(STORE_KEY, value);
}

pub fn list_all() -> Vec<ScheduledMessage> {
    state()
        .lock()
        .map(|s| {
            let mut copy = s.queue.clone();
            copy.sort_by_key(|m| m.scheduled_time_ms);
            copy
        })
        .unwrap_or_default()
}

pub fn list_for_channel(channel_id: u64) -> Vec<ScheduledMessage> {
    list_all()
        .into_iter()
        .filter(|m| m.channel_id == channel_id)
        .collect()
}

pub fn schedule(channel_id: u64, content: String, scheduled_time_ms: i64, now_ms: i64) -> String {
    let Ok(mut guard) = state().lock() else {
        return String::new();
    };
    guard.counter = guard.counter.wrapping_add(1);
    let id = format!("sched-{now_ms}-{}", guard.counter);
    guard.queue.push(ScheduledMessage {
        id: id.clone(),
        channel_id,
        content,
        scheduled_time_ms,
        created_at_ms: now_ms,
    });
    guard.queue.sort_by_key(|m| m.scheduled_time_ms);
    persist(&guard.queue);
    id
}

pub fn cancel(id: &str) -> Option<ScheduledMessage> {
    let Ok(mut guard) = state().lock() else {
        return None;
    };
    let pos = guard.queue.iter().position(|m| m.id == id)?;
    let removed = guard.queue.remove(pos);
    persist(&guard.queue);
    Some(removed)
}

/// Pops due scheduled messages respecting per-channel `max_per_minute`.
pub fn take_due(now_ms: i64, max_per_minute: u64) -> Vec<ScheduledMessage> {
    let limit = max_per_minute.max(1) as usize;
    let Ok(mut guard) = state().lock() else {
        return Vec::new();
    };
    take_due_in(&mut guard, now_ms, limit)
}

fn take_due_in(
    guard: &mut SchedulerState,
    now_ms: i64,
    max_per_minute: usize,
) -> Vec<ScheduledMessage> {
    let window_start = now_ms - 60_000;
    let mut ready = Vec::new();
    let mut kept = Vec::with_capacity(guard.queue.len());
    for item in guard.queue.drain(..) {
        if item.scheduled_time_ms > now_ms {
            kept.push(item);
            continue;
        }
        let history = guard.recent_sends.entry(item.channel_id).or_default();
        while history.front().is_some_and(|t| *t < window_start) {
            history.pop_front();
        }
        if history.len() < max_per_minute {
            history.push_back(now_ms);
            ready.push(item);
        } else {
            kept.push(item);
        }
    }
    guard.queue = kept;
    if !ready.is_empty() {
        persist(&guard.queue);
    }
    ready
}

/// Parses relative delays (`5m`, `+15m`, `2h`, `30s`, `1d`) or `HH:MM` / `YYYY-MM-DD HH:MM` into epoch ms.
pub fn parse_schedule_input(input: &str, now_ms: i64) -> Option<i64> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return None;
    }
    let rel = trimmed.strip_prefix('+').unwrap_or(trimmed).trim();
    let lower = rel.to_ascii_lowercase();
    if let Some((num_part, mult)) = lower
        .strip_suffix('s')
        .map(|n| (n, 1_000i64))
        .or_else(|| lower.strip_suffix('m').map(|n| (n, 60_000)))
        .or_else(|| lower.strip_suffix('h').map(|n| (n, 3_600_000)))
        .or_else(|| lower.strip_suffix('d').map(|n| (n, 86_400_000)))
        && let Ok(amount) = num_part.trim().parse::<i64>()
        && amount > 0
    {
        return Some(now_ms.saturating_add(amount.saturating_mul(mult)));
    }
    if let Ok(minutes) = trimmed.parse::<i64>()
        && minutes > 0
    {
        return Some(now_ms.saturating_add(minutes.saturating_mul(60_000)));
    }
    let normalized = trimmed.replace('T', " ");
    for fmt in ["%Y-%m-%d %H:%M", "%Y-%m-%d %H:%M:%S"] {
        if let Ok(naive) = NaiveDateTime::parse_from_str(&normalized, fmt)
            && let Some(dt) = Local.from_local_datetime(&naive).earliest()
        {
            let ts = dt.timestamp_millis();
            return (ts > now_ms).then_some(ts);
        }
    }
    for fmt in ["%H:%M", "%H:%M:%S"] {
        if let Ok(time) = NaiveTime::parse_from_str(trimmed, fmt) {
            let now_local = Local.timestamp_millis_opt(now_ms).single()?;
            let mut candidate_date = now_local.date_naive();
            if time <= now_local.time() {
                candidate_date = candidate_date.succ_opt()?;
            }
            let naive = candidate_date.and_time(time);
            if let Some(dt) = Local.from_local_datetime(&naive).earliest() {
                return Some(dt.timestamp_millis());
            }
        }
    }
    None
}

pub fn format_time_label(ts_ms: i64) -> String {
    Local.timestamp_millis_opt(ts_ms).single().map_or_else(
        || ts_ms.to_string(),
        |dt| dt.format("%Y-%m-%d %H:%M").to_string(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rate_limit_caps_due_messages_per_channel() {
        let mut st = SchedulerState::default();
        let now = 1_700_000_000_000;
        for i in 0..4 {
            st.queue.push(ScheduledMessage {
                id: format!("id-{i}"),
                channel_id: 42,
                content: format!("msg {i}"),
                scheduled_time_ms: now - 1000,
                created_at_ms: now - 5000,
            });
        }
        st.queue.push(ScheduledMessage {
            id: "future".into(),
            channel_id: 42,
            content: "later".into(),
            scheduled_time_ms: now + 60_000,
            created_at_ms: now,
        });

        let batch = take_due_in(&mut st, now, 2);
        assert_eq!(batch.len(), 2);
        assert_eq!(st.queue.len(), 3);
    }

    #[test]
    fn parses_relative_delays_and_minutes() {
        let now = 1_700_000_000_000;
        assert_eq!(parse_schedule_input("+15m", now), Some(now + 900_000));
        assert_eq!(parse_schedule_input("2h", now), Some(now + 7_200_000));
        assert_eq!(parse_schedule_input("10", now), Some(now + 600_000));
        assert_eq!(parse_schedule_input("-5m", now), None);
    }
}
