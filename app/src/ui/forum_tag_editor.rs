//! Forum Tag Editor modal (module 950989 + 919577 + 336541).
//!
//! Create or edit a forum channel tag:
//! - Title `/jubeD` ("Create Tag") or `zeVg5d` ("Edit Tag"), subtitle `3v8kZH` (max 20 chars).
//! - Tag name field (`5vpeb4` placeholder) with emoji badge + trailing reset button (`o8lsHe`).
//! - Checkbox `rMH+rt` ("Only allow moderators to apply tag").
//! - Footer: left `huYSMr` ("Remove Tag", edit mode only), right `ETE/oC` ("Cancel") & `R3BPH+` ("Save").
//! - REST (`919577`):
//!   - Create: `POST /channels/{channelId}/tags`
//!   - Update: `PUT /channels/{channelId}/tags/{tagId}`
//!   - Delete: `DELETE /channels/{channelId}/tags/{tagId}`

use super::{Root, color, editor_style, icon};
use crate::editor::{Editor, EditorEvent};
use crate::net::Request;
use dc_state::Id;
use gpui::{
    AnyElement, Context, Entity, FontWeight, IntoElement, ObjectFit, SharedString, Subscription,
    div, img, prelude::*, px, rgba,
};
use serde_json::{Value, json};

pub(super) const TAG_SAVE_KEY: &str = "forum-tag-editor:save";
pub(super) const TAG_DELETE_KEY: &str = "forum-tag-editor:delete";

const MAX_TAG_LEN: usize = 20;

pub(super) struct ForumTagEditorModal {
    pub channel_id: Id,
    pub tag_id: Option<String>,
    pub name: String,
    pub initial_name: String,
    pub name_editor: Entity<Editor>,
    pub _name_sub: Subscription,
    pub emoji_id: Option<String>,
    pub initial_emoji_id: Option<String>,
    pub emoji_name: Option<String>,
    pub initial_emoji: Option<String>,
    pub moderated: bool,
    pub initial_moderated: bool,
    pub busy: bool,
    pub error: Option<String>,
}

/// Builds the JSON payload for `POST /channels/{id}/tags` and `PUT /channels/{id}/tags/{tagId}`.
pub fn tag_payload(
    name: &str,
    emoji_id: Option<&str>,
    emoji_name: Option<&str>,
    moderated: bool,
) -> Value {
    let trimmed: String = name.trim().chars().take(MAX_TAG_LEN).collect();
    if let Some(eid) = emoji_id {
        json!({
            "name": trimmed,
            "emoji_id": eid,
            "moderated": moderated,
        })
    } else {
        json!({
            "name": trimmed,
            "emoji_id": Value::Null,
            "emoji_name": emoji_name,
            "moderated": moderated,
        })
    }
}

/// Maps tag save/delete failure responses (`919577`: `T8sBLJ`, `0ZkNDU`, `aHt1Bd`, `imcb5u`).
pub fn tag_error_message(is_delete: bool, body: &Value) -> String {
    if let Some(msg) = body["message"].as_str()
        && !msg.is_empty()
    {
        return msg.to_owned();
    }
    if body["code"].as_u64() == Some(50035) {
        return dc_intl::t("aHt1Bd").to_owned();
    }
    if is_delete {
        dc_intl::t("0ZkNDU").to_owned()
    } else {
        dc_intl::t("T8sBLJ").to_owned()
    }
}

impl Root {
    /// Closes the Forum Tag Editor modal and any attached tag emoji picker.
    pub(super) fn close_forum_tag_editor_if_open(&mut self) -> bool {
        if self.forum_tag_editor.take().is_some() {
            if self
                .picker
                .as_ref()
                .is_some_and(|p| p.target == super::picker::Target::ForumTagEmoji)
            {
                self.picker = None;
            }
            true
        } else {
            false
        }
    }

    pub(super) fn close_forum_tag_editor(&mut self, cx: &mut Context<Self>) {
        if self.close_forum_tag_editor_if_open() {
            cx.notify();
        }
    }

    /// Updates the selected emoji from the emoji picker (`950989`).
    pub(super) fn set_forum_tag_emoji(
        &mut self,
        emoji_id: Option<String>,
        emoji_name: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if let Some(eid) = emoji_id.as_deref() {
            self.request_image(
                format!("custom:{eid}"),
                format!("https://cdn.discordapp.com/emojis/{eid}.webp?size=32"),
            );
        }
        if let Some(modal) = self.forum_tag_editor.as_mut() {
            modal.emoji_id = emoji_id;
            modal.emoji_name = emoji_name;
            modal.error = None;
            cx.notify();
        }
    }

    fn submit_forum_tag_editor(&mut self, cx: &mut Context<Self>) {
        let Some(m) = self.forum_tag_editor.as_mut() else {
            return;
        };
        let is_edit = m.tag_id.is_some();
        let dirty = m.name != m.initial_name
            || m.emoji_id != m.initial_emoji_id
            || m.emoji_name != m.initial_emoji
            || m.moderated != m.initial_moderated;
        if m.busy || m.name.trim().is_empty() || (is_edit && !dirty) {
            return;
        }
        m.busy = true;
        m.error = None;
        let body = tag_payload(
            &m.name,
            m.emoji_id.as_deref(),
            m.emoji_name.as_deref(),
            m.moderated,
        );
        let (method, route) = match m.tag_id.as_deref() {
            Some(tid) => (
                reqwest::Method::PUT,
                format!("/channels/{}/tags/{tid}", m.channel_id),
            ),
            None => (
                reqwest::Method::POST,
                format!("/channels/{}/tags", m.channel_id),
            ),
        };
        let _ = self.requests.send(Request::Rest {
            key: Some(TAG_SAVE_KEY.to_owned()),
            method,
            route,
            body: Some(body),
        });
        cx.notify();
    }

    /// Opens the Create Tag or Edit Tag modal (module `950989`).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn open_forum_tag_editor(
        &mut self,
        channel_id: Id,
        tag_id: Option<String>,
        name: String,
        emoji_id: Option<String>,
        emoji_name: Option<String>,
        moderated: bool,
        cx: &mut Context<Self>,
    ) {
        if let Some(eid) = emoji_id.as_deref() {
            self.request_image(
                format!("custom:{eid}"),
                format!("https://cdn.discordapp.com/emojis/{eid}.webp?size=32"),
            );
        }
        let clamped_name: String = name.chars().take(MAX_TAG_LEN).collect();
        let name_editor = cx.new(|cx| {
            let mut editor = Editor::new(editor_style(), cx);
            editor.set_single_line(true);
            editor.set_keeps_text(true);
            editor.set_max_utf16(MAX_TAG_LEN);
            editor.set_placeholder(dc_intl::t("5vpeb4").to_owned());
            editor.set_text(&clamped_name);
            editor
        });
        let name_sub = cx.subscribe(&name_editor, |this, editor, event: &EditorEvent, cx| {
            let Some(modal) = this
                .forum_tag_editor
                .as_mut()
                .filter(|modal| modal.name_editor.entity_id() == editor.entity_id())
            else {
                return;
            };
            match event {
                // The editor keeps its buffer on Enter and emits an empty Submit payload.
                EditorEvent::Edited | EditorEvent::Submit(_) => {
                    modal.name = editor.read(cx).text().chars().take(MAX_TAG_LEN).collect();
                    modal.error = None;
                    if matches!(event, EditorEvent::Submit(_)) {
                        this.submit_forum_tag_editor(cx);
                    }
                    cx.notify();
                }
                EditorEvent::Cancel => {
                    this.close_forum_tag_editor(cx);
                }
            }
        });
        self.forum_tag_editor = Some(ForumTagEditorModal {
            channel_id,
            tag_id,
            initial_name: clamped_name.clone(),
            name: clamped_name,
            name_editor,
            _name_sub: name_sub,
            initial_emoji_id: emoji_id.clone(),
            emoji_id,
            initial_emoji: emoji_name.clone(),
            emoji_name,
            moderated,
            initial_moderated: moderated,
            busy: false,
            error: None,
        });
        cx.notify();
    }

    /// Handles `POST`/`PUT`/`DELETE /channels/{id}/tags` responses (`919577`).
    pub(super) fn handle_forum_tag_response(
        &mut self,
        key: &str,
        body: &Value,
        cx: &mut Context<Self>,
    ) {
        let Some(modal) = self.forum_tag_editor.as_mut() else {
            return;
        };
        modal.busy = false;
        let is_delete = key == TAG_DELETE_KEY;
        let (ok, inner) = super::unwrap_rest_response(body);
        if !ok {
            modal.error = Some(tag_error_message(is_delete, inner));
            cx.notify();
        } else {
            self.close_forum_tag_editor(cx);
        }
    }

    /// Renders module `950989` Create/Edit Forum Tag modal.
    pub(super) fn forum_tag_editor_layer(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let modal = self.forum_tag_editor.as_ref()?;
        let is_edit = modal.tag_id.is_some();
        let dirty = modal.name != modal.initial_name
            || modal.emoji_id != modal.initial_emoji_id
            || modal.emoji_name != modal.initial_emoji
            || modal.moderated != modal.initial_moderated;
        let can_save = !modal.busy && !modal.name.trim().is_empty() && (!is_edit || dirty);
        let has_clearable =
            !modal.name.is_empty() || modal.emoji_id.is_some() || modal.emoji_name.is_some();
        let moderated = modal.moderated;
        let _extra_key = dc_intl::t("imcb5u");

        let custom_emoji_img = modal
            .emoji_id
            .as_deref()
            .and_then(|eid| self.images.get(&format!("custom:{eid}")).cloned());
        let emoji_btn_content: AnyElement = if let Some(picture) = custom_emoji_img {
            img(picture)
                .size(px(18.))
                .object_fit(ObjectFit::Contain)
                .into_any_element()
        } else if modal.emoji_id.is_none()
            && let Some(em) = modal.emoji_name.as_ref().filter(|s| !s.is_empty())
        {
            SharedString::from(em.clone()).into_any_element()
        } else {
            icon("pm_emoji", 16., "--icon-subtle").into_any_element()
        };

        let card = div()
            .id("forum-tag-editor-modal")
            .w(px(460.))
            .rounded(px(12.))
            .bg(color("--background-surface-high"))
            .border_1()
            .border_color(color("--border-subtle"))
            .overflow_hidden()
            .flex()
            .flex_col()
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .p(px(24.))
                    .flex()
                    .flex_col()
                    .gap(px(16.))
                    // Header: `/jubeD` Create Tag or `zeVg5d` Edit Tag + `3v8kZH` subtitle
                    .child(
                        div()
                            .flex()
                            .items_start()
                            .justify_between()
                            .gap(px(12.))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap(px(4.))
                                    .child(
                                        div()
                                            .text_size(px(20.))
                                            .font_weight(FontWeight(700.))
                                            .text_color(color("--text-strong"))
                                            .child(dc_intl::t(if is_edit {
                                                "zeVg5d"
                                            } else {
                                                "/jubeD"
                                            })),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(14.))
                                            .line_height(px(20.))
                                            .text_color(color("--text-muted"))
                                            .child(dc_intl::t("3v8kZH")),
                                    ),
                            )
                            .child(
                                div()
                                    .id("forum-tag-editor-close")
                                    .size(px(28.))
                                    .flex_none()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.close_forum_tag_editor(cx);
                                    }))
                                    .child(icon("modal_close", 16., "--icon-subtle")),
                            ),
                    )
                    // Error banner
                    .when_some(modal.error.clone(), |col, err| {
                        col.child(
                            div()
                                .p(px(10.))
                                .rounded(px(6.))
                                .bg(rgba(0xda373c22))
                                .border_1()
                                .border_color(color("--status-danger"))
                                .text_size(px(13.))
                                .text_color(color("--text-feedback-critical"))
                                .child(SharedString::from(err)),
                        )
                    })
                    // Tag name + emoji + clear row (`5vpeb4` placeholder, `o8lsHe` reset)
                    .child(
                        div()
                            .h(px(42.))
                            .px(px(10.))
                            .rounded(px(8.))
                            .bg(color("--background-base-lowest"))
                            .border_1()
                            .border_color(color("--border-subtle"))
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                div()
                                    .id("forum-tag-emoji-btn")
                                    .size(px(26.))
                                    .flex_none()
                                    .rounded(px(6.))
                                    .bg(color("--background-base-lower"))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(px(15.))
                                    .on_click(cx.listener(
                                        |this, event: &gpui::ClickEvent, window, cx| {
                                            this.open_picker(
                                                super::picker::Target::ForumTagEmoji,
                                                event.position(),
                                                window,
                                                cx,
                                            );
                                            cx.stop_propagation();
                                        },
                                    ))
                                    .child(emoji_btn_content),
                            )
                            .child(div().flex_1().min_w_0().child(modal.name_editor.clone()))
                            .when(has_clearable, |row| {
                                row.child(
                                    div()
                                        .id("forum-tag-clear")
                                        .aria_label(dc_intl::t("o8lsHe"))
                                        .size(px(24.))
                                        .flex_none()
                                        .cursor_pointer()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            let editor = this
                                                .forum_tag_editor
                                                .as_ref()
                                                .map(|m| m.name_editor.clone());
                                            if let Some(editor) = editor {
                                                editor.update(cx, |e, _| e.set_text(""));
                                            }
                                            if let Some(m) = this.forum_tag_editor.as_mut() {
                                                m.name.clear();
                                                m.emoji_id = None;
                                                m.emoji_name = None;
                                                m.error = None;
                                                cx.notify();
                                            }
                                        }))
                                        .child(icon("modal_close", 14., "--icon-subtle")),
                                )
                            }),
                    )
                    // Checkbox: `rMH+rt` "Only allow moderators to apply tag"
                    .child(
                        div()
                            .id("forum-tag-moderated-toggle")
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(m) = this.forum_tag_editor.as_mut() {
                                    m.moderated = !m.moderated;
                                    cx.notify();
                                }
                            }))
                            .child(
                                div()
                                    .size(px(20.))
                                    .flex_none()
                                    .rounded(px(5.))
                                    .border_1()
                                    .border_color(if moderated {
                                        color("--control-primary-background-default")
                                    } else {
                                        color("--border-subtle")
                                    })
                                    .bg(if moderated {
                                        color("--control-primary-background-default")
                                    } else {
                                        color("--background-base-lowest")
                                    })
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .when(moderated, |b| {
                                        b.child(icon("checkbox_check", 14., "--white"))
                                    }),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(px(14.))
                                    .text_color(color("--text-default"))
                                    .child(dc_intl::t("rMH+rt")),
                            ),
                    ),
            )
            // Footer: left `huYSMr` Remove Tag (edit mode), right `ETE/oC` Cancel + `R3BPH+` Save
            .child(
                div()
                    .px(px(24.))
                    .py(px(16.))
                    .bg(color("--background-base-lower"))
                    .border_t_1()
                    .border_color(color("--border-subtle"))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(div().when(is_edit, |slot| {
                        slot.child(
                            div()
                                .id("forum-tag-remove")
                                .h(px(36.))
                                .px(px(14.))
                                .rounded(px(8.))
                                .bg(rgba(0xda373c22))
                                .border_1()
                                .border_color(color("--status-danger"))
                                .cursor_pointer()
                                .flex()
                                .items_center()
                                .text_size(px(14.))
                                .font_weight(FontWeight(600.))
                                .text_color(color("--text-feedback-critical"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if let Some(m) = this.forum_tag_editor.as_mut()
                                        && let Some(tid) = m.tag_id.clone()
                                    {
                                        let cid = m.channel_id;
                                        m.busy = true;
                                        let _ = this.requests.send(Request::Rest {
                                            key: Some(TAG_DELETE_KEY.to_owned()),
                                            method: reqwest::Method::DELETE,
                                            route: format!("/channels/{cid}/tags/{tid}"),
                                            body: None,
                                        });
                                        cx.notify();
                                    }
                                }))
                                .child(dc_intl::t("huYSMr")),
                        )
                    }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .child(
                                div()
                                    .id("forum-tag-cancel")
                                    .h(px(36.))
                                    .px(px(14.))
                                    .rounded(px(8.))
                                    .bg(color("--control-secondary-background-default"))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .text_size(px(14.))
                                    .text_color(color("--control-secondary-text-default"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.close_forum_tag_editor(cx);
                                    }))
                                    .child(dc_intl::t("ETE/oC")),
                            )
                            .child(
                                div()
                                    .id("forum-tag-save")
                                    .h(px(36.))
                                    .px(px(18.))
                                    .rounded(px(8.))
                                    .bg(color("--control-primary-background-default"))
                                    .when(can_save, |s| s.cursor_pointer())
                                    .when(!can_save, |s| s.opacity(0.5))
                                    .flex()
                                    .items_center()
                                    .text_size(px(14.))
                                    .font_weight(FontWeight(600.))
                                    .text_color(color("--white"))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.submit_forum_tag_editor(cx);
                                    }))
                                    .child(dc_intl::t("R3BPH+")),
                            ),
                    ),
            );

        Some(
            gpui::deferred(
                div()
                    .id("forum-tag-editor-backdrop")
                    .occlude()
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .bg(rgba(0x000000b3))
                    .flex()
                    .items_center()
                    .justify_center()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.close_forum_tag_editor(cx);
                    }))
                    .child(card),
            )
            .with_priority(6)
            .into_any_element(),
        )
    }

    /// Capture helper: `forum-tag-editor [create|edit|close]`.
    #[cfg(feature = "capture")]
    pub(crate) fn script_forum_tag_editor(&mut self, mode: &str, cx: &mut Context<Self>) -> String {
        match mode.trim() {
            "edit" => {
                self.open_forum_tag_editor(
                    100,
                    Some("tag_42".into()),
                    "Bug Report".into(),
                    None,
                    Some("🐛".into()),
                    true,
                    cx,
                );
                if let Some(m) = self.forum_tag_editor.as_mut() {
                    m.initial_name = "Bug".into();
                }
                cx.notify();
                "forum-tag-editor: edit".into()
            }
            "close" => {
                self.close_forum_tag_editor(cx);
                "forum-tag-editor: closed".into()
            }
            _ => {
                self.open_forum_tag_editor(100, None, String::new(), None, None, false, cx);
                "forum-tag-editor: create".into()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "capture")]
    #[test]
    fn enter_keeps_the_tag_name_for_create_rename_and_retry() {
        std::thread::Builder::new()
            .stack_size(128 << 20)
            .spawn(check_enter)
            .unwrap()
            .join()
            .unwrap();
    }

    #[cfg(feature = "capture")]
    fn check_enter() {
        let mut app = gpui::TestAppContext::single();
        let (requests, mut queue) = crate::net::request_channel();
        let (updates, _) = tokio::sync::mpsc::unbounded_channel();
        let (root, cx) = app.add_window_view(|_, cx| Root::new(requests, updates, cx));
        for (id, name, method, route) in [
            (None, "New tag", reqwest::Method::POST, "/channels/7/tags"),
            (
                Some("81"),
                "Renamed",
                reqwest::Method::PUT,
                "/channels/7/tags/81",
            ),
        ] {
            let field = root.update(cx, |root, cx| {
                root.open_forum_tag_editor(
                    7,
                    id.map(str::to_owned),
                    "Old".to_owned(),
                    None,
                    None,
                    false,
                    cx,
                );
                root.forum_tag_editor.as_ref().unwrap().name_editor.clone()
            });
            for attempt in 0..2 {
                field.update(cx, |field, cx| {
                    if attempt == 0 {
                        field.set_text(name);
                    }
                    field.submit(cx);
                });
                cx.run_until_parked();
                let mut sent = 0;
                while let Some(request) = queue.try_recv() {
                    if let Request::Rest {
                        key: Some(key),
                        method: actual,
                        route: target,
                        body: Some(body),
                    } = request
                        && key == TAG_SAVE_KEY
                    {
                        sent += 1;
                        assert_eq!(actual, method);
                        assert_eq!(target, route);
                        assert_eq!(body["name"], name);
                    }
                }
                assert_eq!(sent, 1);
                root.update(cx, |root, cx| {
                    let modal = root.forum_tag_editor.as_ref().unwrap();
                    assert_eq!(modal.name, name);
                    assert_eq!(field.read(cx).text(), name);
                    let reply =
                        serde_json::json!({"ok":attempt==1,"body":{"message":"Please retry"}});
                    root.handle_forum_tag_response(TAG_SAVE_KEY, &reply, cx);
                    assert_eq!(root.forum_tag_editor.is_none(), attempt == 1);
                });
            }
        }
        app.update(|cx| cx.quit());
        app.run_until_parked();
    }

    #[test]
    fn builds_tag_payload_with_max_20_chars_and_emoji_rules() {
        let p = tag_payload(
            "  A very long forum tag name exceeding twenty chars  ",
            None,
            Some("🔥"),
            true,
        );
        assert_eq!(p["name"].as_str().unwrap().chars().count(), 20);
        assert_eq!(p["emoji_name"], "🔥");
        assert_eq!(p["moderated"], true);

        let custom = tag_payload("Guides", Some("12345"), Some("ignored"), false);
        assert_eq!(custom["emoji_id"], "12345");
        assert!(custom.get("emoji_name").is_none());
    }

    #[test]
    fn maps_unwrapped_rest_tag_errors_for_save_and_delete() {
        let env_validation = json!({
            "ok": false,
            "status": 400,
            "body": {"code": 50035}
        });
        let (ok, inner) = super::super::unwrap_rest_response(&env_validation);
        assert!(!ok);
        assert_eq!(tag_error_message(false, inner), dc_intl::t("aHt1Bd"));

        let env_forbidden = json!({
            "ok": false,
            "status": 403,
            "body": {"code": 50013, "message": "Missing Permissions"}
        });
        let (ok, inner) = super::super::unwrap_rest_response(&env_forbidden);
        assert!(!ok);
        assert_eq!(tag_error_message(true, inner), "Missing Permissions");

        let env_transport = json!({
            "ok": false,
            "status": 0,
            "body": null
        });
        let (ok, inner) = super::super::unwrap_rest_response(&env_transport);
        assert!(!ok);
        assert_eq!(tag_error_message(false, inner), dc_intl::t("T8sBLJ"));
        assert_eq!(tag_error_message(true, inner), dc_intl::t("0ZkNDU"));
    }
}
