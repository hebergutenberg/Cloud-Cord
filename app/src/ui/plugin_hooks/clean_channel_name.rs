//! CleanChannelName UI hook (`src/equicordplugins/cleanChannelName/index.tsx`).

use super::super::Root;
use super::super::context_menu::{Act, Entry, Row, Target};
use crate::plugins::clean_channel_name::{
    clean_name, parse_ignored_channels, toggle_ignored_channel,
};
use crate::plugins::{self, State};
use dc_state::{Channel, ChannelKind, Id};

const ID: &str = "CleanChannelName";

pub(in crate::ui) fn ignored_in(state: &State) -> Option<Vec<Id>> {
    if plugins::bypassed() || !state.is_on(ID) {
        return None;
    }
    let raw = match state.value(ID, "ignoredChannels") {
        serde_json::Value::String(s) => s,
        _ => String::new(),
    };
    Some(parse_ignored_channels(&raw))
}

pub(in crate::ui) fn display_name_in(
    state: &State,
    channel_id: Id,
    raw: &str,
    kind: ChannelKind,
    editing_channel: Option<Id>,
) -> String {
    let Some(ignored) = ignored_in(state) else {
        return raw.to_owned();
    };
    if editing_channel == Some(channel_id) || ignored.contains(&channel_id) {
        return raw.to_owned();
    }
    clean_name(raw, kind)
}

pub(in crate::ui) fn active() -> bool {
    plugins::with(|state| !plugins::bypassed() && state.is_on(ID))
}

pub(in crate::ui) fn is_ignored(channel_id: Id) -> bool {
    plugins::with(ignored_in).is_some_and(|list| list.contains(&channel_id))
}

pub(in crate::ui) fn toggle_ignored(channel_id: Id) {
    plugins::update(|state| {
        let current = match state.value(ID, "ignoredChannels") {
            serde_json::Value::String(s) => s,
            _ => String::new(),
        };
        let next = toggle_ignored_channel(&current, channel_id);
        state.set_value(ID, "ignoredChannels", &serde_json::Value::String(next));
    });
}

impl Root {
    pub(in crate::ui) fn clean_channel_display_name(&self, channel: &Channel) -> String {
        if channel.is_obfuscated() {
            return dc_intl::t("/YzI63").to_owned();
        }
        let editing = self.channel_settings.as_ref().map(|s| s.channel);
        plugins::with(|state| {
            display_name_in(state, channel.id, &channel.name, channel.kind, editing)
        })
    }

    pub(in crate::ui) fn clean_channel_name_for(
        &self,
        id: Id,
        raw: &str,
        kind: ChannelKind,
    ) -> String {
        let editing = self.channel_settings.as_ref().map(|s| s.channel);
        plugins::with(|state| display_name_in(state, id, raw, kind, editing))
    }

    pub(in crate::ui) fn with_clean_channel_name_row(
        &self,
        mut items: Vec<Entry>,
        target: Target,
    ) -> Vec<Entry> {
        if !active() {
            return items;
        }
        let channel_id = match target {
            Target::Channel(id) | Target::Thread(id) | Target::Category(id) => id,
            _ => return items,
        };
        items.push(Entry::Row(
            Row::new(Act::PluginCleanChannelNameIgnore, "Keep Original Name")
                .check(is_ignored(channel_id)),
        ));
        items
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::plugin_hooks::tests::with_on;
    use serde_json::json;

    #[test]
    fn off_state_ignored_and_editing_preserve_original_channel_name() {
        let raw = "💬│general-chat";
        assert_eq!(
            display_name_in(&State::default(), 5, raw, ChannelKind::Text, None),
            raw
        );
        let mut state = with_on(ID);
        assert_eq!(
            display_name_in(&state, 5, raw, ChannelKind::Text, None),
            "general-chat"
        );
        assert_eq!(
            display_name_in(&state, 5, raw, ChannelKind::Text, Some(5)),
            raw
        );
        state.set_value(ID, "ignoredChannels", &json!("5, 9"));
        assert_eq!(
            display_name_in(&state, 5, raw, ChannelKind::Text, None),
            raw
        );
    }
}
