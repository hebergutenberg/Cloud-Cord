//! MessageFetchTimer (`src/equicordplugins/messageFetchTimer`, GPL-3.0-or-later):
//! measures channel message fetch latency and shows a compact indicator in the composer bar.

use super::super::Root;
use super::super::tooltip::{Body, Side, Tip};
use crate::plugins::State;
use crate::plugins::url_highlighter::parse_hex_color;
use dc_state::Id;
use gpui::{
    AnyElement, Context, FontWeight, Hsla, InteractiveElement, IntoElement, ParentElement, Styled,
    div, px, svg,
};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

const ID: &str = "MessageFetchTimer";

#[derive(Clone, Debug)]
struct TimingEntry {
    duration_ms: f64,
    recorded_at: Instant,
}

#[derive(Default)]
struct TimerState {
    pending: Option<(Id, Instant)>,
    timings: HashMap<Id, TimingEntry>,
}

static STATE: OnceLock<Mutex<TimerState>> = OnceLock::new();

fn state_lock() -> &'static Mutex<TimerState> {
    STATE.get_or_init(|| Mutex::new(TimerState::default()))
}

#[derive(Clone, Debug, PartialEq)]
pub(in crate::ui) struct Settings {
    pub show_icon: bool,
    pub show_ms: bool,
    pub icon_color: Hsla,
}

pub(super) fn read_in(state: &State) -> Option<Settings> {
    if !state.is_on(ID) {
        return None;
    }
    let show_icon = state.value(ID, "showIcon") != Value::Bool(false);
    let show_ms = state.value(ID, "showMs") != Value::Bool(false);
    let raw_color = match state.value(ID, "iconColor") {
        Value::String(s) => s,
        _ => "#00d166".to_owned(),
    };
    Some(Settings {
        show_icon,
        show_ms,
        icon_color: parse_hex_color(&raw_color),
    })
}

pub(in crate::ui) fn settings() -> Option<Settings> {
    if crate::plugins::bypassed() {
        return None;
    }
    crate::plugins::with(read_in)
}

pub(in crate::ui) fn begin_fetch(channel: Id) {
    if settings().is_none() {
        return;
    }
    if let Ok(mut guard) = state_lock().lock() {
        if guard.pending.is_some_and(|(ch, _)| ch == channel) {
            return;
        }
        guard.pending = Some((channel, Instant::now()));
    }
}

pub(in crate::ui) fn finish_fetch(channel: Id) {
    if settings().is_none() {
        return;
    }
    if let Ok(mut guard) = state_lock().lock() {
        let Some((pending_ch, started)) = guard.pending else {
            return;
        };
        if pending_ch != channel || guard.timings.contains_key(&channel) {
            return;
        }
        let duration_ms = started.elapsed().as_secs_f64() * 1000.0;
        guard.timings.insert(
            channel,
            TimingEntry {
                duration_ms,
                recorded_at: Instant::now(),
            },
        );
        guard.pending = None;
    }
}

pub(in crate::ui) fn format_time_ago(elapsed: Duration) -> String {
    let seconds = elapsed.as_secs();
    let minutes = seconds / 60;
    let hours = minutes / 60;
    let days = hours / 24;
    if days > 0 {
        format!("{days} day{} ago", if days > 1 { "s" } else { "" })
    } else if hours > 0 {
        format!("{hours} hour{} ago", if hours > 1 { "s" } else { "" })
    } else if minutes > 0 {
        format!("{minutes} minute{} ago", if minutes > 1 { "s" } else { "" })
    } else {
        "just now".to_owned()
    }
}

pub(in crate::ui) fn indicator_for(channel: Id) -> Option<(String, String, Hsla)> {
    let cfg = settings()?;
    if !cfg.show_icon {
        return None;
    }
    let guard = state_lock().lock().ok()?;
    let entry = guard.timings.get(&channel)?;
    let ms = entry.duration_ms.round() as u64;
    let secs = (entry.duration_ms / 1000.0).round() as u64;
    if !cfg.show_ms && secs == 0 {
        return None;
    }
    let display = if cfg.show_ms {
        format!("{ms}ms")
    } else {
        format!("{secs}s")
    };
    let tooltip = format!(
        "Messages loaded in {ms}ms ({})",
        format_time_ago(entry.recorded_at.elapsed())
    );
    Some((display, tooltip, cfg.icon_color))
}

impl Root {
    /// Compact composer latency indicator for MessageFetchTimer when enabled.
    pub(in crate::ui) fn message_fetch_timer_badge(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (display, tip, icon_color) = self.channel.and_then(indicator_for)?;
        let badge = div()
            .id("message-fetch-timer-badge")
            .h(px(28.))
            .px(px(6.))
            .rounded(px(6.))
            .flex_none()
            .flex()
            .items_center()
            .gap(px(4.))
            .child(
                svg()
                    .path("icons/plugin_timer.svg")
                    .size(px(14.))
                    .flex_none()
                    .text_color(icon_color),
            )
            .child(
                div()
                    .text_size(px(11.))
                    .line_height(px(14.))
                    .font_weight(FontWeight(500.))
                    .text_color(icon_color)
                    .child(display),
            );
        Some(
            self.with_tip(
                "message-fetch-timer-tip",
                Tip::body(Body::Text(tip.into()), Side::Top),
                badge,
                cx,
            )
            .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn off_state_and_timing_formatting_follow_settings() {
        let mut state = State::default();
        assert_eq!(read_in(&state), None);
        state.set_enabled(ID, true);
        let cfg = read_in(&state).unwrap();
        assert!(cfg.show_icon);
        assert!(cfg.show_ms);

        state.set_value(ID, "showMs", &json!(false));
        state.set_value(ID, "iconColor", &json!("#ff0000"));
        let updated = read_in(&state).unwrap();
        assert!(!updated.show_ms);
        assert_eq!(updated.icon_color, parse_hex_color("#ff0000"));

        assert_eq!(format_time_ago(Duration::from_secs(10)), "just now");
        assert_eq!(format_time_ago(Duration::from_secs(120)), "2 minutes ago");
    }
}
