//! FriendCodes (`src/equicordplugins/friendCodes/index.tsx`, GPL-3.0-or-later):
//! Friend Codes generator, listing, clipboard copy, and revoke panel inside the Add Friend view.

use super::super::{Root, color};
use crate::net::Request;
use crate::plugins::State;
use gpui::{
    AnyElement, ClipboardItem, Context, FontWeight, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::*, px,
};
use serde_json::Value;
use std::cell::RefCell;

const ID: &str = "FriendCodes";
const LIST_KEY: &str = "plugin-friend-codes:list";
const CREATE_KEY: &str = "plugin-friend-codes:create";
const REVOKE_KEY: &str = "plugin-friend-codes:revoke";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FriendInvite {
    pub code: String,
    pub uses: u64,
    pub max_uses: u64,
    pub expires_at: String,
}

#[derive(Default)]
struct Cache {
    requested: bool,
    loading: bool,
    invites: Vec<FriendInvite>,
    copied_code: Option<String>,
}

thread_local! {
    static CACHE: RefCell<Cache> = RefCell::new(Cache::default());
}

fn read_in(state: &State) -> bool {
    state.is_on(ID)
}

pub(in crate::ui) fn on() -> bool {
    !crate::plugins::bypassed() && crate::plugins::with(read_in)
}

fn parse_invite(v: &Value) -> Option<FriendInvite> {
    Some(FriendInvite {
        code: v["code"].as_str()?.to_owned(),
        uses: v["uses"].as_u64().unwrap_or(0),
        max_uses: v["max_uses"].as_u64().unwrap_or(1),
        expires_at: v["expires_at"].as_str().unwrap_or("").to_owned(),
    })
}

pub(crate) fn format_invite_meta(inv: &FriendInvite) -> String {
    let exp = chrono::DateTime::parse_from_rfc3339(&inv.expires_at)
        .map(|dt| {
            dt.with_timezone(&chrono::Local)
                .format("%Y-%m-%d %H:%M")
                .to_string()
        })
        .unwrap_or_else(|_| "Soon".to_owned());
    format!("Expires {exp} \u{2022} {}/{} uses", inv.uses, inv.max_uses)
}

impl Root {
    fn friend_codes_fetch(&self) {
        CACHE.with(|c| {
            let mut st = c.borrow_mut();
            st.requested = true;
            st.loading = true;
        });
        let _ = self.requests.send(Request::Fetch {
            key: LIST_KEY.to_owned(),
            route: "/users/@me/invites".to_owned(),
        });
    }

    pub(in crate::ui) fn friend_codes_answered(
        &mut self,
        key: &str,
        body: &Value,
        cx: &mut Context<Self>,
    ) -> bool {
        if key == LIST_KEY {
            let list: Vec<FriendInvite> = body
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(parse_invite)
                .collect();
            CACHE.with(|c| {
                let mut st = c.borrow_mut();
                st.loading = false;
                st.invites = list;
            });
            cx.notify();
            return true;
        }
        if key == CREATE_KEY {
            if let Some(inv) = parse_invite(&body["body"]).or_else(|| parse_invite(body)) {
                CACHE.with(|c| c.borrow_mut().invites.push(inv));
                self.put_app_toast("Created Friend Code!".to_owned(), true, cx);
            }
            cx.notify();
            return true;
        }
        if key == REVOKE_KEY {
            CACHE.with(|c| c.borrow_mut().invites.clear());
            self.put_app_toast("Revoked all Friend Codes.".to_owned(), true, cx);
            cx.notify();
            return true;
        }
        false
    }

    pub(in crate::ui) fn friend_codes_section(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !on() {
            return None;
        }
        let need_fetch = CACHE.with(|c| !c.borrow().requested);
        if need_fetch {
            self.friend_codes_fetch();
        }
        let (loading, invites, copied_code) = CACHE.with(|c| {
            let st = c.borrow();
            (st.loading, st.invites.clone(), st.copied_code.clone())
        });

        Some(
            div()
                .pt(px(20.))
                .pb(px(20.))
                .px(px(30.))
                .border_b_1()
                .border_color(color("--border-subtle"))
                .flex()
                .flex_col()
                .gap(px(12.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.))
                        .child(
                            div()
                                .text_size(px(16.))
                                .line_height(px(20.))
                                .font_weight(FontWeight(700.))
                                .text_color(color("--text-strong"))
                                .child(format!("Your Friend Codes \u{2014} {}", invites.len())),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .child(
                                    super::action_chip(
                                        "fc-create",
                                        "Create Friend Code",
                                        true,
                                        false,
                                    )
                                    .on_click(cx.listener(
                                        |this, _, _, _| {
                                            let _ = this.requests.send(Request::Rest {
                                                key: Some(CREATE_KEY.to_owned()),
                                                method: reqwest::Method::POST,
                                                route: "/users/@me/invites".to_owned(),
                                                body: Some(serde_json::json!({})),
                                            });
                                        },
                                    )),
                                )
                                .when(!invites.is_empty(), |row| {
                                    row.child(
                                        super::action_chip("fc-revoke", "Revoke All", false, true)
                                            .on_click(cx.listener(|this, _, _, _| {
                                                let _ = this.requests.send(Request::Rest {
                                                    key: Some(REVOKE_KEY.to_owned()),
                                                    method: reqwest::Method::DELETE,
                                                    route: "/users/@me/invites".to_owned(),
                                                    body: None,
                                                });
                                            })),
                                    )
                                }),
                        ),
                )
                .when(loading, |col| {
                    col.child(
                        div()
                            .text_size(px(13.))
                            .text_color(color("--text-muted"))
                            .child("Loading..."),
                    )
                })
                .when(!loading && invites.is_empty(), |col| {
                    col.child(
                        div()
                            .text_size(px(13.))
                            .text_color(color("--text-muted"))
                            .child("You don't have any friend codes yet."),
                    )
                })
                .when(!invites.is_empty(), |col| {
                    col.child(div().flex().flex_wrap().gap(px(10.)).children(
                        invites.into_iter().map(|inv| {
                            let code_copy = inv.code.clone();
                            let copied = copied_code.as_deref() == Some(inv.code.as_str());
                            let meta = format_invite_meta(&inv);
                            div()
                                .id(SharedString::from(format!("fc-card-{}", inv.code)))
                                .w(px(260.))
                                .p(px(10.))
                                .rounded(px(8.))
                                .bg(color("--background-surface-high"))
                                .border_1()
                                .border_color(color("--border-subtle"))
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(8.))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w(px(0.))
                                        .flex()
                                        .flex_col()
                                        .child(
                                            div()
                                                .text_size(px(14.))
                                                .font_weight(FontWeight(700.))
                                                .text_color(color("--text-strong"))
                                                .truncate()
                                                .child(inv.code),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(11.))
                                                .text_color(color("--text-muted"))
                                                .truncate()
                                                .child(meta),
                                        ),
                                )
                                .child(
                                    super::action_chip(
                                        SharedString::from(format!("fc-copy-{code_copy}")),
                                        if copied { "Copied!" } else { "Copy" },
                                        !copied,
                                        false,
                                    )
                                    .on_click(cx.listener(
                                        move |_, _, _, cx| {
                                            cx.write_to_clipboard(ClipboardItem::new_string(
                                                format!("https://discord.gg/{code_copy}"),
                                            ));
                                            CACHE.with(|c| {
                                                c.borrow_mut().copied_code =
                                                    Some(code_copy.clone());
                                            });
                                            cx.notify();
                                        },
                                    )),
                                )
                        }),
                    ))
                })
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_friend_invite_summary() {
        let inv = FriendInvite {
            code: "abcXYZ".into(),
            uses: 2,
            max_uses: 5,
            expires_at: "2026-12-01T12:00:00Z".into(),
        };
        let meta = format_invite_meta(&inv);
        assert!(meta.contains("2/5 uses"));
        assert!(!on());
    }
}
