//! Title (`src/equicordplugins/title`, GPL-3.0-or-later):
//! replaces the application window title prefix with a custom string.

use super::super::Root;
use crate::plugins::State;
use gpui::Window;

const ID: &str = "Title";

pub(super) fn read_title_in(state: &State) -> Option<String> {
    if !state.is_on(ID) {
        return None;
    }
    let title = state
        .value(ID, "title")
        .as_str()
        .unwrap_or("Equicord")
        .trim()
        .to_owned();
    (!title.is_empty()).then_some(title)
}

pub(crate) fn window_base_title(default_title: &str) -> String {
    if crate::plugins::bypassed() {
        return default_title.to_owned();
    }
    crate::plugins::with(read_title_in).unwrap_or_else(|| default_title.to_owned())
}

impl Root {
    pub(in crate::ui) fn sync_window_title(&mut self, window: &mut Window) {
        if self.activities.oauth_title_active {
            return;
        }
        let wanted = window_base_title("cloudcord");
        if self.plugin_window_title.as_deref() != Some(wanted.as_str()) {
            self.plugin_window_title = Some(wanted.clone());
            window.set_window_title(&wanted);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn off_state_and_custom_title_follow_title_plugin() {
        assert_eq!(read_title_in(&State::default()), None);
        let mut state = State::default();
        state.set_enabled(ID, true);
        assert_eq!(read_title_in(&state).as_deref(), Some("Equicord"));
        state.set_value(ID, "title", &json!("My Client"));
        assert_eq!(read_title_in(&state).as_deref(), Some("My Client"));
        state.set_value(ID, "title", &json!("   "));
        assert_eq!(read_title_in(&state), None);
    }
}
