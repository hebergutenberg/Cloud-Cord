//! SilentTyping (Vencord `src/plugins/silentTyping`, as Equicord carries it, GPL-3.0-or-later): your typing is not
//! sent where the plugin hides it, and others' typing indicators can be hidden. Not part of the pinned client.
//!
//! - `startTyping` sends nothing while a location is explicitly disallowed and not implicitly allowed. The effective
//!   list is `disabledLocations` with `defaultHidden` (hidden everywhere but the listed DMs, channels and servers),
//!   else `enabledLocations` (shown everywhere but the listed ones); `enabledGlobally` off shows typing everywhere.
//!   Typing is implicitly allowed in the voice channel you are connected to with `alwaysEnableInActiveVoiceChat`, and
//!   for `temporaryEnableThresholdServers` / `...DirectMessages` seconds after your own last editable message there.
//! - The chat bar button (`chatIcon`): the keyboard glyph, struck through in the danger colour while typing is
//!   hidden here; its tooltip says where the rule comes from. Left, middle and right clicks run
//!   `chatIconLeftClickAction`, `...MiddleClickAction` and `...RightClickAction`: toggle globally, toggle the channel
//!   or the server in the effective list, or open the plugin's settings.
//! - `chatContextMenu`: a Silent Typing submenu before Send Message Button in the text area's menu, with checks for
//!   Enabled, Chat Bar Indicators, Members List Indicators, DM List Indicators, Chat Icon and Default Hidden.
//! - `hideChatBoxTypingIndicators` empties the "is typing" line, `hideDmListTypingIndicators` the DM list's typing
//!   pills.
//! - `/silent-typing` toggles a location and sets the switches, and Clyde says whether anything changed.

use super::super::Root;
use super::super::context_menu::{Act, Entry, Row, SubRow};
use crate::plugins::State;
use dc_state::Id;
use gpui::Context;
use serde_json::Value;

pub(in crate::ui) const ID: &str = "SilentTyping";

/// What a click on the chat bar button does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::ui) enum Click {
    Global,
    Channel,
    Guild,
    Settings,
}

impl Click {
    fn of(value: &Value) -> Self {
        match value.as_str() {
            Some("channel") => Click::Channel,
            Some("guild") => Click::Guild,
            Some("settings") => Click::Settings,
            _ => Click::Global,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(in crate::ui) struct Settings {
    pub enabled_globally: bool,
    pub hide_chat_box: bool,
    pub hide_members_list: bool,
    pub hide_dm_list: bool,
    pub chat_icon: bool,
    pub clicks: [Click; 3],
    pub context_menu: bool,
    pub default_hidden: bool,
    pub voice_chat: bool,
    pub threshold_servers: f64,
    pub threshold_dms: f64,
    pub enabled: String,
    pub disabled: String,
}

impl Settings {
    pub(super) fn read(state: &State) -> Option<Self> {
        if !state.is_on(ID) {
            return None;
        }
        let flag = |key| state.value(ID, key) == Value::Bool(true);
        let text = |key| state.value(ID, key).as_str().unwrap_or_default().to_owned();
        Some(Self {
            enabled_globally: flag("enabledGlobally"),
            hide_chat_box: flag("hideChatBoxTypingIndicators"),
            hide_members_list: flag("hideMembersListTypingIndicators"),
            hide_dm_list: flag("hideDmListTypingIndicators"),
            chat_icon: flag("chatIcon"),
            clicks: [
                Click::of(&state.value(ID, "chatIconLeftClickAction")),
                Click::of(&state.value(ID, "chatIconMiddleClickAction")),
                Click::of(&state.value(ID, "chatIconRightClickAction")),
            ],
            context_menu: flag("chatContextMenu"),
            default_hidden: flag("defaultHidden"),
            voice_chat: flag("alwaysEnableInActiveVoiceChat"),
            threshold_servers: state
                .value(ID, "temporaryEnableThresholdServers")
                .as_f64()
                .unwrap_or(0.),
            threshold_dms: state
                .value(ID, "temporaryEnableThresholdDirectMessages")
                .as_f64()
                .unwrap_or(0.),
            enabled: text("enabledLocations"),
            disabled: text("disabledLocations"),
        })
    }

    /// `getEffectiveList`.
    pub(super) fn effective_list(&self) -> Vec<String> {
        let list = if self.default_hidden {
            &self.disabled
        } else {
            &self.enabled
        };
        list.split(',')
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .map(str::to_owned)
            .collect()
    }

    /// `isExplicitlyDisallowed`.
    pub(super) fn disallowed(&self, channel: Id, guild: Option<Id>) -> bool {
        if !self.enabled_globally {
            return false;
        }
        let list = self.effective_list();
        let listed = |id: Id| list.contains(&id.to_string());
        let any = guild.is_some_and(listed) || listed(channel);
        if self.default_hidden { !any } else { any }
    }

    /// `isImplicitlyAllowed`: 1 in the connected voice channel, 2 within the threshold after your last message, else 0.
    pub(super) fn implicitly_allowed(
        &self,
        channel: Id,
        guild: Option<Id>,
        voice: Option<Id>,
        last_own_ms: Option<i64>,
        now_ms: i64,
    ) -> u8 {
        if self.voice_chat && voice == Some(channel) {
            return 1;
        }
        let threshold = if guild.is_none() {
            self.threshold_dms
        } else {
            self.threshold_servers
        };
        if threshold == 0. {
            return 0;
        }
        match last_own_ms {
            Some(at) if (now_ms as f64) < at as f64 + threshold * 1000. => 2,
            _ => 0,
        }
    }

    /// `toggleLocation`: the id leaves the effective list or joins it; the text it is kept in.
    pub(super) fn toggled(&self, id: Id) -> (&'static str, String) {
        let mut list = self.effective_list();
        let id = id.to_string();
        match list.iter().position(|known| *known == id) {
            Some(index) => {
                list.remove(index);
            }
            None => list.push(id),
        }
        let key = if self.default_hidden {
            "disabledLocations"
        } else {
            "enabledLocations"
        };
        (key, list.join(", "))
    }
}

pub(in crate::ui) fn current() -> Option<Settings> {
    if crate::plugins::bypassed() {
        return None;
    }
    crate::plugins::with(Settings::read)
}

/// `hideChatBoxTypingIndicators`: the chat's typing line shows nobody.
pub(in crate::ui) fn silent_typing_hides_chat_bar() -> bool {
    current().is_some_and(|settings| settings.hide_chat_box)
}

/// `hideDmListTypingIndicators`: a DM row's avatar shows no typing pill.
pub(in crate::ui) fn silent_typing_hides_dm_list() -> bool {
    current().is_some_and(|settings| settings.hide_dm_list)
}

/// What the chat bar button shows: struck through, and its tooltip.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::ui) struct Button {
    pub hidden: bool,
    pub tooltip: String,
}

pub(super) fn button(settings: &Settings, channel: Id, guild: Option<Id>, implicit: u8) -> Button {
    let list = settings.effective_list();
    let disallowed = settings.disallowed(channel, guild);
    let location = if guild.is_some_and(|guild| list.contains(&guild.to_string())) {
        "Guild"
    } else if list.contains(&channel.to_string()) {
        "Channel"
    } else {
        "Global"
    };
    let tooltip = if !settings.enabled_globally {
        "Typing Visible (Global)".to_owned()
    } else if implicit == 1 {
        "Typing Always Visible In The Connected Voice Channel Chat".to_owned()
    } else if implicit == 2 {
        "Typing Temporarily Visible In This Channel Due To A Recent Message".to_owned()
    } else if disallowed {
        format!("Typing Hidden ({location})")
    } else {
        format!("Typing Visible ({location})")
    };
    Button {
        hidden: disallowed && implicit == 0,
        tooltip,
    }
}

/// The context menu's checks, in their order: (label, setting key).
pub(in crate::ui) const MENU_CHECKS: [(&str, &str); 6] = [
    ("Enabled", "enabledGlobally"),
    ("Chat Bar Indicators", "hideChatBoxTypingIndicators"),
    ("Members List Indicators", "hideMembersListTypingIndicators"),
    ("DM List Indicators", "hideDmListTypingIndicators"),
    ("Chat Icon", "chatIcon"),
    ("Default Hidden", "defaultHidden"),
];

impl Root {
    fn silent_typing_place(&self) -> Option<(Id, Option<Id>)> {
        let channel = self.channel?;
        Some((channel, self.guild))
    }

    fn silent_typing_implicit(&self, settings: &Settings, channel: Id, guild: Option<Id>) -> u8 {
        let last_own = self
            .last_editable_message(channel)
            .map(|message| message.timestamp.timestamp_millis());
        settings.implicitly_allowed(
            channel,
            guild,
            self.call.as_ref().map(|call| call.channel),
            last_own,
            chrono::Utc::now().timestamp_millis(),
        )
    }

    /// `startTyping`: whether the typing notice for the open channel is held back.
    pub(in crate::ui) fn silent_typing_blocks(&self) -> bool {
        let (Some(settings), Some((channel, guild))) = (current(), self.silent_typing_place())
        else {
            return false;
        };
        settings.disallowed(channel, guild)
            && self.silent_typing_implicit(&settings, channel, guild) == 0
    }

    /// The chat bar button of the open channel, while the plugin and `chatIcon` are on.
    pub(in crate::ui) fn silent_typing_button(&self) -> Option<Button> {
        let settings = current().filter(|settings| settings.chat_icon)?;
        let (channel, guild) = self.silent_typing_place()?;
        let implicit = self.silent_typing_implicit(&settings, channel, guild);
        Some(button(&settings, channel, guild, implicit))
    }

    /// A click on the button with mouse button `index` (0 left, 1 middle, 2 right): `performAction`.
    pub(in crate::ui) fn silent_typing_click(&mut self, index: usize, cx: &mut Context<Self>) {
        let (Some(settings), Some((channel, guild))) = (current(), self.silent_typing_place())
        else {
            return;
        };
        match settings.clicks[index.min(2)] {
            Click::Global => toggle_global(&settings),
            Click::Channel => toggle_location(&settings, channel),
            Click::Guild => {
                if let Some(guild) = guild {
                    toggle_location(&settings, guild);
                }
            }
            Click::Settings => self.open_plugin_settings(ID, cx),
        }
        cx.notify();
    }

    /// The context menu's Silent Typing submenu is shown.
    pub(in crate::ui) fn silent_typing_menu(&self) -> Option<[bool; 6]> {
        let settings = current().filter(|settings| settings.context_menu)?;
        Some([
            settings.enabled_globally,
            settings.hide_chat_box,
            settings.hide_members_list,
            settings.hide_dm_list,
            settings.chat_icon,
            settings.default_hidden,
        ])
    }

    /// The text area's menu with "Silent Typing" before Send Message Button (`findGroupChildrenByChildId
    /// ("submit-button")`, spliced at its index), as it is with the plugin or `chatContextMenu` off.
    pub(in crate::ui) fn with_silent_typing_row(&self, mut items: Vec<Entry>) -> Vec<Entry> {
        if self.silent_typing_menu().is_none() {
            return items;
        }
        let mut row = Row::new(Act::PluginSilentTyping, "Silent Typing");
        row.caret = true;
        let at = items
            .iter()
            .position(|entry| matches!(entry, Entry::Row(row) if row.act == Act::SubmitButton))
            .unwrap_or(0);
        items.insert(at, Entry::Row(row));
        items
    }

    /// The submenu's checks.
    pub(in crate::ui) fn silent_typing_sub_rows(&self) -> Vec<SubRow> {
        let Some(checks) = self.silent_typing_menu() else {
            return Vec::new();
        };
        MENU_CHECKS
            .iter()
            .zip(checks)
            .map(|((label, _), on)| SubRow {
                label: (*label).to_owned(),
                on,
                checkbox: true,
                ..SubRow::default()
            })
            .collect()
    }

    /// A check of the submenu: its setting flips.
    pub(in crate::ui) fn silent_typing_menu_toggle(&mut self, index: usize) {
        if current().is_none() {
            return;
        }
        if let Some((_, key)) = MENU_CHECKS.get(index) {
            crate::plugins::update(|state| {
                let on = state.value(ID, key) == Value::Bool(true);
                state.set_value(ID, key, &Value::Bool(!on));
            });
        }
    }

    /// `/silent-typing`: `toggle` (global, channel or guild) and the switches given; Clyde answers.
    pub(in crate::ui) fn silent_typing_command(
        &mut self,
        toggle: Option<&str>,
        switches: &[(&str, Option<bool>)],
        channel: Id,
    ) {
        let Some(settings) = current() else {
            return;
        };
        let mut updated = false;
        if let Some(location) = toggle {
            updated = true;
            if location == "global" {
                toggle_global(&settings);
            } else {
                let id = if location == "guild" {
                    self.guild
                } else {
                    Some(channel)
                };
                if let Some(id) = id {
                    toggle_location(&settings, id);
                }
            }
        }
        for (key, value) in switches {
            if let Some(value) = value {
                updated = true;
                crate::plugins::update(|state| {
                    state.set_value(ID, key, &Value::Bool(*value));
                });
            }
        }
        self.clyde_says(
            channel,
            if updated {
                "Silent typing settings updated."
            } else {
                "No changes made to silent typing settings."
            },
            "Clyde",
        );
    }
}

fn toggle_global(settings: &Settings) {
    let on = settings.enabled_globally;
    crate::plugins::update(|state| {
        state.set_value(ID, "enabledGlobally", &Value::Bool(!on));
    });
}

fn toggle_location(settings: &Settings, id: Id) {
    let (key, list) = settings.toggled(id);
    crate::plugins::update(|state| {
        state.set_value(ID, key, &Value::from(list));
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn on(change: impl FnOnce(&mut State)) -> Settings {
        let mut state = State::default();
        state.set_enabled(ID, true);
        change(&mut state);
        Settings::read(&state).unwrap()
    }

    #[test]
    fn typing_is_hidden_everywhere_but_the_listed_places_by_default() {
        assert!(Settings::read(&State::default()).is_none());
        let plain = on(|_| {});
        assert!(plain.disallowed(5, Some(9)));
        assert!(plain.disallowed(5, None));
        let listed = on(|state| {
            state.set_value(ID, "disabledLocations", &json!("9, 6"));
        });
        assert!(!listed.disallowed(5, Some(9)));
        assert!(!listed.disallowed(6, None));
        assert!(listed.disallowed(7, Some(8)));
        let shown = on(|state| {
            state.set_value(ID, "defaultHidden", &json!(false));
            state.set_value(ID, "enabledLocations", &json!("5"));
        });
        assert!(shown.disallowed(5, Some(9)));
        assert!(!shown.disallowed(6, Some(9)));
        let global_off = on(|state| {
            state.set_value(ID, "enabledGlobally", &json!(false));
        });
        assert!(!global_off.disallowed(5, Some(9)));
    }

    #[test]
    fn voice_and_a_recent_message_allow_typing_for_a_while() {
        let plain = on(|_| {});
        assert_eq!(plain.implicitly_allowed(5, Some(9), Some(5), Some(0), 1), 0);
        let voice = on(|state| {
            state.set_value(ID, "alwaysEnableInActiveVoiceChat", &json!(true));
            state.set_value(ID, "temporaryEnableThresholdDirectMessages", &json!(30));
        });
        assert_eq!(voice.implicitly_allowed(5, Some(9), Some(5), None, 1), 1);
        assert_eq!(voice.implicitly_allowed(5, Some(9), Some(6), Some(0), 1), 0);
        assert_eq!(voice.implicitly_allowed(5, None, None, Some(0), 29_999), 2);
        assert_eq!(voice.implicitly_allowed(5, None, None, Some(0), 30_000), 0);
        assert_eq!(voice.implicitly_allowed(5, None, None, None, 1), 0);
    }

    #[test]
    fn the_button_and_toggles_follow_the_original() {
        let plain = on(|_| {});
        let hidden = button(&plain, 5, Some(9), 0);
        assert_eq!(
            hidden,
            Button {
                hidden: true,
                tooltip: "Typing Hidden (Global)".to_owned()
            }
        );
        assert_eq!(
            button(&plain, 5, Some(9), 2).tooltip,
            "Typing Temporarily Visible In This Channel Due To A Recent Message"
        );
        assert!(!button(&plain, 5, Some(9), 1).hidden);
        assert_eq!(plain.toggled(5), ("disabledLocations", "5".to_owned()));
        let listed = on(|state| {
            state.set_value(ID, "disabledLocations", &json!("9, 5"));
        });
        assert_eq!(
            button(&listed, 5, Some(9), 0).tooltip,
            "Typing Visible (Guild)"
        );
        assert_eq!(listed.toggled(9), ("disabledLocations", "5".to_owned()));
        assert_eq!(
            listed.toggled(4),
            ("disabledLocations", "9, 5, 4".to_owned())
        );
        let off = on(|state| {
            state.set_value(ID, "enabledGlobally", &json!(false));
        });
        assert_eq!(button(&off, 5, None, 0).tooltip, "Typing Visible (Global)");
        assert_eq!(
            plain.clicks,
            [Click::Channel, Click::Settings, Click::Global]
        );
    }
}
