//! IRememberYou (`src/equicordplugins/iRememberYou/index.tsx`, GPL-3.0-or-later):
//! persists local backups of DM partners, guild owners, and guild members across accounts,
//! with a searchable contact list and JSON export inside the plugin settings card.

use super::super::Root;
use super::super::color;
use crate::editor::Editor;
use crate::plugins::State;
use crate::plugins::i_remember_you::{BackupData, SavedUser};
use dc_state::Id;
use gpui::{
    AnyElement, ClipboardItem, Context, Entity, FontWeight, InteractiveElement, IntoElement,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, div, prelude::*, px,
};
use std::cell::RefCell;

const ID: &str = "IRememberYou";
const STORAGE_KEY: &str = "plugin-irememberyou-data";

thread_local! {
    static DATA: RefCell<Option<BackupData>> = const { RefCell::new(None) };
    static SEARCH: RefCell<Option<Entity<Editor>>> = const { RefCell::new(None) };
}

pub(in crate::ui) fn on() -> bool {
    !crate::plugins::bypassed() && crate::plugins::with(read_in)
}

fn read_in(state: &State) -> bool {
    state.is_on(ID)
}

fn ensure_data<R>(f: impl FnOnce(&mut BackupData) -> R) -> R {
    DATA.with(|cell| {
        let mut slot = cell.borrow_mut();
        if slot.is_none() {
            let loaded = crate::storage::get(STORAGE_KEY)
                .and_then(|v| serde_json::from_value::<BackupData>(v).ok())
                .unwrap_or_default();
            *slot = Some(loaded);
        }
        f(slot.as_mut().expect("initialized"))
    })
}

fn flush_data(data: &BackupData) {
    if let Ok(val) = serde_json::to_value(data) {
        crate::storage::set(STORAGE_KEY, val);
    }
}

impl Root {
    fn i_remember_you_record_guild(
        &self,
        data: &mut BackupData,
        guild: &dc_state::Guild,
        now: i64,
        limit: usize,
    ) {
        let owner_tag = guild
            .owner_id
            .and_then(|id| self.stores.users.get(&id))
            .map(|u| u.display_name().to_owned())
            .unwrap_or_default();
        let members = self.stores.members.of(guild.id);
        let member_ids: Vec<String> = members.iter().map(|m| m.user.id.to_string()).collect();
        for m in members.iter().take(limit) {
            data.upsert_user(SavedUser {
                id: m.user.id.to_string(),
                username: m.user.username.clone(),
                tag: m.user.display_name().to_owned(),
                avatar: m.user.avatar.clone().unwrap_or_default(),
                extra: format!("Member in {}", guild.name),
                updated_at_ms: now,
            });
        }
        data.upsert_guild(
            guild.id.to_string(),
            guild.name.clone(),
            guild.owner_id.map_or_else(String::new, |id| id.to_string()),
            owner_tag,
            member_ids,
        );
    }

    pub(in crate::ui) fn i_remember_you_record_user(&self, user: &dc_state::User, extra: &str) {
        if !on() {
            return;
        }
        let now = chrono::Utc::now().timestamp_millis();
        let entry = SavedUser {
            id: user.id.to_string(),
            username: user.username.clone(),
            tag: user.display_name().to_owned(),
            avatar: user.avatar.clone().unwrap_or_default(),
            extra: extra.to_owned(),
            updated_at_ms: now,
        };
        ensure_data(|data| {
            data.upsert_user(entry);
            flush_data(data);
        });
    }

    /// Snapshots DM recipients and guild owners/members into the local IRememberYou backup.
    pub(in crate::ui) fn i_remember_you_sync_all(&self) {
        if !on() {
            return;
        }
        let now = chrono::Utc::now().timestamp_millis();
        ensure_data(|data| {
            for dm in &self.stores.private_channels {
                if let Some(u) = self.stores.dm_recipient(dm) {
                    data.upsert_user(SavedUser {
                        id: u.id.to_string(),
                        username: u.username.clone(),
                        tag: u.display_name().to_owned(),
                        avatar: u.avatar.clone().unwrap_or_default(),
                        extra: "Direct Message".to_owned(),
                        updated_at_ms: now,
                    });
                }
            }
            for guild in &self.stores.guilds {
                self.i_remember_you_record_guild(data, guild, now, 100);
            }
            flush_data(data);
        });
    }

    pub(in crate::ui) fn i_remember_you_record_channel(&self, channel_id: Id) {
        if !on() {
            return;
        }
        if let Some(dm) = self
            .stores
            .private_channels
            .iter()
            .find(|c| c.id == channel_id)
            && let Some(u) = self.stores.dm_recipient(dm)
        {
            self.i_remember_you_record_user(u, "Direct Message");
        } else if let Some(guild_id) = self.guild_of_channel(channel_id)
            && let Some(guild) = self.stores.guild(guild_id)
        {
            let now = chrono::Utc::now().timestamp_millis();
            ensure_data(|data| {
                self.i_remember_you_record_guild(data, guild, now, 200);
                flush_data(data);
            });
        }
    }

    pub(in crate::ui) fn i_remember_you_settings(&self, cx: &mut Context<Self>) -> AnyElement {
        let search = SEARCH.with(|cell| {
            let mut slot = cell.borrow_mut();
            if let Some(ed) = slot.as_ref() {
                return ed.clone();
            }
            let ed = cx.new(|cx| {
                let mut e = Editor::new(super::super::editor_style(), cx);
                e.set_placeholder("Search saved users by name, ID, or context...".to_owned());
                e
            });
            *slot = Some(ed.clone());
            ed
        });
        let query = search.read(cx).text().to_owned();
        let (user_count, guild_count, matches) = ensure_data(|data| {
            let list: Vec<SavedUser> = data
                .matching_users(&query)
                .into_iter()
                .take(40)
                .cloned()
                .collect();
            (data.users.len(), data.guilds.len(), list)
        });
        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(px(13.))
                            .text_color(color("--text-muted"))
                            .child(format!("{user_count} saved users • {guild_count} servers")),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(
                                super::action_chip("iry-sync", "Sync Now", true, false).on_click(
                                    cx.listener(|this, _, _, cx| {
                                        this.i_remember_you_sync_all();
                                        this.put_app_toast(
                                            "Updated contact backup.".to_owned(),
                                            true,
                                            cx,
                                        );
                                        cx.notify();
                                    }),
                                ),
                            )
                            .child(
                                super::action_chip("iry-copy", "Copy JSON", false, false).on_click(
                                    cx.listener(|this, _, _, cx| {
                                        let json = ensure_data(|data| {
                                            serde_json::to_string_pretty(data).unwrap_or_default()
                                        });
                                        cx.write_to_clipboard(ClipboardItem::new_string(json));
                                        this.put_app_toast(
                                            "Copied backup JSON to clipboard.".to_owned(),
                                            true,
                                            cx,
                                        );
                                    }),
                                ),
                            )
                            .child(
                                super::action_chip("iry-clear", "Clear", false, false).on_click(
                                    cx.listener(|this, _, _, cx| {
                                        ensure_data(|data| {
                                            *data = BackupData::default();
                                            flush_data(data);
                                        });
                                        this.put_app_toast(
                                            "Cleared saved IRememberYou data.".to_owned(),
                                            true,
                                            cx,
                                        );
                                        cx.notify();
                                    }),
                                ),
                            ),
                    ),
            )
            .child(
                div()
                    .px(px(8.))
                    .py(px(6.))
                    .rounded(px(6.))
                    .bg(color("--input-background-default"))
                    .border_1()
                    .border_color(color("--input-border-default"))
                    .child(search),
            )
            .child(
                div()
                    .id("iry-list-scroll")
                    .max_h(px(220.))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .when(matches.is_empty(), |this| {
                        this.child(
                            div()
                                .py(px(12.))
                                .text_size(px(12.))
                                .text_color(color("--text-muted"))
                                .child("No saved users match your filter."),
                        )
                    })
                    .children(matches.into_iter().map(|u| {
                        let uid = u.id.clone();
                        div()
                            .id(SharedString::from(format!("iry-row-{}", u.id)))
                            .px(px(8.))
                            .py(px(6.))
                            .rounded(px(6.))
                            .bg(color("--background-base-lower"))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.))
                            .child(
                                div()
                                    .min_w(px(0.))
                                    .flex_1()
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div()
                                            .text_size(px(13.))
                                            .font_weight(FontWeight(600.))
                                            .text_color(color("--text-default"))
                                            .truncate()
                                            .child(format!("{} (@{})", u.tag, u.username)),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.))
                                            .text_color(color("--text-muted"))
                                            .truncate()
                                            .child(format!("{} • {}", u.id, u.extra)),
                                    ),
                            )
                            .child(
                                super::action_chip(
                                    SharedString::from(format!("iry-id-{}", u.id)),
                                    "Copy ID",
                                    false,
                                    false,
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            uid.clone(),
                                        ));
                                        this.put_app_toast(format!("Copied ID {uid}."), true, cx);
                                    },
                                )),
                            )
                    })),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_state_disables_i_remember_you() {
        let mut state = State::default();
        assert!(!read_in(&state));
        state.set_enabled(ID, true);
        assert!(read_in(&state));
    }
}
