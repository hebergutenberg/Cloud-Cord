//! StartupTimings (`src/plugins/startupTimings/index.tsx`, GPL-3.0-or-later):
//! formats captured startup trace stages with cumulative time and per-stage deltas.

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TimingRow {
    pub stage: String,
    pub label: String,
    pub since_start_ms: u64,
    pub delta_ms: u64,
}

pub(crate) fn stage_label(stage: &str) -> String {
    match stage {
        "process_start" => "Process Start".to_owned(),
        "window_created" | "window" => "Window Created".to_owned(),
        "first_frame" | "frame" => "First Frame Painted".to_owned(),
        "cache_read" | "start_cache" => "Start Cache Read".to_owned(),
        "gateway_hello" | "hello" => "Gateway Hello".to_owned(),
        "gateway_ready" | "ready" => "Gateway Ready".to_owned(),
        "messages" | "channel_messages" => "Initial Channel Messages".to_owned(),
        "images" => "Initial Images".to_owned(),
        other => other.replace('_', " "),
    }
}

pub(crate) fn build_rows(stages: &[(&'static str, u64)]) -> Vec<TimingRow> {
    let mut prev = 0u64;
    stages
        .iter()
        .map(|&(stage, ms)| {
            let delta_ms = ms.saturating_sub(prev);
            prev = prev.max(ms);
            TimingRow {
                stage: stage.to_owned(),
                label: stage_label(stage),
                since_start_ms: ms,
                delta_ms,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_cumulative_and_delta_timings() {
        let rows = build_rows(&[("window", 120), ("ready", 580), ("first_frame", 640)]);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].delta_ms, 120);
        assert_eq!(rows[1].delta_ms, 460);
        assert_eq!(rows[2].since_start_ms, 640);
        assert_eq!(rows[2].label, "First Frame Painted");
    }
}
