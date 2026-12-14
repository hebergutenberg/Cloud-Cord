//! DuplicateCategory UI hook (`src/equicordplugins/duplicateCategory`):
//! category context menu item + Create Category modal with optional permission overwrite cloning.

use super::super::create_channel::switch;
use super::super::modal::{self, Tone};
use super::super::{Root, color, editor_style};
use crate::editor::{Editor, EditorEvent};
use crate::net::Request;
use crate::plugins::State;
use dc_state::Id;
use gpui::{
    AnyElement, Context, Entity, Focusable, FontWeight, Subscription, Window, div, prelude::*, px,
};
use serde_json::{Value, json};
use std::cell::RefCell;

const ID: &str = "DuplicateCategory";

struct OpenDialog {
    guild_id: Id,
    category_id: Id,
    editor: Entity<Editor>,
    copy_permissions: bool,
    error: Option<String>,
    _sub: Subscription,
}

thread_local! {
    static DIALOG: RefCell<Option<OpenDialog>> = const { RefCell::new(None) };
}

fn on_in(state: &State) -> bool {
    state.is_on(ID)
}

pub(in crate::ui) fn is_enabled() -> bool {
    !crate::plugins::bypassed() && crate::plugins::with(on_in)
}

pub(in crate::ui) fn close() -> bool {
    DIALOG.with(|cell| cell.borrow_mut().take().is_some())
}

/// Builds the JSON payload for `POST /guilds/{guild}/channels` (category type = 4).
pub(crate) fn duplicate_body(
    name: &str,
    overwrites: &[dc_state::permissions::Overwrite],
    copy_permissions: bool,
) -> Value {
    let perms: Vec<Value> = if copy_permissions {
        overwrites
            .iter()
            .map(|ow| {
                json!({
                    "id": ow.id.to_string(),
                    "type": ow.kind,
                    "allow": ow.allow.to_string(),
                    "deny": ow.deny.to_string(),
                })
            })
            .collect()
    } else {
        Vec::new()
    };
    json!({
        "name": name.trim(),
        "type": 4,
        "permission_overwrites": perms,
    })
}

impl Root {
    #[cfg(feature = "capture")]
    pub(in crate::ui) fn duplicate_category_editor(&self) -> Option<Entity<Editor>> {
        DIALOG.with(|cell| cell.borrow().as_ref().map(|d| d.editor.clone()))
    }

    pub(in crate::ui) fn open_duplicate_category(
        &mut self,
        category_id: Id,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !is_enabled() {
            return;
        }
        crate::plugins::note(ID);
        let Some(guild_id) = self.guild_of_channel(category_id) else {
            return;
        };
        let Some(name) = self
            .stores
            .guild(guild_id)
            .and_then(|g| g.channels.iter().find(|c| c.id == category_id))
            .map(|c| c.name.clone())
        else {
            return;
        };
        let editor = cx.new(|cx| {
            let mut ed = Editor::new(editor_style(), cx);
            ed.set_placeholder("New Category".to_owned());
            ed.set_text(&name);
            ed
        });
        let focus = editor.read(cx).focus_handle(cx);
        let sub = cx.subscribe(&editor, |_, _, event: &EditorEvent, cx| {
            if matches!(event, EditorEvent::Edited) {
                DIALOG.with(|cell| {
                    if let Some(d) = cell.borrow_mut().as_mut() {
                        d.error = None;
                    }
                });
                cx.notify();
            }
        });
        focus.focus(window, cx);
        DIALOG.with(|cell| {
            *cell.borrow_mut() = Some(OpenDialog {
                guild_id,
                category_id,
                editor,
                copy_permissions: true,
                error: None,
                _sub: sub,
            });
        });
        cx.notify();
    }

    fn submit_duplicate_category(&mut self, cx: &mut Context<Self>) {
        let state = DIALOG.with(|cell| {
            cell.borrow().as_ref().map(|d| {
                (
                    d.guild_id,
                    d.category_id,
                    d.editor.read(cx).text().trim().to_owned(),
                    d.copy_permissions,
                )
            })
        });
        let Some((guild_id, category_id, name, copy_permissions)) = state else {
            return;
        };
        if name.is_empty() {
            return;
        }
        let clipped: String = name.chars().take(100).collect();
        let overwrites = self
            .stores
            .guild(guild_id)
            .and_then(|g| g.channels.iter().find(|c| c.id == category_id))
            .map(|c| c.overwrites.clone());
        let Some(overwrites) = overwrites else {
            DIALOG.with(|cell| {
                if let Some(d) = cell.borrow_mut().as_mut() {
                    d.error = Some("The original category no longer exists.".to_owned());
                }
            });
            cx.notify();
            return;
        };
        let body = duplicate_body(&clipped, &overwrites, copy_permissions);
        let _ = self.requests.send(Request::Rest {
            key: None,
            method: reqwest::Method::POST,
            route: format!("/guilds/{guild_id}/channels"),
            body: Some(body),
        });
        close();
        self.put_app_toast("Category created.".to_owned(), true, cx);
    }

    pub(in crate::ui) fn duplicate_category_dialog(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !is_enabled() {
            DIALOG.with(|cell| *cell.borrow_mut() = None);
            return None;
        }
        let (editor, copy_permissions, error) = DIALOG.with(|cell| {
            cell.borrow()
                .as_ref()
                .map(|d| (d.editor.clone(), d.copy_permissions, d.error.clone()))
        })?;
        let valid = !editor.read(cx).text().trim().is_empty();

        let body = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .children(error.map(|err| {
                div()
                    .px(px(10.))
                    .py(px(8.))
                    .rounded(px(6.))
                    .bg(color("--background-feedback-critical"))
                    .text_size(px(13.))
                    .text_color(color("--text-feedback-critical"))
                    .child(err)
            }))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(
                        div()
                            .text_size(px(12.))
                            .font_weight(FontWeight(700.))
                            .text_color(color("--text-muted"))
                            .child("CATEGORY NAME"),
                    )
                    .child(
                        div()
                            .px(px(10.))
                            .py(px(8.))
                            .rounded(px(6.))
                            .border_1()
                            .border_color(color("--border-subtle"))
                            .bg(color("--input-background-default"))
                            .child(editor),
                    ),
            )
            .child(
                div()
                    .id("duplicate-category-copy-perms")
                    .cursor_pointer()
                    .on_click(cx.listener(|_, _, _, cx| {
                        DIALOG.with(|cell| {
                            if let Some(d) = cell.borrow_mut().as_mut() {
                                d.copy_permissions = !d.copy_permissions;
                            }
                        });
                        cx.notify();
                    }))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .flex_1()
                            .child(
                                div()
                                    .text_size(px(15.))
                                    .font_weight(FontWeight(500.))
                                    .text_color(color("--text-strong"))
                                    .child("Copy Permissions"),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .line_height(px(16.))
                                    .text_color(color("--text-muted"))
                                    .child("Copy the original category's permissions to the new category."),
                            ),
                    )
                    .child(switch(copy_permissions)),
            );

        Some(modal::render(
            modal::Spec {
                id: "duplicate-category-modal",
                title: "Duplicate Category".into(),
                subtitle: None,
                body: Some(body.into_any_element()),
                buttons: vec![
                    modal::button("dup-cat-cancel", "Cancel", Tone::Secondary, |_, _, cx| {
                        close();
                        cx.notify();
                    }),
                    modal::button(
                        "dup-cat-create",
                        "Create Category",
                        if valid {
                            Tone::Primary
                        } else {
                            Tone::PrimaryDisabled
                        },
                        |this, _, cx| {
                            this.submit_duplicate_category(cx);
                        },
                    ),
                ],
                close: Box::new(|_, _, cx| {
                    close();
                    cx.notify();
                }),
            },
            cx,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dc_state::permissions::Overwrite;

    #[test]
    fn duplicate_body_clones_or_clears_overwrites() {
        let ow = vec![Overwrite {
            id: 10,
            kind: 0,
            allow: 1024,
            deny: 2048,
        }];
        let with_perms = duplicate_body("  Staff Copy ", &ow, true);
        assert_eq!(with_perms["name"], "Staff Copy");
        assert_eq!(with_perms["type"], 4);
        assert_eq!(with_perms["permission_overwrites"][0]["allow"], "1024");

        let without_perms = duplicate_body("Staff Copy", &ow, false);
        assert_eq!(without_perms["permission_overwrites"], json!([]));
    }
}
