//! ReviewDB (`src/plugins/reviewDB/...`, GPL-3.0-or-later):
//! OAuth2 sign-in, third-party profile reviews on full profiles & modal viewer, voting, reporting, and user blocking.

use super::super::{Root, color, editor_style, icon};
use super::{action_chip, plugin_modal};
use crate::editor::{Editor, EditorEvent};
use crate::net::Request;
use crate::plugins::State;
use crate::plugins::review_db::{
    CurrentUserInfo, OAUTH_CLIENT_ID, OAUTH_REDIRECT_URI, REVIEWS_PER_PAGE, Review, ReviewKind,
    ReviewsPage, blocks_url, can_block_author, can_delete_review, can_report_review,
    current_user_url, format_timestamp, oauth_exchange_url, parse_current_user, parse_reviews_page,
    parse_votes, read_notification_url, reports_url, reviews_url, user_reviews_url, vote_url,
    votes_url,
};
use dc_state::Id;
use gpui::{
    AnyElement, Context, Entity, Focusable, FontWeight, InteractiveElement, IntoElement,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, Subscription, Window, div,
    prelude::*, px,
};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

const ID: &str = "ReviewDB";
pub(in crate::ui) const SERVICE: &str = "ReviewDB";

const KEY_EXCHANGE: &str = "plugin-rdb-auth:";
const KEY_USER: &str = "plugin-rdb-me:";
const KEY_REVIEWS: &str = "plugin-rdb-reviews:";
const KEY_VOTES: &str = "plugin-rdb-votes:";
const KEY_ADD: &str = "plugin-rdb-add:";
const KEY_DEL: &str = "plugin-rdb-del:";
const KEY_VOTE: &str = "plugin-rdb-vote:";
const KEY_REPORT: &str = "plugin-rdb-report:";
const KEY_BLOCK: &str = "plugin-rdb-block:";
const KEY_BLOCKS_LIST: &str = "plugin-rdb-blocks:";
const KEY_READ_NOTIF: &str = "plugin-rdb-notif:";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::ui) struct Cfg {
    pub notify_reviews: bool,
    pub show_warning: bool,
    pub hide_timestamps: bool,
    pub hide_blocked_users: bool,
}

#[derive(Clone)]
struct ModalState {
    target_id: Id,
    target_name: String,
    page: usize,
}

#[derive(Default)]
struct RdbState {
    me: Option<CurrentUserInfo>,
    me_loaded_for: Option<Id>,
    pages: HashMap<(Id, usize), ReviewsPage>,
    votes: HashMap<Id, HashMap<i64, bool>>,
    loading: HashSet<(Id, usize)>,
    modal: Option<ModalState>,
    input: Option<(Entity<Editor>, Subscription)>,
    input_target: Option<Id>,
    blocked_list: Option<Vec<(String, String)>>,
    confirm_delete_id: Option<i64>,
}

thread_local! {
    static STATE: RefCell<RdbState> = RefCell::new(RdbState::default());
}

fn read_in(state: &State) -> Option<Cfg> {
    if !state.is_on(ID) {
        return None;
    }
    let flag = |k: &str| state.value(ID, k) == Value::Bool(true);
    Some(Cfg {
        notify_reviews: flag("notifyReviews"),
        show_warning: flag("showWarning"),
        hide_timestamps: flag("hideTimestamps"),
        hide_blocked_users: flag("hideBlockedUsers"),
    })
}

pub(in crate::ui) fn config() -> Option<Cfg> {
    if crate::plugins::bypassed() {
        return None;
    }
    crate::plugins::with(read_in)
}

pub(in crate::ui) fn close() -> bool {
    STATE.with(|c| {
        let mut st = c.borrow_mut();
        if st.confirm_delete_id.take().is_some() {
            return true;
        }
        st.modal.take().is_some()
    })
}

#[cfg(feature = "capture")]
pub(in crate::ui) fn editors() -> Vec<Entity<Editor>> {
    STATE.with(|c| {
        c.borrow()
            .input
            .as_ref()
            .map(|(ed, _)| vec![ed.clone()])
            .unwrap_or_default()
    })
}

fn token_for(root: &Root) -> Option<String> {
    let me = root.stores.current_user.as_ref()?.id;
    super::service_auth::token(SERVICE, me)
}

fn ensure_input_editor(cx: &mut Context<Root>, target_name: &str) -> Entity<Editor> {
    STATE.with(|c| {
        let mut st = c.borrow_mut();
        if let Some((ed, _)) = st.input.as_ref() {
            return ed.clone();
        }
        let ph = format!("Review @{target_name}...");
        let ed = cx.new(|cx| {
            let mut e = Editor::new(editor_style(), cx);
            e.set_single_line(true);
            e.set_placeholder(ph);
            e
        });
        let sub = cx.subscribe(&ed, |_, _, event: &EditorEvent, cx| {
            if matches!(event, EditorEvent::Edited | EditorEvent::Submit(_)) {
                cx.notify();
            }
        });
        st.input = Some((ed.clone(), sub));
        ed
    })
}

impl Root {
    pub(in crate::ui) fn review_db_token_ready(&mut self, cx: &mut Context<Self>) {
        if config().is_none() {
            return;
        }
        let Some(me) = self.stores.current_user.as_ref().map(|u| u.id) else {
            return;
        };
        let Some(tok) = super::service_auth::token(SERVICE, me) else {
            return;
        };
        let already = STATE.with(|c| c.borrow().me_loaded_for == Some(me));
        if already {
            return;
        }
        STATE.with(|c| c.borrow_mut().me_loaded_for = Some(me));
        let _ = self.requests.send(Request::PluginRawService {
            key: format!("{KEY_USER}{me}"),
            method: reqwest::Method::POST,
            url: current_user_url(),
            auth: Some(tok),
            body: None,
            exchange: false,
        });
        let _ = cx;
    }

    pub(in crate::ui) fn review_db_code(&mut self, code: String, cx: &mut Context<Self>) {
        let _ = self.requests.send(Request::PluginRawService {
            key: format!("{KEY_EXCHANGE}{code}"),
            method: reqwest::Method::GET,
            url: oauth_exchange_url(&code),
            auth: None,
            body: None,
            exchange: true,
        });
        let _ = cx;
    }

    pub(in crate::ui) fn review_db_startup(&mut self, cx: &mut Context<Self>) {
        if config().is_none() {
            return;
        }
        let Some(me) = self.stores.current_user.as_ref().map(|u| u.id) else {
            return;
        };
        if !super::service_auth::token_known(SERVICE, me) {
            self.service_token_load(SERVICE, me, Root::review_db_token_ready, cx);
        } else {
            self.review_db_token_ready(cx);
        }
    }

    pub(in crate::ui) fn review_db_authorize(&mut self, cx: &mut Context<Self>) {
        self.service_sign_in(
            SERVICE,
            OAUTH_CLIENT_ID.to_owned(),
            OAUTH_REDIRECT_URI.to_owned(),
            cx,
        );
    }

    pub(in crate::ui) fn open_review_db_modal(
        &mut self,
        target_id: Id,
        target_name: String,
        cx: &mut Context<Self>,
    ) {
        if config().is_none() {
            return;
        }
        crate::plugins::note(ID);
        self.review_db_startup(cx);
        STATE.with(|c| {
            let mut st = c.borrow_mut();
            st.modal = Some(ModalState {
                target_id,
                target_name,
                page: 1,
            });
            st.input_target = Some(target_id);
        });
        self.request_reviews_page(target_id, 1, cx);
        cx.notify();
    }

    pub(in crate::ui) fn request_reviews_page(
        &mut self,
        target_id: Id,
        page: usize,
        cx: &mut Context<Self>,
    ) {
        let Some(cfg) = config() else {
            return;
        };
        let key = (target_id, page);
        let should_fetch = STATE.with(|c| {
            let mut st = c.borrow_mut();
            if st.loading.contains(&key) {
                false
            } else {
                st.loading.insert(key);
                true
            }
        });
        if !should_fetch {
            return;
        }
        let offset = page.saturating_sub(1) * REVIEWS_PER_PAGE;
        let tok = token_for(self);
        let _ = self.requests.send(Request::PluginRawService {
            key: format!("{KEY_REVIEWS}{target_id}:{page}"),
            method: reqwest::Method::GET,
            url: reviews_url(
                &target_id.to_string(),
                cfg.show_warning,
                offset,
                REVIEWS_PER_PAGE,
            ),
            auth: None,
            body: None,
            exchange: false,
        });
        if let Some(tok) = tok {
            let _ = self.requests.send(Request::PluginRawService {
                key: format!("{KEY_VOTES}{target_id}"),
                method: reqwest::Method::GET,
                url: votes_url(&target_id.to_string()),
                auth: Some(tok),
                body: None,
                exchange: false,
            });
        }
        let _ = cx;
    }

    pub(in crate::ui) fn review_db_fetched(
        &mut self,
        key: &str,
        body: &Value,
        cx: &mut Context<Self>,
    ) -> bool {
        if key.starts_with(KEY_EXCHANGE) {
            if body["ok"].as_bool() == Some(true)
                && let Some(token) = body["body"]["token"].as_str()
                && let Some(me) = self.stores.current_user.as_ref().map(|u| u.id)
            {
                self.service_token_set(SERVICE, me, token.to_owned());
                STATE.with(|c| c.borrow_mut().me_loaded_for = None);
                self.review_db_token_ready(cx);
                self.show_success_toast("Successfully logged in to ReviewDB!".to_owned(), cx);
            } else {
                let msg = body["body"]["message"]
                    .as_str()
                    .unwrap_or("Failed to authorize ReviewDB.")
                    .to_owned();
                self.put_app_toast(msg, false, cx);
            }
            cx.notify();
            return true;
        }
        if key.starts_with(KEY_USER) {
            if body["ok"].as_bool() == Some(true)
                && let Some(info) = parse_current_user(&body["body"])
            {
                let notif = info.notification.clone();
                let notify_on = config().is_some_and(|c| c.notify_reviews);
                let last_rev = info.last_review_id;
                STATE.with(|c| c.borrow_mut().me = Some(info));
                if notify_on {
                    if let Some((nid, title, content)) = notif {
                        self.put_app_toast(format!("{title}: {content}"), true, cx);
                        if let Some(tok) = token_for(self) {
                            let _ = self.requests.send(Request::PluginRawService {
                                key: format!("{KEY_READ_NOTIF}{nid}"),
                                method: reqwest::Method::PATCH,
                                url: read_notification_url(nid),
                                auth: Some(tok),
                                body: None,
                                exchange: false,
                            });
                        }
                    } else if let Some(lid) = last_rev
                        && lid > 0
                        && let Some(me_id) = self.stores.current_user.as_ref().map(|u| u.id)
                    {
                        self.request_reviews_page(me_id, 1, cx);
                    }
                }
            }
            cx.notify();
            return true;
        }
        if let Some(rest) = key.strip_prefix(KEY_REVIEWS) {
            if let Some((uid_s, page_s)) = rest.split_once(':')
                && let (Ok(uid), Ok(page)) = (uid_s.parse::<Id>(), page_s.parse::<usize>())
            {
                STATE.with(|c| {
                    let mut st = c.borrow_mut();
                    st.loading.remove(&(uid, page));
                    if body["ok"].as_bool() == Some(true) {
                        st.pages
                            .insert((uid, page), parse_reviews_page(&body["body"]));
                    }
                });
            }
            cx.notify();
            return true;
        }
        if let Some(uid_s) = key.strip_prefix(KEY_VOTES) {
            if let Ok(uid) = uid_s.parse::<Id>()
                && body["ok"].as_bool() == Some(true)
            {
                let votes: HashMap<i64, bool> = parse_votes(&body["body"]).into_iter().collect();
                STATE.with(|c| c.borrow_mut().votes.insert(uid, votes));
            }
            cx.notify();
            return true;
        }
        if let Some(uid_s) = key.strip_prefix(KEY_ADD) {
            let msg = body["body"]["message"].as_str().unwrap_or("");
            if body["ok"].as_bool() == Some(true) {
                if !msg.is_empty() {
                    self.show_success_toast(msg.to_owned(), cx);
                } else {
                    self.show_success_toast("Submitted review.".to_owned(), cx);
                }
                if let Some(ed) =
                    STATE.with(|c| c.borrow().input.as_ref().map(|(ed, _)| ed.clone()))
                {
                    ed.update(cx, |e, cx| {
                        e.set_text("");
                        cx.notify();
                    });
                }
                if let Ok(uid) = uid_s.parse::<Id>() {
                    STATE.with(|c| c.borrow_mut().pages.retain(|(u, _), _| *u != uid));
                    self.request_reviews_page(uid, 1, cx);
                }
            } else {
                let err = if msg.is_empty() {
                    "Failed to post review."
                } else {
                    msg
                };
                self.put_app_toast(err.to_owned(), false, cx);
            }
            cx.notify();
            return true;
        }
        if key.starts_with(KEY_DEL) {
            if body["ok"].as_bool() == Some(true) {
                self.show_success_toast("Review deleted.".to_owned(), cx);
                if let Some(uid) = STATE.with(|c| c.borrow().modal.as_ref().map(|m| m.target_id)) {
                    STATE.with(|c| c.borrow_mut().pages.retain(|(u, _), _| *u != uid));
                    self.request_reviews_page(uid, 1, cx);
                }
            } else {
                self.put_app_toast("Failed to delete review.".to_owned(), false, cx);
            }
            cx.notify();
            return true;
        }
        if key.starts_with(KEY_REPORT) {
            if body["ok"].as_bool() == Some(true) {
                self.show_success_toast("Reported review.".to_owned(), cx);
            } else {
                self.put_app_toast("Failed to report review.".to_owned(), false, cx);
            }
            return true;
        }
        if key.starts_with(KEY_VOTE) {
            if let Some(uid) = STATE.with(|c| c.borrow().modal.as_ref().map(|m| m.target_id)) {
                STATE.with(|c| c.borrow_mut().pages.retain(|(u, _), _| *u != uid));
                self.request_reviews_page(uid, 1, cx);
            }
            cx.notify();
            return true;
        }
        if let Some(rest) = key.strip_prefix(KEY_BLOCK) {
            if body["ok"].as_bool() == Some(true)
                && let Some((action, did)) = rest.split_once(':')
            {
                STATE.with(|c| {
                    let mut st = c.borrow_mut();
                    if let Some(me) = st.me.as_mut() {
                        if action == "block" {
                            if !me.blocked_users.contains(&did.to_owned()) {
                                me.blocked_users.push(did.to_owned());
                            }
                        } else {
                            me.blocked_users.retain(|id| id != did);
                        }
                    }
                    if let Some(bl) = st.blocked_list.as_mut()
                        && action == "unblock"
                    {
                        bl.retain(|(id, _)| id != did);
                    }
                });
                self.show_success_toast(format!("Successfully {action}ed user."), cx);
            }
            cx.notify();
            return true;
        }
        if key == KEY_BLOCKS_LIST {
            if body["ok"].as_bool() == Some(true)
                && let Some(arr) = body["body"].as_array()
            {
                let list: Vec<(String, String)> = arr
                    .iter()
                    .filter_map(|u| {
                        Some((
                            u["discordID"].as_str()?.to_owned(),
                            u["username"].as_str().unwrap_or("Unknown").to_owned(),
                        ))
                    })
                    .collect();
                STATE.with(|c| c.borrow_mut().blocked_list = Some(list));
            }
            cx.notify();
            return true;
        }
        key.starts_with(KEY_READ_NOTIF)
    }

    pub(in crate::ui) fn review_db_submit(&mut self, target_id: Id, cx: &mut Context<Self>) {
        let Some(tok) = token_for(self) else {
            self.put_app_toast("Please authorize ReviewDB first.".to_owned(), false, cx);
            self.review_db_authorize(cx);
            return;
        };
        let comment = STATE.with(|c| {
            c.borrow()
                .input
                .as_ref()
                .map(|(ed, _)| ed.read(cx).text().to_owned())
                .unwrap_or_default()
        });
        let trimmed = comment.trim().to_owned();
        if trimmed.is_empty() {
            return;
        }
        let uid = target_id.to_string();
        let _ = self.requests.send(Request::PluginRawService {
            key: format!("{KEY_ADD}{target_id}"),
            method: reqwest::Method::PUT,
            url: user_reviews_url(&uid),
            auth: Some(tok),
            body: Some(json!({ "userid": uid, "comment": trimmed })),
            exchange: false,
        });
    }

    pub(in crate::ui) fn review_db_vote(
        &mut self,
        review_id: i64,
        upvote: bool,
        current_vote: Option<bool>,
        cx: &mut Context<Self>,
    ) {
        let Some(tok) = token_for(self) else {
            self.put_app_toast("Please authorize ReviewDB to vote.".to_owned(), false, cx);
            self.review_db_authorize(cx);
            return;
        };
        if current_vote == Some(upvote) {
            let _ = self.requests.send(Request::PluginRawService {
                key: format!("{KEY_VOTE}{review_id}"),
                method: reqwest::Method::DELETE,
                url: vote_url(review_id),
                auth: Some(tok),
                body: None,
                exchange: false,
            });
        } else {
            let _ = self.requests.send(Request::PluginRawService {
                key: format!("{KEY_VOTE}{review_id}"),
                method: reqwest::Method::POST,
                url: vote_url(review_id),
                auth: Some(tok),
                body: Some(json!({ "isUpvote": upvote })),
                exchange: false,
            });
        }
    }

    fn render_review_card(
        &self,
        review: &Review,
        profile_id: Id,
        cfg: Cfg,
        user_vote: Option<bool>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let rid = review.id;
        let me_id = self.stores.current_user.as_ref().map(|u| u.id).unwrap_or(0);
        let me_rdb = STATE.with(|c| c.borrow().me.clone());
        let can_del = can_delete_review(review, profile_id, me_id, me_rdb.as_ref());
        let can_rep = can_report_review(review, me_id);
        let can_blk = can_block_author(review, profile_id, me_id);
        let is_blocked = me_rdb
            .as_ref()
            .is_some_and(|u| u.blocked_users.contains(&review.sender.discord_id));
        let sender_discord_id = review.sender.discord_id.clone();

        div()
            .id(SharedString::from(format!("rdb-review-{rid}")))
            .p(px(10.))
            .rounded(px(8.))
            .bg(color("--background-base-lower"))
            .border_1()
            .border_color(color("--border-subtle"))
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .font_weight(FontWeight(600.))
                                    .text_color(color("--text-strong"))
                                    .child(review.sender.username.clone()),
                            )
                            .when(review.kind == ReviewKind::System, |row| {
                                row.child(
                                    div()
                                        .px(px(5.))
                                        .py(px(1.))
                                        .rounded(px(4.))
                                        .bg(color("--background-brand"))
                                        .text_size(px(10.))
                                        .font_weight(FontWeight(700.))
                                        .text_color(color("--white"))
                                        .child("SYSTEM"),
                                )
                            })
                            .when(!cfg.hide_timestamps && review.timestamp > 0, |row| {
                                row.child(
                                    div()
                                        .text_size(px(11.))
                                        .text_color(color("--text-muted"))
                                        .child(format_timestamp(review.timestamp)),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .when(review.kind != ReviewKind::System && rid != 0, |row| {
                                row.child(
                                    div()
                                        .id(SharedString::from(format!("rdb-up-{rid}")))
                                        .px(px(5.))
                                        .py(px(2.))
                                        .rounded(px(4.))
                                        .cursor_pointer()
                                        .text_size(px(11.))
                                        .text_color(color(if user_vote == Some(true) {
                                            "--text-feedback-positive"
                                        } else {
                                            "--text-muted"
                                        }))
                                        .hover(|s| s.bg(color("--background-mod-subtle")))
                                        .child(format!("▲ {}", review.score))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.review_db_vote(rid, true, user_vote, cx);
                                        })),
                                )
                                .child(
                                    div()
                                        .id(SharedString::from(format!("rdb-down-{rid}")))
                                        .px(px(5.))
                                        .py(px(2.))
                                        .rounded(px(4.))
                                        .cursor_pointer()
                                        .text_size(px(11.))
                                        .text_color(color(if user_vote == Some(false) {
                                            "--text-feedback-critical"
                                        } else {
                                            "--text-muted"
                                        }))
                                        .hover(|s| s.bg(color("--background-mod-subtle")))
                                        .child("▼")
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.review_db_vote(rid, false, user_vote, cx);
                                        })),
                                )
                            })
                            .when(can_rep, |row| {
                                row.child(
                                    div()
                                        .id(SharedString::from(format!("rdb-rep-{rid}")))
                                        .px(px(4.))
                                        .py(px(2.))
                                        .rounded(px(4.))
                                        .cursor_pointer()
                                        .hover(|s| s.bg(color("--background-mod-subtle")))
                                        .child(icon("menu_flag", 12., "--interactive-icon-default"))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if let Some(tok) = token_for(this) {
                                                let _ = this.requests.send(Request::PluginRawService {
                                                    key: format!("{KEY_REPORT}{rid}"),
                                                    method: reqwest::Method::PUT,
                                                    url: reports_url(),
                                                    auth: Some(tok),
                                                    body: Some(json!({ "reviewid": rid })),
                                                    exchange: false,
                                                });
                                            } else {
                                                this.review_db_authorize(cx);
                                            }
                                        })),
                                )
                            })
                            .when(can_blk, |row| {
                                let sid = sender_discord_id.clone();
                                row.child(
                                    div()
                                        .id(SharedString::from(format!("rdb-blk-{rid}")))
                                        .px(px(4.))
                                        .py(px(2.))
                                        .rounded(px(4.))
                                        .cursor_pointer()
                                        .text_size(px(11.))
                                        .text_color(color("--text-muted"))
                                        .hover(|s| s.bg(color("--background-mod-subtle")))
                                        .child(if is_blocked { "Unblock" } else { "Block" })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if let Some(tok) = token_for(this) {
                                                let act = if is_blocked { "unblock" } else { "block" };
                                                let _ = this.requests.send(Request::PluginRawService {
                                                    key: format!("{KEY_BLOCK}{act}:{sid}"),
                                                    method: reqwest::Method::PATCH,
                                                    url: blocks_url(),
                                                    auth: Some(tok),
                                                    body: Some(json!({ "action": act, "discordId": sid })),
                                                    exchange: false,
                                                });
                                            } else {
                                                this.review_db_authorize(cx);
                                            }
                                        })),
                                )
                            })
                            .when(can_del, |row| {
                                row.child(
                                    div()
                                        .id(SharedString::from(format!("rdb-del-{rid}")))
                                        .px(px(4.))
                                        .py(px(2.))
                                        .rounded(px(4.))
                                        .cursor_pointer()
                                        .hover(|s| s.bg(color("--background-mod-subtle")))
                                        .child(icon("msg_trash", 12., "--text-feedback-critical"))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if let Some(tok) = token_for(this) {
                                                let _ = this.requests.send(Request::PluginRawService {
                                                    key: format!("{KEY_DEL}{rid}"),
                                                    method: reqwest::Method::DELETE,
                                                    url: user_reviews_url(&rid.to_string()),
                                                    auth: Some(tok),
                                                    body: Some(json!({ "reviewid": rid })),
                                                    exchange: false,
                                                });
                                            } else {
                                                this.review_db_authorize(cx);
                                            }
                                        })),
                                )
                            }),
                    ),
            )
            .child(
                div()
                    .text_size(px(13.))
                    .text_color(color("--text-default"))
                    .child(review.comment.clone()),
            )
            .into_any_element()
    }

    pub(in crate::ui) fn review_db_profile_section(
        &self,
        target_id: Id,
        target_name: &str,
        strong: gpui::Rgba,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let cfg = config()?;
        crate::plugins::note(ID);
        let page_opt = STATE.with(|c| c.borrow().pages.get(&(target_id, 1)).cloned());
        let name_owned = target_name.to_owned();
        if page_opt.is_none() {
            let not_loading = STATE.with(|c| !c.borrow().loading.contains(&(target_id, 1)));
            if not_loading {
                let root = cx.weak_entity();
                cx.spawn(async move |_, cx| {
                    let _ = root.update(cx, |this, cx| {
                        this.review_db_startup(cx);
                        this.request_reviews_page(target_id, 1, cx);
                    });
                })
                .detach();
            }
        }
        let count_text = page_opt
            .as_ref()
            .map(|p| format!("Reviews ({})", p.review_count))
            .unwrap_or_else(|| "Reviews".to_owned());
        let me_rdb = STATE.with(|c| c.borrow().me.clone());
        let votes = STATE.with(|c| {
            c.borrow()
                .votes
                .get(&target_id)
                .cloned()
                .unwrap_or_default()
        });
        let preview_reviews: Vec<Review> = page_opt
            .map(|p| {
                p.reviews
                    .into_iter()
                    .filter(|r| {
                        !cfg.hide_blocked_users
                            || !me_rdb
                                .as_ref()
                                .is_some_and(|u| u.blocked_users.contains(&r.sender.discord_id))
                    })
                    .take(3)
                    .collect()
            })
            .unwrap_or_default();

        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_size(px(12.))
                                .line_height(px(16.))
                                .font_weight(FontWeight(600.))
                                .text_color(strong)
                                .child(count_text),
                        )
                        .child(
                            div()
                                .id(SharedString::from(format!("rdb-open-modal-{target_id}")))
                                .cursor_pointer()
                                .text_size(px(12.))
                                .text_color(color("--text-link"))
                                .hover(|s| s.underline())
                                .child("View / Add Reviews")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.open_review_db_modal(target_id, name_owned.clone(), cx);
                                })),
                        ),
                )
                .when(preview_reviews.is_empty(), |col| {
                    col.child(
                        div()
                            .text_size(px(12.))
                            .text_color(color("--text-muted"))
                            .child("No reviews yet."),
                    )
                })
                .children(preview_reviews.into_iter().map(|rev| {
                    let v = votes.get(&rev.id).copied();
                    self.render_review_card(&rev, target_id, cfg, v, cx)
                }))
                .into_any_element(),
        )
    }

    pub(in crate::ui) fn review_db_modal(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let cfg = config()?;
        let modal = STATE.with(|c| c.borrow().modal.clone())?;
        let target_id = modal.target_id;
        let page_num = modal.page;
        let page = STATE.with(|c| c.borrow().pages.get(&(target_id, page_num)).cloned());
        let me_rdb = STATE.with(|c| c.borrow().me.clone());
        let votes = STATE.with(|c| {
            c.borrow()
                .votes
                .get(&target_id)
                .cloned()
                .unwrap_or_default()
        });
        let reviews: Vec<Review> = page
            .as_ref()
            .map(|p| {
                p.reviews
                    .iter()
                    .filter(|r| {
                        !cfg.hide_blocked_users
                            || !me_rdb
                                .as_ref()
                                .is_some_and(|u| u.blocked_users.contains(&r.sender.discord_id))
                    })
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        let has_next = page.as_ref().is_some_and(|p| p.has_next_page);
        let editor = ensure_input_editor(cx, &modal.target_name);
        if window.focused(cx).is_none() {
            editor.read(cx).focus_handle(cx).focus(window, cx);
        }

        let card = plugin_modal::shell("reviewdb-modal", 620.)
            .child(plugin_modal::header(
                format!("{}'s Reviews", modal.target_name),
                page.as_ref()
                    .map(|p| format!("{} review(s) · Page {page_num}", p.review_count)),
                cx.listener(|_, _, _, cx| {
                    STATE.with(|c| c.borrow_mut().modal = None);
                    cx.notify();
                }),
            ))
            .child(
                div()
                    .id("reviewdb-scroll")
                    .max_h(px(380.))
                    .overflow_y_scroll()
                    .px(px(20.))
                    .pb(px(12.))
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .when(cfg.show_warning, |col| {
                        col.child(
                            div()
                                .p(px(8.))
                                .rounded(px(6.))
                                .bg(color("--background-base-lower"))
                                .text_size(px(12.))
                                .text_color(color("--text-muted"))
                                .child(
                                    "Please follow the ReviewDB rules and keep reviews respectful.",
                                ),
                        )
                    })
                    .when(reviews.is_empty(), |col| {
                        col.child(
                            div()
                                .py(px(16.))
                                .text_size(px(13.))
                                .text_color(color("--text-muted"))
                                .child("No reviews to display."),
                        )
                    })
                    .children(reviews.iter().map(|rev| {
                        let v = votes.get(&rev.id).copied();
                        self.render_review_card(rev, target_id, cfg, v, cx)
                    })),
            )
            .child(
                div()
                    .px(px(20.))
                    .py(px(10.))
                    .border_t_1()
                    .border_color(color("--border-subtle"))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .px(px(10.))
                            .py(px(8.))
                            .rounded(px(6.))
                            .bg(color("--background-base-lower"))
                            .border_1()
                            .border_color(color("--border-subtle"))
                            .child(editor),
                    )
                    .child(
                        action_chip("rdb-send-btn", "Post Review", true, false).on_click(
                            cx.listener(move |this, _, _, cx| {
                                this.review_db_submit(target_id, cx);
                            }),
                        ),
                    ),
            )
            .child(plugin_modal::footer(vec![
                plugin_modal::secondary_button(
                    "rdb-prev",
                    "Prev",
                    cx.listener(move |this, _, _, cx| {
                        if page_num > 1 {
                            let next = page_num - 1;
                            STATE.with(|c| {
                                if let Some(m) = c.borrow_mut().modal.as_mut() {
                                    m.page = next;
                                }
                            });
                            this.request_reviews_page(target_id, next, cx);
                            cx.notify();
                        }
                    }),
                ),
                plugin_modal::secondary_button(
                    "rdb-next",
                    "Next",
                    cx.listener(move |this, _, _, cx| {
                        if has_next {
                            let next = page_num + 1;
                            STATE.with(|c| {
                                if let Some(m) = c.borrow_mut().modal.as_mut() {
                                    m.page = next;
                                }
                            });
                            this.request_reviews_page(target_id, next, cx);
                            cx.notify();
                        }
                    }),
                ),
                plugin_modal::primary_button(
                    "rdb-done",
                    "Close",
                    cx.listener(|_, _, _, cx| {
                        STATE.with(|c| c.borrow_mut().modal = None);
                        cx.notify();
                    }),
                ),
            ]));

        Some(plugin_modal::backdrop(
            "reviewdb-backdrop",
            card,
            cx.listener(|_, _, _, cx| {
                STATE.with(|c| c.borrow_mut().modal = None);
                cx.notify();
            }),
        ))
    }

    pub(in crate::ui) fn review_db_settings(&self, cx: &mut Context<Self>) -> AnyElement {
        let tok = token_for(self);
        let blocked = STATE.with(|c| c.borrow().blocked_list.clone());
        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        action_chip(
                            "rdb-auth-btn",
                            if tok.is_some() {
                                "Reauthorize ReviewDB"
                            } else {
                                "Authorize ReviewDB"
                            },
                            true,
                            false,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.review_db_authorize(cx);
                        })),
                    )
                    .when(tok.is_some(), |row| {
                        row.child(
                            action_chip("rdb-logout-btn", "Log Out", false, false).on_click(
                                cx.listener(|this, _, _, cx| {
                                    if let Some(me) =
                                        this.stores.current_user.as_ref().map(|u| u.id)
                                    {
                                        this.service_token_forget(SERVICE, me);
                                    }
                                    STATE.with(|c| {
                                        let mut st = c.borrow_mut();
                                        st.me = None;
                                        st.me_loaded_for = None;
                                        st.blocked_list = None;
                                    });
                                    cx.notify();
                                }),
                            ),
                        )
                        .child(
                            action_chip("rdb-load-blocks-btn", "Blocked Users", false, false)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if let Some(t) = token_for(this) {
                                        let _ = this.requests.send(Request::PluginRawService {
                                            key: KEY_BLOCKS_LIST.to_owned(),
                                            method: reqwest::Method::GET,
                                            url: blocks_url(),
                                            auth: Some(t),
                                            body: None,
                                            exchange: false,
                                        });
                                    }
                                    let _ = cx;
                                })),
                        )
                    }),
            )
            .when_some(blocked, |col, users| {
                col.child(
                    div()
                        .p(px(10.))
                        .rounded(px(6.))
                        .bg(color("--background-base-lower"))
                        .border_1()
                        .border_color(color("--border-subtle"))
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .when(users.is_empty(), |box_| {
                            box_.child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(color("--text-muted"))
                                    .child("No blocked ReviewDB users."),
                            )
                        })
                        .children(users.into_iter().map(|(uid, uname)| {
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .text_size(px(12.))
                                        .text_color(color("--text-default"))
                                        .child(format!("{uname} ({uid})")),
                                )
                                .child(
                                    div()
                                        .id(SharedString::from(format!("rdb-unblock-{uid}")))
                                        .cursor_pointer()
                                        .text_size(px(12.))
                                        .text_color(color("--text-link"))
                                        .child("Unblock")
                                        .on_click(cx.listener(move |this, _, _, _| {
                                            if let Some(t) = token_for(this) {
                                                let _ =
                                                    this.requests.send(Request::PluginRawService {
                                                        key: format!("{KEY_BLOCK}unblock:{uid}"),
                                                        method: reqwest::Method::PATCH,
                                                        url: blocks_url(),
                                                        auth: Some(t),
                                                        body: Some(json!({
                                                            "action": "unblock",
                                                            "discordId": uid
                                                        })),
                                                        exchange: false,
                                                    });
                                            }
                                        })),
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
    fn off_state_returns_none_and_defaults_match() {
        assert_eq!(read_in(&State::default()), None);
        let mut s = State::default();
        s.set_enabled(ID, true);
        let cfg = read_in(&s).unwrap();
        assert!(cfg.notify_reviews);
        assert!(cfg.show_warning);
        assert!(!cfg.hide_timestamps);
        assert!(cfg.hide_blocked_users);
    }
}
