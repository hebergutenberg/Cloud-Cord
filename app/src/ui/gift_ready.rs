//! Gift Ready / post-purchase gift delivery modal (module 998035).
//!
//! Renders every state of `ec` / `er` / `ed` of module 998035:
//! - Single-recipient and bulk (`giftCount > 1` with `{numMembers} of {maxMemberLimit}`) friend selector (`Gift Recipient`,
//!   `Type your friend's name`, `Send Now`) backed by real DM channel creation & message delivery,
//! - Sent confirmation (`Your gift has been sent to`), delivery error (`Uh-oh! Something went wrong!`), and ready state
//!   (`Gift ready for delivery`),
//! - All 4 generosity summaries (month/year x sent/unsent) and lost-delivery fallback (`qB8aya`),
//! - Private Gift Link copy bar (`Private Gift Link`, Streamer Mode redaction `Gift code hidden. Use copy button.`,
//!   `Copy` / `Copied!` / `Failed`), 48-hour expiry disclaimer (`QWKUpn`), DM delivery hint / error (`8/N3v3` / `jo5Vbl`),
//!   and `View DM` / `Next` progression buttons (`PDTjLN`).

use super::discover::text;
use super::{Root, color, icon};
use crate::editor::{Editor, EditorEvent};
use crate::net::Request;
use dc_intl::Arg;
use dc_state::Id;
use gpui::{
    AnyElement, Context, Entity, IntoElement, ScrollHandle, SharedString, Subscription, deferred,
    div, img, prelude::*, px, rgba,
};
use serde_json::{Value, json};
use std::borrow::Cow;
use std::collections::HashSet;

pub(in crate::ui) const GIFT_READY_OPEN_DM_PREFIX: &str = "gift-ready:open-dm:";
pub(in crate::ui) const GIFT_READY_SEND_PREFIX: &str = "gift-ready:send:";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GiftInterval {
    Month,
    Year,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(not(feature = "capture"), allow(dead_code))]
pub enum CopyMode {
    #[default]
    Default,
    Success,
    Error,
}

/// Open state for the Gift Ready delivery modal (module 998035).
pub struct GiftReadyModal {
    pub gift_code: String,
    pub sku_name: String,
    pub interval: GiftInterval,
    pub interval_count: u64,
    pub gift_count: usize,
    pub selected_recipients: Vec<(Id, String)>,
    pub sent_to_id: Option<Id>,
    pub sent_to_name: Option<String>,
    pub sending: bool,
    pub pending_dm_targets: Vec<(Id, String)>,
    pub search_editor: Option<Entity<Editor>>,
    pub search_sub: Option<Subscription>,
    pub picker_scroll: ScrollHandle,
    pub delivery_error: bool,
    pub message_send_error: bool,
    pub copy_mode: CopyMode,
    pub show_next_cta: bool,
    pub picker_open: bool,
}

impl GiftReadyModal {
    pub fn for_gift(
        gift_code: Option<String>,
        sku_name: String,
        interval: GiftInterval,
        interval_count: u64,
        recipient: Option<(Id, String)>,
        already_sent: bool,
    ) -> Self {
        let code = gift_code.unwrap_or_default();
        let sent = already_sent && recipient.is_some();
        let sent_to_id = if sent {
            recipient.as_ref().map(|(id, _)| *id)
        } else {
            None
        };
        let sent_to_name = if sent {
            recipient.as_ref().map(|(_, name)| name.clone())
        } else {
            None
        };
        let selected_recipients = if !sent {
            recipient.into_iter().collect()
        } else {
            Vec::new()
        };
        Self {
            gift_code: code,
            sku_name,
            interval,
            interval_count: interval_count.max(1),
            gift_count: 1,
            selected_recipients,
            sent_to_id,
            sent_to_name,
            sending: false,
            pending_dm_targets: Vec::new(),
            search_editor: None,
            search_sub: None,
            picker_scroll: ScrollHandle::new(),
            delivery_error: false,
            message_send_error: false,
            copy_mode: CopyMode::Default,
            show_next_cta: true,
            picker_open: false,
        }
    }

    #[cfg(any(test, feature = "capture"))]
    pub fn demo(mode: &str) -> Self {
        match mode.trim() {
            "sent" => Self {
                gift_code: "AbCdEfGh1234".to_owned(),
                sku_name: "Nitro".to_owned(),
                interval: GiftInterval::Month,
                interval_count: 1,
                gift_count: 1,
                selected_recipients: Vec::new(),
                sent_to_id: None,
                sent_to_name: Some("lorean xavier".to_owned()),
                sending: false,
                pending_dm_targets: Vec::new(),
                search_editor: None,
                search_sub: None,
                picker_scroll: ScrollHandle::new(),
                delivery_error: false,
                message_send_error: false,
                copy_mode: CopyMode::Default,
                show_next_cta: true,
                picker_open: false,
            },
            "bulk" => Self {
                gift_code: "AbCdEfGh1234".to_owned(),
                sku_name: "Nitro".to_owned(),
                interval: GiftInterval::Year,
                interval_count: 1,
                gift_count: 3,
                selected_recipients: vec![(1, "Wren".to_owned())],
                sent_to_id: None,
                sent_to_name: None,
                sending: false,
                pending_dm_targets: Vec::new(),
                search_editor: None,
                search_sub: None,
                picker_scroll: ScrollHandle::new(),
                delivery_error: false,
                message_send_error: false,
                copy_mode: CopyMode::Default,
                show_next_cta: false,
                picker_open: false,
            },
            "error" => Self {
                gift_code: "AbCdEfGh1234".to_owned(),
                sku_name: "Nitro".to_owned(),
                interval: GiftInterval::Month,
                interval_count: 1,
                gift_count: 1,
                selected_recipients: Vec::new(),
                sent_to_id: None,
                sent_to_name: None,
                sending: false,
                pending_dm_targets: Vec::new(),
                search_editor: None,
                search_sub: None,
                picker_scroll: ScrollHandle::new(),
                delivery_error: true,
                message_send_error: true,
                copy_mode: CopyMode::Error,
                show_next_cta: false,
                picker_open: false,
            },
            _ => Self {
                gift_code: "AbCdEfGh1234".to_owned(),
                sku_name: "Nitro".to_owned(),
                interval: GiftInterval::Month,
                interval_count: 1,
                gift_count: 1,
                selected_recipients: Vec::new(),
                sent_to_id: None,
                sent_to_name: None,
                sending: false,
                pending_dm_targets: Vec::new(),
                search_editor: None,
                search_sub: None,
                picker_scroll: ScrollHandle::new(),
                delivery_error: false,
                message_send_error: false,
                copy_mode: CopyMode::Default,
                show_next_cta: false,
                picker_open: false,
            },
        }
    }
}

/// Heading text (`ec` of module 998035).
pub fn gift_ready_heading(modal: &GiftReadyModal) -> &'static str {
    if modal.sent_to_name.is_some() && !modal.delivery_error {
        dc_intl::t("zOmK9N")
    } else if modal.delivery_error {
        dc_intl::t("d1lrmU")
    } else {
        dc_intl::t("/s1xR7")
    }
}

/// Generosity body copy (`$` of module 998035: `qB8aya`, `4ZJ+7Z`, `P+z55d`, `p0pZXP`, `bXqk3o`).
pub fn gift_ready_body(modal: &GiftReadyModal) -> String {
    if modal.delivery_error {
        return dc_intl::t("qB8aya").to_owned();
    }
    let sent = modal.sent_to_name.is_some();
    let key = match (modal.interval, sent) {
        (GiftInterval::Month, true) => "4ZJ+7Z",
        (GiftInterval::Month, false) => "P+z55d",
        (GiftInterval::Year, true) => "p0pZXP",
        (GiftInterval::Year, false) => "bXqk3o",
    };
    dc_intl::format(
        key,
        &[
            ("skuName", Arg::Str(Cow::Borrowed(&modal.sku_name))),
            ("intervalCount", Arg::Num(modal.interval_count as f64)),
        ],
    )
}

/// Copy button label (`J` of module 998035: `XVvPjU`, `i4GM3L`, `OpuAlK`).
pub fn gift_copy_label(mode: CopyMode) -> &'static str {
    match mode {
        CopyMode::Success => dc_intl::t("XVvPjU"),
        CopyMode::Error => dc_intl::t("i4GM3L"),
        CopyMode::Default => dc_intl::t("OpuAlK"),
    }
}

impl Root {
    #[cfg(feature = "capture")]
    pub(crate) fn script_gift_ready(&mut self, arg: &str, cx: &mut Context<Self>) -> String {
        self.gift_ready_modal = Some(GiftReadyModal::demo(arg));
        cx.notify();
        format!("gift-ready: mode={}", arg.trim())
    }

    fn ensure_gift_ready_search_editor(&mut self, cx: &mut Context<Self>) -> Option<Entity<Editor>> {
        if let Some(existing) = self
            .gift_ready_modal
            .as_ref()
            .and_then(|m| m.search_editor.clone())
        {
            return Some(existing);
        }
        let editor = cx.new(|cx| {
            let mut editor = Editor::new(super::editor_style(), cx);
            editor.set_single_line(true);
            editor.set_placeholder(dc_intl::t("J019jZ").to_owned());
            editor.set_reports_all_edits(true);
            editor
        });
        let sub = cx.subscribe(&editor, |this, _, event: &EditorEvent, cx| match event {
            EditorEvent::Edited => cx.notify(),
            EditorEvent::Cancel => {
                if let Some(m) = this.gift_ready_modal.as_mut() {
                    m.picker_open = false;
                }
                cx.notify();
            }
            EditorEvent::Submit(_) => {}
        });
        if let Some(m) = self.gift_ready_modal.as_mut() {
            m.search_editor = Some(editor.clone());
            m.search_sub = Some(sub);
            Some(editor)
        } else {
            None
        }
    }

    fn send_gift_ready_dm(&mut self, cx: &mut Context<Self>) {
        let (gift_code, targets) = {
            let Some(m) = self.gift_ready_modal.as_mut() else {
                return;
            };
            if m.sending
                || m.gift_code.is_empty()
                || m.selected_recipients.is_empty()
                || m.selected_recipients.len() > m.gift_count
            {
                return;
            }
            m.sending = true;
            m.message_send_error = false;
            m.delivery_error = false;
            m.picker_open = false;
            m.pending_dm_targets = m.selected_recipients.clone();
            (m.gift_code.clone(), m.selected_recipients.clone())
        };
        let gift_url = format!("https://discord.gift/{gift_code}");
        for (uid, _) in targets {
            let existing_dm = self
                .stores
                .private_channels
                .iter()
                .find(|dm| dm.kind == 1 && dm.recipients == [uid])
                .map(|dm| dm.id);
            if let Some(channel_id) = existing_dm {
                let _ = self.requests.send(Request::Rest {
                    key: Some(format!("{GIFT_READY_SEND_PREFIX}{uid}")),
                    method: reqwest::Method::POST,
                    route: format!("/channels/{channel_id}/messages"),
                    body: Some(json!({ "content": gift_url })),
                });
            } else {
                let _ = self.requests.send(Request::Rest {
                    key: Some(format!("{GIFT_READY_OPEN_DM_PREFIX}{uid}")),
                    method: reqwest::Method::POST,
                    route: "/users/@me/channels".to_owned(),
                    body: Some(json!({ "recipients": [uid.to_string()] })),
                });
            }
        }
        cx.notify();
    }

    /// Handles `gift-ready:*` DM open/send REST answers.
    pub(in crate::ui) fn handle_gift_ready_response(
        &mut self,
        key: &str,
        body: &Value,
        cx: &mut Context<Self>,
    ) -> bool {
        if let Some(uid_str) = key.strip_prefix(GIFT_READY_OPEN_DM_PREFIX) {
            let Ok(uid) = uid_str.parse::<Id>() else {
                return true;
            };
            let (ok, inner) = super::unwrap_rest_response(body);
            let channel_id = inner["id"]
                .as_str()
                .and_then(|s| s.parse::<Id>().ok())
                .or_else(|| inner["id"].as_u64());
            let gift_code = self
                .gift_ready_modal
                .as_ref()
                .map(|m| m.gift_code.clone())
                .unwrap_or_default();
            if ok && !gift_code.is_empty()
                && let Some(ch_id) = channel_id
            {
                let gift_url = format!("https://discord.gift/{gift_code}");
                let _ = self.requests.send(Request::Rest {
                    key: Some(format!("{GIFT_READY_SEND_PREFIX}{uid}")),
                    method: reqwest::Method::POST,
                    route: format!("/channels/{ch_id}/messages"),
                    body: Some(json!({ "content": gift_url })),
                });
                return true;
            }
            if let Some(m) = self.gift_ready_modal.as_mut() {
                m.pending_dm_targets.retain(|(id, _)| *id != uid);
                if m.pending_dm_targets.is_empty() {
                    m.sending = false;
                }
                m.message_send_error = true;
            }
            cx.notify();
            return true;
        }
        if let Some(uid_str) = key.strip_prefix(GIFT_READY_SEND_PREFIX) {
            let Ok(uid) = uid_str.parse::<Id>() else {
                return true;
            };
            let (ok, _inner) = super::unwrap_rest_response(body);
            let mut sent_ok = false;
            if let Some(m) = self.gift_ready_modal.as_mut() {
                let name = m
                    .pending_dm_targets
                    .iter()
                    .find(|(id, _)| *id == uid)
                    .map(|(_, n)| n.clone())
                    .or_else(|| {
                        m.selected_recipients
                            .iter()
                            .find(|(id, _)| *id == uid)
                            .map(|(_, n)| n.clone())
                    });
                m.pending_dm_targets.retain(|(id, _)| *id != uid);
                if ok {
                    m.sent_to_id = Some(uid);
                    m.sent_to_name = name;
                    m.delivery_error = false;
                    m.message_send_error = false;
                    sent_ok = true;
                } else {
                    m.message_send_error = true;
                }
                if m.pending_dm_targets.is_empty() {
                    m.sending = false;
                }
            }
            if sent_ok {
                self.show_success_toast("Gift sent!".to_owned(), cx);
            }
            cx.notify();
            return true;
        }
        false
    }

    /// Renders the Gift Ready post-purchase delivery modal (module 998035).
    pub(super) fn gift_ready_overlay(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let modal = self.gift_ready_modal.as_ref()?;
        let heading = gift_ready_heading(modal);
        let body = gift_ready_body(modal);
        let copy_label = gift_copy_label(modal.copy_mode);
        let streamer_on = self.streamer_hides_personal();
        let gift_url = format!("https://discord.gift/{}", modal.gift_code);
        let link_display = if streamer_on {
            dc_intl::t("0RLn47").to_owned()
        } else {
            gift_url.clone()
        };
        let is_bulk = modal.gift_count > 1;
        let bulk_counter = dc_intl::format(
            "H55rqz",
            &[
                (
                    "numMembers",
                    Arg::Num(modal.selected_recipients.len() as f64),
                ),
                ("maxMemberLimit", Arg::Num(modal.gift_count as f64)),
            ],
        );
        let can_send = !modal.sending
            && !modal.gift_code.is_empty()
            && !modal.selected_recipients.is_empty()
            && modal.selected_recipients.len() <= modal.gift_count;

        let me_id = self.stores.current_user.as_ref().map(|u| u.id);
        let mut seen = HashSet::new();
        let mut candidates: Vec<&dc_state::User> = Vec::new();
        for user in self.stores.friends() {
            if !user.bot && Some(user.id) != me_id && seen.insert(user.id) {
                candidates.push(user);
            }
        }
        for dm in self.stores.pickable_private_channels() {
            if dm.kind == 1 && dm.recipients.len() == 1 {
                let uid = dm.recipients[0];
                if Some(uid) != me_id
                    && let Some(user) = self.stores.users.get(&uid)
                    && !user.bot
                    && seen.insert(user.id)
                {
                    candidates.push(user);
                }
            }
        }
        candidates.sort_by_key(|u| u.display_name().to_ascii_lowercase());

        let filter_query = modal
            .search_editor
            .as_ref()
            .map(|ed| ed.read(cx).text().trim().to_ascii_lowercase())
            .unwrap_or_default();
        struct FriendPickerRow {
            uid: Id,
            display: String,
            tag: String,
            pic: Option<std::sync::Arc<gpui::Image>>,
            initial: String,
        }
        let friend_rows: Vec<FriendPickerRow> = if modal.picker_open {
            candidates
                .into_iter()
                .filter(|u| {
                    filter_query.is_empty()
                        || u.display_name()
                            .to_ascii_lowercase()
                            .contains(&filter_query)
                        || u.username.to_ascii_lowercase().contains(&filter_query)
                })
                .map(|u| {
                    let (art_key, art_url) = super::avatar_source(u);
                    let pic = self.images.get(&art_key).cloned();
                    if pic.is_none() {
                        self.want_image(art_key, art_url, cx);
                    }
                    let display = u.display_name().to_owned();
                    let tag = format!("@{}", u.username);
                    let initial = display
                        .chars()
                        .next()
                        .unwrap_or('?')
                        .to_uppercase()
                        .to_string();
                    FriendPickerRow {
                        uid: u.id,
                        display,
                        tag,
                        pic,
                        initial,
                    }
                })
                .collect()
        } else {
            Vec::new()
        };

        let selected_summary = if modal.selected_recipients.is_empty() {
            String::new()
        } else {
            modal
                .selected_recipients
                .iter()
                .map(|(_, name)| name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        };

        let private_link_box = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(text(12., 16., 700., "--text-subtle").child(dc_intl::t("/dG4NA")))
            .child(
                div()
                    .w_full()
                    .h(px(40.))
                    .pl(px(12.))
                    .pr(px(6.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(color("--border-subtle"))
                    .bg(color("--background-base-lowest"))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .child(
                        text(
                            13.,
                            18.,
                            400.,
                            if streamer_on {
                                "--text-muted"
                            } else {
                                "--text-default"
                            },
                        )
                        .flex_1()
                        .min_w(px(0.))
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .child(link_display),
                    )
                    .child(
                        div()
                            .id("gift-ready-copy")
                            .flex_none()
                            .h(px(28.))
                            .px(px(12.))
                            .rounded(px(6.))
                            .bg(color(match modal.copy_mode {
                                CopyMode::Success => "--status-positive",
                                CopyMode::Error => "--text-feedback-critical",
                                CopyMode::Default => "--control-primary-background-default",
                            }))
                            .hover(|s| s.opacity(0.9))
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                                    gift_url.clone(),
                                ));
                                if let Some(m) = this.gift_ready_modal.as_mut() {
                                    m.copy_mode = CopyMode::Success;
                                }
                                cx.notify();
                            }))
                            .child(text(13., 16., 600., "--text-overlay-light").child(copy_label)),
                    ),
            )
            .child(text(12., 16., 400., "--text-muted").child(dc_intl::t("QWKUpn")));

        let search_editor = modal.search_editor.clone();
        let picker_scroll = modal.picker_scroll.clone();
        let send_btn_label = if modal.sending {
            "Sending..."
        } else {
            dc_intl::t("+EgwQn")
        };

        let recipient_picker = div()
            .relative()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(text(12., 16., 700., "--text-subtle").child(dc_intl::t("MJw05f")))
                    .when(is_bulk, |row| {
                        row.child(text(12., 16., 600., "--text-strong").child(bulk_counter))
                    }),
            )
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .id("gift-recipient-select")
                            .relative()
                            .flex_1()
                            .min_w(px(0.))
                            .h(px(38.))
                            .px(px(10.))
                            .rounded(px(8.))
                            .border_1()
                            .border_color(color(if modal.picker_open {
                                "--text-link"
                            } else {
                                "--border-subtle"
                            }))
                            .bg(color("--background-base-lowest"))
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .justify_between()
                            .on_click(cx.listener(|this, _, window, cx| {
                                cx.stop_propagation();
                                let opening = this
                                    .gift_ready_modal
                                    .as_ref()
                                    .is_some_and(|m| !m.picker_open);
                                if opening {
                                    let editor = this.ensure_gift_ready_search_editor(cx);
                                    if let Some(m) = this.gift_ready_modal.as_mut() {
                                        m.picker_open = true;
                                    }
                                    if let Some(ed) = editor {
                                        window.focus(
                                            &gpui::Focusable::focus_handle(ed.read(cx), cx),
                                            cx,
                                        );
                                    }
                                } else if let Some(m) = this.gift_ready_modal.as_mut() {
                                    m.picker_open = false;
                                }
                                cx.notify();
                            }))
                            .child(
                                text(
                                    13.,
                                    18.,
                                    400.,
                                    if selected_summary.is_empty() {
                                        "--text-muted"
                                    } else {
                                        "--text-default"
                                    },
                                )
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .child(if selected_summary.is_empty() {
                                    dc_intl::t("J019jZ").to_owned()
                                } else {
                                    selected_summary
                                }),
                            )
                            .child(icon("automod_chevron_down", 14., "--text-muted"))
                            .child(self.anchor_probe("gift-recipient-select"))
                            .when(modal.picker_open, |trigger| {
                                trigger.child(
                                    deferred(
                                        div()
                                            .id("gift-friend-list")
                                            .occlude()
                                            .absolute()
                                            .left(px(-1.))
                                            .right(px(-1.))
                                            .top(px(41.))
                                            .p(px(6.))
                                            .rounded(px(8.))
                                            .border_1()
                                            .border_color(color("--border-subtle"))
                                            .bg(color("--background-surface-highest"))
                                            .shadow(vec![super::shadow_high()])
                                            .flex()
                                            .flex_col()
                                            .gap(px(4.))
                                            .on_click(|_, _, cx| cx.stop_propagation())
                                            .on_mouse_down_out(cx.listener(
                                                |this, event: &gpui::MouseDownEvent, _, cx| {
                                                    let on_trigger = this
                                                        .tip_anchors
                                                        .borrow()
                                                        .get("gift-recipient-select")
                                                        .is_some_and(|field| {
                                                            field.contains(&event.position)
                                                        });
                                                    if !on_trigger
                                                        && let Some(m) =
                                                            this.gift_ready_modal.as_mut()
                                                        && m.picker_open
                                                    {
                                                        m.picker_open = false;
                                                        cx.notify();
                                                    }
                                                },
                                            ))
                                            .children(search_editor.map(|ed| {
                                                div()
                                                    .px(px(8.))
                                                    .py(px(5.))
                                                    .rounded(px(6.))
                                                    .bg(color("--background-base-lowest"))
                                                    .child(ed)
                                            }))
                                            .child(
                                                div()
                                                    .relative()
                                                    // `maxOptionsVisible` 5 (select of module 890497)
                                                    .max_h(px(166.))
                                                    .child(
                                                        div()
                                                            .id("gift-friend-scroll")
                                                            .max_h(px(166.))
                                                            .overflow_y_scroll()
                                                            .track_scroll(&picker_scroll)
                                                            .flex()
                                                            .flex_col()
                                                            .gap(px(2.))
                                                            .when(friend_rows.is_empty(), |list| {
                                                                list.child(
                                                                    div()
                                                                        .px(px(8.))
                                                                        .py(px(8.))
                                                                        .child(
                                                                            text(
                                                                                12.,
                                                                                16.,
                                                                                400.,
                                                                                "--text-muted",
                                                                            )
                                                                            .child(
                                                                                "No friends found.",
                                                                            ),
                                                                        ),
                                                                )
                                                            })
                                                            .children(friend_rows.into_iter().map(
                                                                |FriendPickerRow {
                                                                     uid,
                                                                     display,
                                                                     tag,
                                                                     pic,
                                                                     initial,
                                                                 }| {
                                                                    let picked = modal
                                                                        .selected_recipients
                                                                        .iter()
                                                                        .any(|(id, _)| *id == uid);
                                                                    let name_click =
                                                                        display.clone();
                                                                    let avatar = div()
                                                                        .flex_none()
                                                                        .size(px(24.))
                                                                        .rounded_full()
                                                                        .overflow_hidden()
                                                                        .bg(color(
                                                                            "--background-brand",
                                                                        ))
                                                                        .flex()
                                                                        .items_center()
                                                                        .justify_center()
                                                                        .child(match pic {
                                                                            Some(image) => {
                                                                                img(image)
                                                                                    .size_full()
                                                                                    .into_any_element()
                                                                            }
                                                                            None => text(
                                                                                11.,
                                                                                14.,
                                                                                700.,
                                                                                "--white",
                                                                            )
                                                                            .child(initial)
                                                                            .into_any_element(),
                                                                        });
                                                                    div()
                                                                        .id(SharedString::from(
                                                                            format!(
                                                                                "gift-friend-{uid}"
                                                                            ),
                                                                        ))
                                                                        .flex_none()
                                                                        .px(px(8.))
                                                                        .py(px(6.))
                                                                        .rounded(px(4.))
                                                                        .hover(|s| {
                                                                            s.bg(color(
                                                                                "--background-mod-subtle",
                                                                            ))
                                                                        })
                                                                        .cursor_pointer()
                                                                        .flex()
                                                                        .items_center()
                                                                        .justify_between()
                                                                        .gap(px(8.))
                                                                        .on_click(cx.listener(
                                                                            move |this, _, _, cx| {
                                                                                if let Some(m) =
                                                                                    this.gift_ready_modal
                                                                                        .as_mut()
                                                                                {
                                                                                    if m.gift_count == 1
                                                                                    {
                                                                                        m.selected_recipients = vec![(
                                                                                            uid,
                                                                                            name_click.clone(),
                                                                                        )];
                                                                                        m.picker_open = false;
                                                                                    } else if let Some(
                                                                                        pos,
                                                                                    ) = m
                                                                                        .selected_recipients
                                                                                        .iter()
                                                                                        .position(
                                                                                            |(
                                                                                                id,
                                                                                                _,
                                                                                            )| {
                                                                                                *id == uid
                                                                                            },
                                                                                        )
                                                                                    {
                                                                                        m.selected_recipients.remove(pos);
                                                                                    } else if m
                                                                                        .selected_recipients
                                                                                        .len()
                                                                                        < m.gift_count
                                                                                    {
                                                                                        m.selected_recipients
                                                                                            .push((
                                                                                                uid,
                                                                                                name_click.clone(),
                                                                                            ));
                                                                                    }
                                                                                }
                                                                                cx.notify();
                                                                            },
                                                                        ))
                                                                        .child(
                                                                            div()
                                                                                .flex_1()
                                                                                .min_w_0()
                                                                                .flex()
                                                                                .items_center()
                                                                                .gap(px(8.))
                                                                                .child(avatar)
                                                                                .child(
                                                                                    div()
                                                                                        .flex_1()
                                                                                        .min_w_0()
                                                                                        .flex()
                                                                                        .items_baseline()
                                                                                        .gap(px(6.))
                                                                                        .child(
                                                                                            text(
                                                                                                13.,
                                                                                                18.,
                                                                                                500.,
                                                                                                "--text-default",
                                                                                            )
                                                                                            .child(display),
                                                                                        )
                                                                                        .child(
                                                                                            text(
                                                                                                11.,
                                                                                                14.,
                                                                                                400.,
                                                                                                "--text-muted",
                                                                                            )
                                                                                            .child(tag),
                                                                                        ),
                                                                                ),
                                                                        )
                                                                        .when(picked, |r| {
                                                                            r.child(icon(
                                                                                "checkbox_check",
                                                                                14.,
                                                                                "--text-brand",
                                                                            ))
                                                                        })
                                                                },
                                                            )),
                                                    )
                                                    .child(super::settings::auto_scrollbar(
                                                        picker_scroll,
                                                    )),
                                            ),
                                    )
                                    .with_priority(99),
                                )
                            }),
                    )
                    .child(
                        div()
                            .id("gift-ready-send-now")
                            .flex_none()
                            .h(px(38.))
                            .px(px(14.))
                            .rounded(px(8.))
                            .bg(color("--control-primary-background-default"))
                            .when(can_send, |el| {
                                el.hover(|s| s.bg(color("--control-primary-background-hover")))
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.send_gift_ready_dm(cx);
                                    }))
                            })
                            .when(!can_send, |el| el.opacity(0.5))
                            .flex()
                            .items_center()
                            .child(
                                text(14., 18., 600., "--control-primary-text-default")
                                    .child(send_btn_label),
                            ),
                    ),
            )
            .child(
                text(
                    12.,
                    16.,
                    400.,
                    if modal.message_send_error {
                        "--text-feedback-critical"
                    } else {
                        "--text-muted"
                    },
                )
                .child(dc_intl::t(if modal.message_send_error {
                    "jo5Vbl"
                } else {
                    "8/N3v3"
                })),
            );

        let sent_to_id = modal.sent_to_id;
        let show_footer = modal.show_next_cta || sent_to_id.is_some();

        let card = div()
            .id("gift-ready-modal")
            .occlude()
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .relative()
            .w(px(460.))
            .rounded(px(12.))
            .border_1()
            .border_color(color("--border-subtle"))
            .bg(color("--background-base-low"))
            .flex()
            .flex_col()
            .child(
                div()
                    .id("gift-ready-close")
                    .absolute()
                    .top(px(14.))
                    .right(px(14.))
                    .size(px(28.))
                    .rounded(px(6.))
                    .hover(|s| s.bg(color("--background-mod-subtle")))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_center()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.gift_ready_modal = None;
                        cx.notify();
                    }))
                    .child(icon("close", 16., "--interactive-text-default")),
            )
            .child(
                div()
                    .p(px(24.))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(14.))
                    .child(
                        div()
                            .size(px(56.))
                            .rounded_full()
                            .bg(rgba(0x5865f226))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon("home_nitro", 28., "--text-brand")),
                    )
                    .child(
                        text(20., 26., 700., "--text-strong")
                            .text_center()
                            .child(heading),
                    )
                    .when_some(modal.sent_to_name.clone(), |col, recipient| {
                        col.child(
                            div()
                                .px(px(14.))
                                .py(px(6.))
                                .rounded_full()
                                .bg(color("--background-surface-high"))
                                .child(text(15., 20., 600., "--text-strong").child(recipient)),
                        )
                    })
                    .child(
                        text(14., 20., 400., "--text-default")
                            .text_center()
                            .child(body),
                    )
                    .when(
                        modal.sent_to_name.is_none()
                            && !modal.delivery_error
                            && !modal.gift_code.is_empty(),
                        |col| col.child(recipient_picker),
                    )
                    .when(
                        modal.sent_to_name.is_none() && !modal.gift_code.is_empty(),
                        |col| {
                            col.child(div().w_full().h(px(1.)).bg(color("--border-subtle")))
                                .child(private_link_box)
                        },
                    ),
            )
            .when(show_footer, |card| {
                card.child(
                    div()
                        .px(px(24.))
                        .py(px(14.))
                        .border_t_1()
                        .border_color(color("--border-subtle"))
                        .bg(color("--background-base-lower"))
                        .rounded_b(px(12.))
                        .flex()
                        .items_center()
                        .justify_end()
                        .gap(px(8.))
                        .when_some(sent_to_id, |footer, uid| {
                            footer.child(
                                div()
                                    .id("gift-ready-view-dm")
                                    .h(px(38.))
                                    .px(px(16.))
                                    .rounded(px(8.))
                                    .bg(color("--control-secondary-background-default"))
                                    .hover(|s| {
                                        s.bg(color("--control-secondary-background-hover"))
                                    })
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.gift_ready_modal = None;
                                        this.open_dm_with(uid, cx);
                                        cx.notify();
                                    }))
                                    .child(text(14., 18., 600., "--text-strong").child("View DM")),
                            )
                        })
                        .when(modal.show_next_cta, |footer| {
                            footer.child(
                                div()
                                    .id("gift-ready-next")
                                    .when(sent_to_id.is_none(), |d| d.w_full())
                                    .when(sent_to_id.is_some(), |d| d.px(px(18.)))
                                    .h(px(38.))
                                    .rounded(px(8.))
                                    .bg(color("--control-primary-background-default"))
                                    .hover(|s| s.bg(color("--control-primary-background-hover")))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.gift_ready_modal = None;
                                        cx.notify();
                                    }))
                                    .child(
                                        text(14., 18., 600., "--control-primary-text-default")
                                            .child(dc_intl::t("PDTjLN")),
                                    ),
                            )
                        }),
                )
            });

        Some(
            deferred(
                div()
                    .id("gift-ready-backdrop")
                    .occlude()
                    .absolute()
                    .inset_0()
                    .bg(rgba(0x000000b3))
                    .flex()
                    .items_center()
                    .justify_center()
                    .on_mouse_down(
                        gpui::MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.gift_ready_modal = None;
                            cx.notify();
                        }),
                    )
                    .child(card),
            )
            .with_priority(96)
            .into_any_element(),
        )
    }
}

impl Root {
    pub(super) fn close_gift_friend_select(&mut self) -> bool {
        if let Some(m) = self.gift_ready_modal.as_mut()
            && m.picker_open
        {
            m.picker_open = false;
            true
        } else {
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gift_ready_copy_matches_all_delivery_states() {
        let ready = GiftReadyModal::demo("ready");
        assert_eq!(gift_ready_heading(&ready), "Gift ready for delivery");
        assert!(gift_ready_body(&ready).contains("Send this gift to a friend"));

        let sent = GiftReadyModal::demo("sent");
        assert_eq!(gift_ready_heading(&sent), "Your gift has been sent to");
        assert!(gift_ready_body(&sent).contains("You've given"));

        let err = GiftReadyModal::demo("error");
        assert_eq!(gift_ready_heading(&err), "Uh-oh! Something went wrong!");
        assert!(gift_ready_body(&err).contains("Wumpus got lost"));

        assert_eq!(gift_copy_label(CopyMode::Default), "Copy");
        assert_eq!(gift_copy_label(CopyMode::Success), "Copied!");
        assert_eq!(gift_copy_label(CopyMode::Error), "Failed");
    }
}
