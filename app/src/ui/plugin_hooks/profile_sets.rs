//! ProfileSets (`src/equicordplugins/profileSets/index.tsx`, GPL-3.0-or-later):
//! local save/load/delete/rename presets inside the Profile Editor and plugin settings.

use super::super::{Root, color, editor_style};
use super::plugin_modal;
use crate::editor::{Editor, EditorEvent};
use crate::plugins::State;
use crate::plugins::profile_sets::{ProfileSetsStore, scope_key, upsert_preset};
use dc_state::Id;
use gpui::{
    AnyElement, Context, Entity, FontWeight, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Subscription, div, prelude::*, px,
};
use std::cell::RefCell;

const ID: &str = "ProfileSets";
const STORAGE_KEY: &str = "plugin-profile-sets";

struct NamePrompt {
    guild_id: Option<Id>,
    editor: Entity<Editor>,
    _sub: Subscription,
}

#[derive(Default)]
struct SetsUi {
    loaded: bool,
    store: ProfileSetsStore,
    prompt: Option<NamePrompt>,
}

thread_local! {
    static UI: RefCell<SetsUi> = RefCell::new(SetsUi::default());
}

fn read_avatar_size(state: &State) -> Option<f32> {
    if !state.is_on(ID) {
        return None;
    }
    Some(
        state
            .value(ID, "avatarSize")
            .as_f64()
            .unwrap_or(56.0)
            .clamp(40.0, 96.0) as f32,
    )
}

pub(in crate::ui) fn close_modal() -> bool {
    UI.with(|c| c.borrow_mut().prompt.take().is_some())
}

fn ensure_loaded(ui: &mut SetsUi) {
    if ui.loaded {
        return;
    }
    ui.loaded = true;
    if let Some(saved) = crate::storage::get(STORAGE_KEY)
        .and_then(|v| serde_json::from_value::<ProfileSetsStore>(v).ok())
    {
        ui.store = saved;
    }
}

fn persist(store: &ProfileSetsStore) {
    if let Ok(val) = serde_json::to_value(store) {
        crate::storage::set(STORAGE_KEY, val);
    }
}

impl Root {
    pub(in crate::ui) fn open_profile_sets_save_modal(
        &mut self,
        guild_id: Option<Id>,
        cx: &mut Context<Self>,
    ) {
        let editor = cx.new(|cx| {
            let mut e = Editor::new(editor_style(), cx);
            e.set_single_line(true);
            e.set_placeholder("Preset name (e.g. Work, Weekend)...".to_owned());
            e
        });
        let sub = cx.subscribe(&editor, |this, _, event: &EditorEvent, cx| {
            if matches!(event, EditorEvent::Submit(_)) {
                this.confirm_save_profile_preset(cx);
            } else if matches!(event, EditorEvent::Cancel) {
                close_modal();
                cx.notify();
            }
        });
        UI.with(|c| {
            c.borrow_mut().prompt = Some(NamePrompt {
                guild_id,
                editor,
                _sub: sub,
            });
        });
        cx.notify();
    }

    fn confirm_save_profile_preset(&mut self, cx: &mut Context<Self>) {
        let Some(uid) = self.stores.current_user.as_ref().map(|u| u.id) else {
            close_modal();
            return;
        };
        let (guild_id, name) = UI.with(|c| {
            let mut st = c.borrow_mut();
            let Some(p) = st.prompt.take() else {
                return (None, String::new());
            };
            (p.guild_id, p.editor.read(cx).text().trim().to_owned())
        });
        if name.is_empty() {
            cx.notify();
            return;
        }
        let Some(mut preset) = self.profile_editor_snapshot_preset(cx) else {
            return;
        };
        preset.name = name.clone();
        let skey = scope_key(uid, guild_id);
        UI.with(|c| {
            let mut st = c.borrow_mut();
            ensure_loaded(&mut st);
            upsert_preset(st.store.scopes.entry(skey).or_default(), preset);
            persist(&st.store);
        });
        self.put_app_toast(format!("Saved profile preset \"{name}\"."), true, cx);
        cx.notify();
    }

    pub(in crate::ui) fn profile_sets_panel_section(
        &self,
        guild_id: Option<Id>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let avatar_px = crate::plugins::with(read_avatar_size)?;
        if crate::plugins::bypassed() {
            return None;
        }
        let uid = self.stores.current_user.as_ref()?.id;
        let skey = scope_key(uid, guild_id);
        let presets = UI.with(|c| {
            let mut st = c.borrow_mut();
            ensure_loaded(&mut st);
            st.store.scopes.get(&skey).cloned().unwrap_or_default()
        });

        let mut box_div = div().flex().flex_col().gap(px(8.)).child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_size(px(12.))
                        .font_weight(FontWeight(700.))
                        .text_color(color("--text-muted"))
                        .child(format!("PROFILE SETS ({})", presets.len())),
                )
                .child(
                    super::action_chip("ps-save-current", "Save Preset", true, false).on_click(
                        cx.listener(move |this, _, _, cx| {
                            this.open_profile_sets_save_modal(guild_id, cx);
                        }),
                    ),
                ),
        );
        if presets.is_empty() {
            box_div = box_div.child(
                div()
                    .text_size(px(12.))
                    .text_color(color("--text-muted"))
                    .child("No saved presets for this profile yet."),
            );
        } else {
            box_div = box_div.child(div().flex().flex_col().gap(px(6.)).children(
                presets.into_iter().enumerate().map(|(idx, preset)| {
                    let apply_preset = preset.clone();
                    let del_key = skey.clone();
                    let del_name = preset.name.clone();
                    let accent = preset.accent_color.unwrap_or(0x0058_65f2);
                    let thumb_sz = (avatar_px * 0.45).clamp(20.0, 36.0);
                    div()
                        .id(SharedString::from(format!("ps-item-{idx}")))
                        .p(px(8.))
                        .rounded(px(6.))
                        .bg(color("--background-base-lower"))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(6.))
                        .child(
                            div()
                                .size(px(thumb_sz))
                                .flex_none()
                                .rounded_full()
                                .bg(gpui::rgba((accent << 8) | 0xff))
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(px(11.))
                                .font_weight(FontWeight(700.))
                                .text_color(color("--white"))
                                .child(
                                    preset
                                        .name
                                        .chars()
                                        .next()
                                        .map(|c| c.to_uppercase().to_string())
                                        .unwrap_or_else(|| "P".to_owned()),
                                ),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.))
                                .flex()
                                .flex_col()
                                .child(
                                    div()
                                        .text_size(px(12.))
                                        .font_weight(FontWeight(600.))
                                        .text_color(color("--text-strong"))
                                        .truncate()
                                        .child(preset.name),
                                )
                                .when(!preset.pronouns.is_empty(), |col| {
                                    col.child(
                                        div()
                                            .text_size(px(11.))
                                            .text_color(color("--text-muted"))
                                            .truncate()
                                            .child(preset.pronouns),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .flex_none()
                                .flex()
                                .items_center()
                                .gap(px(4.))
                                .child(
                                    super::action_chip(
                                        SharedString::from(format!("ps-load-{idx}")),
                                        "Load",
                                        true,
                                        false,
                                    )
                                    .on_click(cx.listener(
                                        move |this, _, _, cx| {
                                            this.profile_editor_apply_preset(&apply_preset, cx);
                                        },
                                    )),
                                )
                                .child(
                                    super::action_chip(
                                        SharedString::from(format!("ps-del-{idx}")),
                                        "x",
                                        false,
                                        true,
                                    )
                                    .on_click(cx.listener(
                                        move |_, _, _, cx| {
                                            UI.with(|c| {
                                                let mut st = c.borrow_mut();
                                                ensure_loaded(&mut st);
                                                if let Some(list) =
                                                    st.store.scopes.get_mut(&del_key)
                                                {
                                                    list.retain(|item| item.name != del_name);
                                                }
                                                persist(&st.store);
                                            });
                                            cx.notify();
                                        },
                                    )),
                                ),
                        )
                }),
            ));
        }
        Some(box_div.into_any_element())
    }

    pub(in crate::ui) fn profile_sets_settings(&self, cx: &mut Context<Self>) -> AnyElement {
        let total: usize = UI.with(|c| {
            let mut st = c.borrow_mut();
            ensure_loaded(&mut st);
            st.store.scopes.values().map(Vec::len).sum()
        });
        div()
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .text_size(px(13.))
                    .text_color(color("--text-muted"))
                    .child(format!(
                        "{total} saved preset(s). Open Edit Profiles to save or load presets."
                    )),
            )
            .child(
                super::action_chip("ps-open-editor", "Edit Profiles", false, false).on_click(
                    cx.listener(|this, _, _, cx| {
                        this.open_profile_editor(cx);
                    }),
                ),
            )
            .into_any_element()
    }

    pub(in crate::ui) fn profile_sets_modal(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        UI.with(|c| {
            let st = c.borrow();
            let prompt = st.prompt.as_ref()?;
            let editor = prompt.editor.clone();
            let card = plugin_modal::shell("profile-sets-modal", 380.)
                .child(plugin_modal::header(
                    "Save Profile Preset",
                    Some(
                        "Saves display name, pronouns, bio, colors, avatar, and banner locally."
                            .to_owned(),
                    ),
                    cx.listener(|_, _, _, cx| {
                        close_modal();
                        cx.notify();
                    }),
                ))
                .child(
                    div().px(px(20.)).pb(px(16.)).child(
                        div()
                            .px(px(10.))
                            .py(px(8.))
                            .rounded(px(6.))
                            .bg(color("--input-background-default"))
                            .border_1()
                            .border_color(color("--input-border-default"))
                            .child(editor),
                    ),
                )
                .child(plugin_modal::footer(vec![
                    plugin_modal::secondary_button(
                        "ps-cancel",
                        "Cancel",
                        cx.listener(|_, _, _, cx| {
                            close_modal();
                            cx.notify();
                        }),
                    ),
                    plugin_modal::primary_button(
                        "ps-confirm",
                        "Save",
                        cx.listener(|this, _, _, cx| {
                            this.confirm_save_profile_preset(cx);
                        }),
                    ),
                ]));
            Some(plugin_modal::backdrop(
                "profile-sets-backdrop",
                card,
                cx.listener(|_, _, _, cx| {
                    close_modal();
                    cx.notify();
                }),
            ))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_by_default_and_reads_avatar_size() {
        let mut state = State::default();
        assert!(read_avatar_size(&state).is_none());
        state.set_enabled(ID, true);
        assert_eq!(read_avatar_size(&state), Some(56.0));
    }
}
