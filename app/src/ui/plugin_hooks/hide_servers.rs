//! HideServers (Equicord `src/equicordplugins/hideServers`, GPL-3.0-or-later):
//! hides servers and folders from the rail and quick switcher, with a modal and settings section to restore them.

use super::super::context_menu::{Act, Entry, Row, Target};
use super::super::modal;
use super::super::tooltip::{Body, Tip};
use super::super::{Root, color, icon, unread_badges};
use crate::plugins::State;
use crate::plugins::hide_servers::{
    add_folder, add_guild, clear_all, is_folder_hidden, is_guild_hidden, remove_guild,
};
use dc_state::Id;
use dc_state::folders::Folder;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, img, px,
};
use serde_json::Value;
use std::cell::Cell;

const ID: &str = "HideServers";

thread_local! {
    static MODAL_OPEN: Cell<bool> = const { Cell::new(false) };
}

pub(super) fn read_show_indicator(state: &State) -> Option<bool> {
    state
        .is_on(ID)
        .then(|| state.value(ID, "showIndicator") != Value::Bool(false))
}

fn current_show_indicator() -> Option<bool> {
    if crate::plugins::bypassed() {
        return None;
    }
    crate::plugins::with(read_show_indicator)
}

/// Whether `HideServers` is active cleanly.
pub(in crate::ui) fn hide_servers_on() -> bool {
    current_show_indicator().is_some()
}

/// Whether `guild_id` is currently hidden in the switcher/search store view.
pub(in crate::ui) fn quickswitcher_guild_hidden(stores: &dc_state::Stores, guild_id: Id) -> bool {
    if !hide_servers_on() {
        return false;
    }
    let folder = stores.folders.folder_of(guild_id).map(|f| f.id);
    let hidden = is_guild_hidden(guild_id, folder);
    if hidden {
        crate::plugins::note(ID);
    }
    hidden
}

/// Pure helper returning whether a guild belongs to `folder_id` and is hidden.
#[cfg(test)]
pub(super) fn guild_hidden_in_folder(enabled: bool, guild_id: Id, folder_id: Option<u64>) -> bool {
    enabled && is_guild_hidden(guild_id, folder_id)
}

impl Root {
    fn folder_id_of_guild(&self, guild_id: Id) -> Option<u64> {
        self.stores.folders.folder_of(guild_id).map(|f| f.id)
    }

    /// Whether `guild_id` should be hidden from rails and the quick switcher.
    pub(in crate::ui) fn is_rail_guild_hidden(&self, guild_id: Id) -> bool {
        if !hide_servers_on() {
            return false;
        }
        let folder = self.folder_id_of_guild(guild_id);
        let hidden = is_guild_hidden(guild_id, folder);
        if hidden {
            crate::plugins::note(ID);
        }
        hidden
    }

    /// Whether `folder` should be hidden from the server rail.
    pub(in crate::ui) fn is_rail_folder_hidden(&self, folder: &Folder) -> bool {
        if !hide_servers_on() {
            return false;
        }
        let hidden = is_folder_hidden(folder.id, &folder.guilds);
        if hidden {
            crate::plugins::note(ID);
        }
        hidden
    }

    /// Known guilds currently hidden, preserving guild store order.
    fn hidden_guild_ids(&self) -> Vec<Id> {
        if !hide_servers_on() {
            return Vec::new();
        }
        self.stores
            .guilds
            .iter()
            .filter(|guild| is_guild_hidden(guild.id, self.folder_id_of_guild(guild.id)))
            .map(|guild| guild.id)
            .collect()
    }

    /// Adds "Hide Server" to guild context menus when enabled.
    pub(in crate::ui) fn with_hide_server_row(
        &self,
        mut items: Vec<Entry>,
        target: Target,
    ) -> Vec<Entry> {
        if !hide_servers_on() || !matches!(target, Target::Guild(_)) {
            return items;
        }
        crate::plugins::note(ID);
        let row = Row::new(Act::PluginHideServer, "Hide Server").icon("eye_slash");
        let at = items
            .iter()
            .rposition(|entry| matches!(entry, Entry::Separator))
            .unwrap_or(items.len());
        items.insert(at, Entry::Row(row));
        items
    }

    /// Hides `guild_id` and persists the hidden state.
    pub(in crate::ui) fn hide_server_action(&mut self, guild_id: Id, cx: &mut Context<Self>) {
        if !hide_servers_on() {
            return;
        }
        crate::plugins::note(ID);
        add_guild(guild_id);
        cx.notify();
    }

    /// Hides `folder_id` and all of its guilds, then closes the folder menu.
    pub(in crate::ui) fn hide_folder_action(&mut self, folder_id: u64, cx: &mut Context<Self>) {
        if !hide_servers_on() {
            return;
        }
        crate::plugins::note(ID);
        let guilds = self
            .stores
            .folders
            .folder(folder_id)
            .map(|folder| folder.guilds.clone())
            .unwrap_or_default();
        add_folder(folder_id, &guilds);
        cx.notify();
    }

    /// Server rail button at the bottom of the server list opening the Hidden Servers modal.
    pub(in crate::ui) fn hidden_servers_rail_button(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let show = current_show_indicator()?;
        if !show {
            return None;
        }
        let hidden = self.hidden_guild_ids();
        if hidden.is_empty() {
            return None;
        }
        crate::plugins::note(ID);
        let count = hidden.len() as u64;
        let tile = div()
            .id("hidden-servers-tile")
            .relative()
            .flex_none()
            .size(px(40.))
            .rounded(px(12.))
            .bg(color("--background-mod-subtle"))
            .hover(|style| style.bg(color("--background-brand")))
            .flex()
            .items_center()
            .justify_center()
            .child(icon("eye_slash", 20., "--text-default"));
        let badged = div()
            .relative()
            .w(px(72.))
            .flex()
            .justify_center()
            .child(
                self.with_tip(
                    "hidden-servers",
                    Tip::rail(Body::Heading("Hidden Servers".into())),
                    tile,
                    cx,
                )
                .cursor_pointer()
                .on_click(cx.listener(|_, _, _, cx| {
                    MODAL_OPEN.with(|open| open.set(true));
                    cx.notify();
                })),
            )
            .child(unread_badges::rail_number(count, false, None));
        Some(badged.into_any_element())
    }

    fn hidden_servers_list_ui(&self, prefix: &'static str, cx: &mut Context<Self>) -> AnyElement {
        let hidden = self.hidden_guild_ids();
        if hidden.is_empty() {
            return div()
                .text_size(px(14.))
                .text_color(color("--text-muted"))
                .child("No hidden servers.")
                .into_any_element();
        }
        let mut rows = div().flex().flex_col().gap(px(8.));
        for guild_id in hidden {
            let Some(guild) = self.stores.guild(guild_id) else {
                continue;
            };
            let folder_id = self.folder_id_of_guild(guild_id);
            let avatar = self
                .images
                .get(&format!("guild:{guild_id}"))
                .cloned()
                .map_or_else(
                    || {
                        div()
                            .size(px(28.))
                            .rounded(px(8.))
                            .bg(color("--background-mod-normal"))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(12.))
                            .text_color(color("--text-strong"))
                            .child(guild.acronym())
                            .into_any_element()
                    },
                    |image| img(image).size(px(28.)).rounded(px(8.)).into_any_element(),
                );
            rows = rows.child(
                div()
                    .id(SharedString::from(format!("{prefix}-row-{guild_id}")))
                    .px(px(10.))
                    .py(px(8.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(color("--border-subtle"))
                    .bg(color("--background-surface-high"))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(10.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .min_w(px(0.))
                            .child(avatar)
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(14.))
                                    .font_weight(FontWeight(500.))
                                    .text_color(color("--text-strong"))
                                    .child(guild.name.clone()),
                            ),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("{prefix}-restore-{guild_id}")))
                            .px(px(10.))
                            .py(px(5.))
                            .rounded(px(6.))
                            .border_1()
                            .border_color(color("--control-secondary-border-default"))
                            .bg(color("--control-secondary-background-default"))
                            .hover(|s| s.bg(color("--control-secondary-background-hover")))
                            .cursor_pointer()
                            .text_size(px(12.))
                            .font_weight(FontWeight(600.))
                            .text_color(color("--control-secondary-text-default"))
                            .child("Unhide")
                            .on_click(cx.listener(move |_, _, _, cx| {
                                remove_guild(guild_id, folder_id);
                                cx.notify();
                            })),
                    ),
            );
        }
        rows.into_any_element()
    }

    /// Renders the Hidden Servers management modal when opened from the rail button.
    pub(in crate::ui) fn hidden_servers_dialog(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !hide_servers_on() || !MODAL_OPEN.with(|open| open.get()) {
            return None;
        }
        let has_hidden = !self.hidden_guild_ids().is_empty();
        let mut buttons = Vec::new();
        if has_hidden {
            buttons.push(modal::button(
                "hidden-servers-reset-all",
                "Remove All",
                modal::Tone::Secondary,
                |_, _, cx| {
                    clear_all();
                    cx.notify();
                },
            ));
        }
        buttons.push(modal::button(
            "hidden-servers-close",
            "Close",
            modal::Tone::Primary,
            |_, _, cx| {
                MODAL_OPEN.with(|open| open.set(false));
                cx.notify();
            },
        ));
        Some(modal::render(
            modal::Spec {
                id: "hidden-servers-modal",
                title: "Hidden Servers".into(),
                subtitle: Some(
                    div()
                        .child(
                            "Servers and folders hidden from your server list and quick switcher.",
                        )
                        .into_any_element(),
                ),
                body: Some(self.hidden_servers_list_ui("hs-modal", cx)),
                buttons,
                close: Box::new(|_, _, cx| {
                    MODAL_OPEN.with(|open| open.set(false));
                    cx.notify();
                }),
            },
            cx,
        ))
    }

    /// Settings card section (`guildsList` and `resetHidden`) rendered in Plugins settings.
    pub(in crate::ui) fn hide_servers_settings(&self, cx: &mut Context<Self>) -> AnyElement {
        let count = self.hidden_guild_ids().len();
        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(
                div()
                    .text_size(px(14.))
                    .font_weight(FontWeight(600.))
                    .text_color(color("--text-strong"))
                    .child("Hidden Servers"),
            )
            .child(self.hidden_servers_list_ui("hs-card", cx))
            .when(count > 0, |this| {
                this.child(
                    div()
                        .id("hs-reset-all")
                        .self_start()
                        .px(px(12.))
                        .py(px(7.))
                        .rounded(px(6.))
                        .border_1()
                        .border_color(color("--control-secondary-border-default"))
                        .bg(color("--control-secondary-background-default"))
                        .hover(|s| s.bg(color("--control-secondary-background-hover")))
                        .cursor_pointer()
                        .text_size(px(13.))
                        .font_weight(FontWeight(600.))
                        .text_color(color("--text-feedback-critical"))
                        .child("Reset Hidden Servers")
                        .on_click(cx.listener(|_, _, _, cx| {
                            clear_all();
                            cx.notify();
                        })),
                )
            })
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_state_and_indicator_default_follow_settings() {
        assert_eq!(read_show_indicator(&State::default()), None);
        let mut state = State::default();
        state.set_enabled(ID, true);
        assert_eq!(read_show_indicator(&state), Some(true));
        state.set_value(ID, "showIndicator", &Value::Bool(false));
        assert_eq!(read_show_indicator(&state), Some(false));
        assert!(!guild_hidden_in_folder(false, 1, None));
    }
}
