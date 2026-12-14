//! SidebarChat (`Equicord/src/equicordplugins/sidebarChat`):
//! persists active/previous sidebar chat channels, panel width, and optional popout channel IDs.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

pub(crate) const DEFAULT_WIDTH: f32 = 340.0;
pub(crate) const MIN_WIDTH: f32 = 240.0;
pub(crate) const MAX_WIDTH: f32 = 620.0;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct SidebarChatState {
    #[serde(default)]
    pub guild_id: Option<u64>,
    #[serde(default)]
    pub channel_id: Option<u64>,
    #[serde(default = "default_width")]
    pub width: f32,
    #[serde(default)]
    pub previous_guild_id: Option<u64>,
    #[serde(default)]
    pub previous_channel_id: Option<u64>,
    #[serde(default)]
    pub popout_channel_ids: Vec<u64>,
}

fn default_width() -> f32 {
    DEFAULT_WIDTH
}

impl Default for SidebarChatState {
    fn default() -> Self {
        Self {
            guild_id: None,
            channel_id: None,
            width: DEFAULT_WIDTH,
            previous_guild_id: None,
            previous_channel_id: None,
            popout_channel_ids: Vec::new(),
        }
    }
}

#[derive(Default)]
struct Store {
    loaded: bool,
    state: SidebarChatState,
}

static STORE: OnceLock<Mutex<Store>> = OnceLock::new();

fn store() -> &'static Mutex<Store> {
    STORE.get_or_init(|| Mutex::new(Store::default()))
}

fn storage_path() -> Option<PathBuf> {
    crate::storage::data_dir().map(|dir| dir.join("sidebar_chat.json"))
}

fn ensure_loaded(guard: &mut Store) {
    if guard.loaded {
        return;
    }
    guard.loaded = true;
    if let Some(path) = storage_path()
        && let Ok(raw) = std::fs::read_to_string(path)
        && let Ok(state) = serde_json::from_str::<SidebarChatState>(&raw)
    {
        guard.state = state;
    }
}

fn persist(state: &SidebarChatState, persist_sidebar: bool, persist_popouts: bool) {
    let Some(path) = storage_path() else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let to_write = SidebarChatState {
        guild_id: persist_sidebar.then_some(state.guild_id).flatten(),
        channel_id: persist_sidebar.then_some(state.channel_id).flatten(),
        width: clamp_width(state.width),
        previous_guild_id: persist_sidebar.then_some(state.previous_guild_id).flatten(),
        previous_channel_id: persist_sidebar
            .then_some(state.previous_channel_id)
            .flatten(),
        popout_channel_ids: if persist_popouts {
            state.popout_channel_ids.clone()
        } else {
            Vec::new()
        },
    };
    if let Ok(json) = serde_json::to_string_pretty(&to_write) {
        let _ = std::fs::write(path, json);
    }
}

pub(crate) fn clamp_width(width: f32) -> f32 {
    if !width.is_finite() {
        return DEFAULT_WIDTH;
    }
    width.clamp(MIN_WIDTH, MAX_WIDTH)
}

pub(crate) fn current_channel(persist_sidebar: bool) -> Option<(Option<u64>, u64)> {
    let Ok(mut guard) = store().lock() else {
        return None;
    };
    ensure_loaded(&mut guard);
    let ch = guard.state.channel_id?;
    if !persist_sidebar && !guard.loaded {
        return None;
    }
    Some((guard.state.guild_id, ch))
}

pub(crate) fn current_width() -> f32 {
    let Ok(mut guard) = store().lock() else {
        return DEFAULT_WIDTH;
    };
    ensure_loaded(&mut guard);
    clamp_width(guard.state.width)
}

pub(crate) fn open_channel(
    guild_id: Option<u64>,
    channel_id: u64,
    persist_sidebar: bool,
    persist_popouts: bool,
) {
    let Ok(mut guard) = store().lock() else {
        return;
    };
    ensure_loaded(&mut guard);
    if guard.state.channel_id != Some(channel_id) {
        guard.state.previous_guild_id = guard.state.guild_id;
        guard.state.previous_channel_id = guard.state.channel_id;
    }
    guard.state.guild_id = guild_id;
    guard.state.channel_id = Some(channel_id);
    persist(&guard.state, persist_sidebar, persist_popouts);
}

pub(crate) fn close_sidebar(persist_sidebar: bool, persist_popouts: bool) {
    let Ok(mut guard) = store().lock() else {
        return;
    };
    ensure_loaded(&mut guard);
    if guard.state.channel_id.is_some() {
        guard.state.previous_guild_id = guard.state.guild_id;
        guard.state.previous_channel_id = guard.state.channel_id;
    }
    guard.state.guild_id = None;
    guard.state.channel_id = None;
    persist(&guard.state, persist_sidebar, persist_popouts);
}

pub(crate) fn open_previous(
    persist_sidebar: bool,
    persist_popouts: bool,
) -> Option<(Option<u64>, u64)> {
    let Ok(mut guard) = store().lock() else {
        return None;
    };
    ensure_loaded(&mut guard);
    let prev_ch = guard.state.previous_channel_id?;
    let prev_g = guard.state.previous_guild_id;
    guard.state.previous_channel_id = guard.state.channel_id;
    guard.state.previous_guild_id = guard.state.guild_id;
    guard.state.channel_id = Some(prev_ch);
    guard.state.guild_id = prev_g;
    persist(&guard.state, persist_sidebar, persist_popouts);
    Some((prev_g, prev_ch))
}

pub(crate) fn set_width(width: f32, persist_sidebar: bool, persist_popouts: bool) {
    let Ok(mut guard) = store().lock() else {
        return;
    };
    ensure_loaded(&mut guard);
    guard.state.width = clamp_width(width);
    persist(&guard.state, persist_sidebar, persist_popouts);
}

pub(crate) fn set_popout_channel(
    channel_id: u64,
    open: bool,
    persist_sidebar: bool,
    persist_popouts: bool,
) {
    let Ok(mut guard) = store().lock() else {
        return;
    };
    ensure_loaded(&mut guard);
    if open {
        if !guard.state.popout_channel_ids.contains(&channel_id) {
            guard.state.popout_channel_ids.push(channel_id);
        }
    } else {
        guard
            .state
            .popout_channel_ids
            .retain(|&id| id != channel_id);
    }
    persist(&guard.state, persist_sidebar, persist_popouts);
}

pub(crate) fn persisted_popouts() -> Vec<u64> {
    let Ok(mut guard) = store().lock() else {
        return Vec::new();
    };
    ensure_loaded(&mut guard);
    guard.state.popout_channel_ids.clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamp_width_handles_extremes_and_non_finite_values() {
        assert_eq!(clamp_width(100.0), MIN_WIDTH);
        assert_eq!(clamp_width(999.0), MAX_WIDTH);
        assert_eq!(clamp_width(f32::NAN), DEFAULT_WIDTH);
        assert_eq!(clamp_width(380.0), 380.0);
    }
}
