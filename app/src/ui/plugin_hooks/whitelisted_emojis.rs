//! WhitelistedEmojis (`src/equicordplugins/whitelistedEmojis/index.tsx`, GPL-3.0-or-later):
//! hides non-whitelisted default or server emojis in the emoji picker and autocomplete,
//! and manages whitelist entries via context menus and settings import/export/reset.

use super::super::Root;
use super::super::color;
use super::super::picker::Item;
use crate::editor::Editor;
use crate::plugins::State;
use crate::plugins::whitelisted_emojis::{
    Rules, WhitelistEntry, allows_custom, allows_unicode, parse_import,
};
use dc_state::Id;
use gpui::{
    AnyElement, ClipboardItem, Context, Entity, FontWeight, InteractiveElement, IntoElement,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, div, prelude::*, px,
};
use serde_json::{Value, json};
use std::cell::RefCell;

const ID: &str = "WhitelistedEmojis";
const STORAGE_KEY: &str = "plugin-whitelisted-emojis";

thread_local! {
    static LIST: RefCell<Option<Vec<WhitelistEntry>>> = const { RefCell::new(None) };
    static IMPORT_EDITOR: RefCell<Option<Entity<Editor>>> = const { RefCell::new(None) };
}

fn read_in(state: &State) -> Option<(Rules, bool)> {
    if !state.is_on(ID) {
        return None;
    }
    let rules = Rules {
        default_emojis: state.value(ID, "defaultEmojis") != Value::Bool(false),
        server_emojis: state.value(ID, "serverEmojis") != Value::Bool(false),
    };
    let disable_toasts = state.value(ID, "disableToasts") == Value::Bool(true);
    Some((rules, disable_toasts))
}

fn ensure_list<R>(f: impl FnOnce(&mut Vec<WhitelistEntry>) -> R) -> R {
    LIST.with(|cell| {
        let mut slot = cell.borrow_mut();
        if slot.is_none() {
            let loaded = crate::storage::get(STORAGE_KEY)
                .and_then(|v| serde_json::from_value::<Vec<WhitelistEntry>>(v).ok())
                .unwrap_or_default();
            *slot = Some(loaded);
        }
        f(slot.as_mut().expect("initialized"))
    })
}

fn save_list(list: &[WhitelistEntry]) {
    crate::storage::set(STORAGE_KEY, json!(list));
}

pub(in crate::ui) fn on() -> bool {
    !crate::plugins::bypassed() && crate::plugins::with(|s| read_in(s).is_some())
}

pub(in crate::ui) fn allows_unicode_emoji(surrogates: &str, primary_name: &str) -> bool {
    if crate::plugins::bypassed() {
        return true;
    }
    let Some((rules, _)) = crate::plugins::with(read_in) else {
        return true;
    };
    if rules.default_emojis {
        return true;
    }
    ensure_list(|wl| allows_unicode(rules, wl, surrogates, primary_name))
}

pub(in crate::ui) fn allows_custom_emoji(id: Id) -> bool {
    if crate::plugins::bypassed() {
        return true;
    }
    let Some((rules, _)) = crate::plugins::with(read_in) else {
        return true;
    };
    if rules.server_emojis {
        return true;
    }
    ensure_list(|wl| allows_custom(rules, wl, id))
}

pub(in crate::ui) fn entry_for_picker_item(item: &Item) -> WhitelistEntry {
    match item {
        Item::Custom { id, name, .. } => WhitelistEntry {
            id: id.to_string(),
            name: name.clone(),
        },
        Item::Unicode(index) => {
            let emoji = &dc_tokens::emoji_data::EMOJIS[usize::from(*index)];
            WhitelistEntry {
                id: emoji.surrogates.to_owned(),
                name: emoji
                    .names
                    .first()
                    .copied()
                    .unwrap_or(emoji.surrogates)
                    .to_owned(),
            }
        }
    }
}

pub(in crate::ui) fn is_whitelisted(entry_id: &str) -> bool {
    ensure_list(|wl| wl.iter().any(|e| e.id == entry_id))
}

impl Root {
    fn maybe_whitelist_toast(&mut self, msg: String, ok: bool, cx: &mut Context<Self>) {
        let silent = crate::plugins::with(read_in).is_some_and(|(_, no_toasts)| no_toasts);
        if !silent {
            self.put_app_toast(msg, ok, cx);
        }
    }

    pub(in crate::ui) fn toggle_whitelisted_emoji(&mut self, item: &Item, cx: &mut Context<Self>) {
        let entry = entry_for_picker_item(item);
        let added = ensure_list(|wl| {
            if let Some(pos) = wl.iter().position(|e| e.id == entry.id) {
                wl.remove(pos);
                save_list(wl);
                false
            } else {
                wl.push(entry.clone());
                save_list(wl);
                true
            }
        });
        let label = entry.name;
        self.maybe_whitelist_toast(
            if added {
                format!("Added :{label}: to emoji whitelist.")
            } else {
                format!("Removed :{label}: from emoji whitelist.")
            },
            true,
            cx,
        );
        self.refresh_open_picker(cx);
        cx.notify();
    }

    pub(in crate::ui) fn whitelist_guild_emojis(&mut self, guild_id: Id, cx: &mut Context<Self>) {
        let Some(guild) = self.stores.guild(guild_id) else {
            return;
        };
        let mut added = 0usize;
        ensure_list(|wl| {
            for e in &guild.emojis {
                let id_str = e.id.to_string();
                if !wl.iter().any(|x| x.id == id_str) {
                    wl.push(WhitelistEntry {
                        id: id_str,
                        name: e.name.clone(),
                    });
                    added += 1;
                }
            }
            save_list(wl);
        });
        let gname = guild.name.clone();
        self.maybe_whitelist_toast(
            format!("Whitelisted {added} emojis from {gname}."),
            true,
            cx,
        );
        cx.notify();
    }

    pub(in crate::ui) fn whitelisted_emojis_settings(&self, cx: &mut Context<Self>) -> AnyElement {
        let entries = ensure_list(|wl| wl.clone());
        let import_ed = IMPORT_EDITOR.with(|cell| {
            let mut slot = cell.borrow_mut();
            if let Some(ed) = slot.as_ref() {
                return ed.clone();
            }
            let ed = cx.new(|cx| {
                let mut e = Editor::new(super::super::editor_style(), cx);
                e.set_placeholder("Paste exported whitelist JSON array here...".to_owned());
                e
            });
            *slot = Some(ed.clone());
            ed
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
                            .child(format!("{} whitelisted emojis", entries.len())),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(
                                super::action_chip("wl-emoji-export", "Export JSON", true, false)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        let payload = ensure_list(|wl| {
                                            serde_json::to_string_pretty(wl).unwrap_or_default()
                                        });
                                        cx.write_to_clipboard(ClipboardItem::new_string(payload));
                                        this.maybe_whitelist_toast(
                                            "Copied emoji whitelist JSON to clipboard.".to_owned(),
                                            true,
                                            cx,
                                        );
                                    })),
                            )
                            .child(
                                super::action_chip("wl-emoji-reset", "Reset", false, false)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        ensure_list(|wl| {
                                            wl.clear();
                                            save_list(wl);
                                        });
                                        this.maybe_whitelist_toast(
                                            "Cleared whitelisted emojis.".to_owned(),
                                            true,
                                            cx,
                                        );
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .px(px(8.))
                            .py(px(4.))
                            .rounded(px(6.))
                            .bg(color("--input-background-default"))
                            .border_1()
                            .border_color(color("--input-border-default"))
                            .child(import_ed.clone()),
                    )
                    .child(
                        super::action_chip("wl-emoji-import", "Import", false, false).on_click(
                            cx.listener(move |this, _, _, cx| {
                                let raw = import_ed.read(cx).text().to_owned();
                                match parse_import(&raw) {
                                    Ok(parsed) => {
                                        let count = parsed.len();
                                        ensure_list(|wl| {
                                            for entry in parsed {
                                                if !wl.iter().any(|x| x.id == entry.id) {
                                                    wl.push(entry);
                                                }
                                            }
                                            save_list(wl);
                                        });
                                        import_ed.update(cx, |ed, _| ed.set_text(""));
                                        this.maybe_whitelist_toast(
                                            format!("Imported {count} whitelisted emojis."),
                                            true,
                                            cx,
                                        );
                                        cx.notify();
                                    }
                                    Err(err) => {
                                        this.maybe_whitelist_toast(
                                            format!("Invalid whitelist JSON: {err}"),
                                            false,
                                            cx,
                                        );
                                    }
                                }
                            }),
                        ),
                    ),
            )
            .when(!entries.is_empty(), |this| {
                this.child(
                    div()
                        .id("wl-emoji-scroll")
                        .max_h(px(180.))
                        .overflow_y_scroll()
                        .flex()
                        .flex_wrap()
                        .gap(px(6.))
                        .children(entries.into_iter().map(|entry| {
                            let remove_id = entry.id.clone();
                            div()
                                .id(SharedString::from(format!("wl-chip-{}", entry.id)))
                                .px(px(8.))
                                .h(px(26.))
                                .rounded(px(6.))
                                .bg(color("--background-base-lower"))
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .child(
                                    div()
                                        .text_size(px(12.))
                                        .font_weight(FontWeight(500.))
                                        .text_color(color("--text-default"))
                                        .child(format!(":{} ({})", entry.name, entry.id)),
                                )
                                .child(
                                    div()
                                        .id(SharedString::from(format!("wl-del-{}", entry.id)))
                                        .cursor_pointer()
                                        .text_size(px(12.))
                                        .text_color(color("--text-muted"))
                                        .hover(|s| s.text_color(color("--text-feedback-critical")))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            ensure_list(|wl| {
                                                wl.retain(|x| x.id != remove_id);
                                                save_list(wl);
                                            });
                                            this.refresh_open_picker(cx);
                                            cx.notify();
                                        }))
                                        .child("×"),
                                )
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
    fn off_state_and_filters_follow_whitelisted_emojis() {
        let mut state = State::default();
        assert_eq!(read_in(&state), None);
        state.set_enabled(ID, true);
        let (rules, silent) = read_in(&state).unwrap();
        assert!(rules.default_emojis);
        assert!(rules.server_emojis);
        assert!(!silent);

        state.set_value(ID, "defaultEmojis", &json!(false));
        state.set_value(ID, "serverEmojis", &json!(false));
        state.set_value(ID, "disableToasts", &json!(true));
        let (rules2, silent2) = read_in(&state).unwrap();
        assert!(!rules2.default_emojis);
        assert!(!rules2.server_emojis);
        assert!(silent2);
    }
}
