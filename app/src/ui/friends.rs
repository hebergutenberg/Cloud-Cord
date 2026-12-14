//! The Friends page: the tab bar (Online, All, Pending while requests wait, Add Friend), the people column with its
//! search, and Add Friend's form. Measured in `design/dom/friends/*-darker-cozy.json` and `home/friends-darker-cozy`.
//! Requests: `POST /users/@me/relationships {username, discriminator, note}` (module 49229, `relationship_write.rs`),
//! accept with `PUT /users/@me/relationships/{id}`, ignore, cancel and remove with `DELETE` on the same route; a DM
//! opens with `POST /users/@me/channels {recipients}` when none exists.

use super::motion::{self, Transitions as _};
use super::tooltip::{Side, Tip};
use super::{Root, avatar_source, color, editor_style, icon, status_label};
use crate::editor::{Editor, EditorEvent};
use crate::net::Request;
use crate::parity::Parity;
use dc_state::{Id, User};
use gpui::{
    AnyElement, Context, Entity, Focusable, FontWeight, IntoElement, SharedString, Subscription,
    Window, deferred, div, img, prelude::*, px, svg,
};
use serde_json::json;

pub(super) const RELATIONSHIP_FRIEND: u64 = 1;
pub(super) const RELATIONSHIP_INCOMING: u64 = 3;
pub(super) const RELATIONSHIP_OUTGOING: u64 = 4;
const NOTE_LIMIT: usize = 120;
pub(super) const FRIEND_REQUEST_KEY: &str = "friend-request:";
pub(super) const OPEN_DM_KEY: &str = "open-dm";
const WUMPUS: &str = "https://discordapp.com/assets/25c27c1328c986f6.svg";

/// `getRelationshipCounts` of the four kinds `Az` reads: friends, incoming and outgoing requests, and blocked.
pub(super) fn no_relationships(
    relationships: &std::collections::HashMap<dc_state::Id, u64>,
) -> bool {
    !relationships.values().any(|kind| {
        matches!(
            *kind,
            RELATIONSHIP_FRIEND | RELATIONSHIP_INCOMING | RELATIONSHIP_OUTGOING | 2
        )
    })
}

// 396478 and friendsEmpty_Bb-Yop: the 440px note wrapper fills the remaining people column.
fn friends_empty(note: &'static str) -> gpui::Div {
    friends_empty_with(note, None)
}

/// The same, with what follows the note (All's Add Friend button).
fn friends_empty_with(note: &'static str, after: Option<AnyElement>) -> gpui::Div {
    div()
        .parity("friends-empty")
        .flex_1()
        .min_h(px(0.))
        .w_full()
        .flex()
        .justify_center()
        .items_center()
        .child(
            div()
                .w_full()
                .max_w(px(440.))
                .h_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .child(
                    div().max_w(px(440.)).child(
                        div()
                            .parity("friends-empty-note")
                            .mt(px(8.))
                            .text_size(px(16.))
                            .line_height(px(20.))
                            .font_weight(FontWeight(400.))
                            .text_color(color("--text-muted"))
                            .text_center()
                            .child(note),
                    ),
                )
                .children(after),
        )
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum FriendsTab {
    #[default]
    Online,
    All,
    Pending,
    Implicit,
    Add,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum FriendRequestError {
    Generic,
    IncomingDisabled(String),
    TooManyFriends,
    AlreadyFriends,
    LimitedAccess,
    TooManyBlocked,
    TooManyPending,
    InvalidNote,
}

/// Add Friend's two fields and what the last request answered.
pub(crate) struct AddFriend {
    pub name: Entity<Editor>,
    pub note: Entity<Editor>,
    _events: [Subscription; 2],
    /// `Ok(username)` after a sent request, `Err(reason)` after a refused one.
    pub result: Option<Result<String, FriendRequestError>>,
}

/// The people column's search field.
pub(crate) struct PeopleSearch {
    pub field: Entity<Editor>,
    _events: Subscription,
    pub query: String,
}

/// A friend row's open menu (Start Video Call, Start Voice Call, Remove Friend).
#[derive(Clone, Copy, Debug)]
pub(crate) struct FriendMenu {
    pub user: Id,
    pub at: gpui::Point<gpui::Pixels>,
}

impl Root {
    #[cfg(feature = "capture")]
    pub(crate) fn script_friends_tab(
        &mut self,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> String {
        if self.guild.is_some()
            || self.channel.is_some()
            || std::env::var("CLOUDCORD_NO_SETTINGS_WRITE").as_deref() != Ok("1")
        {
            return "friends tab requires Home and settings-write guard".into();
        }
        let tab = match name {
            "all" => FriendsTab::All,
            "online" => FriendsTab::Online,
            "pending" => FriendsTab::Pending,
            "implicit" => FriendsTab::Implicit,
            "add" => FriendsTab::Add,
            _ => return "usage: friends all | online | pending | add".into(),
        };
        self.set_friends_tab(tab, window, cx);
        format!("friends tab: {name}")
    }

    pub(super) fn set_friends_tab(
        &mut self,
        tab: FriendsTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.select_friends_tab(tab, cx);
        if tab == FriendsTab::Add
            && let Some(form) = self.add_friend.as_ref()
        {
            window.focus(&form.name.read(cx).focus_handle(cx), cx);
        }
        cx.notify();
    }

    /// Module 596339 `Az`: with no friend, no request either way and nobody blocked, the page moves to Add Friend
    /// (`transitionToSection(ADD_FRIEND)`); otherwise the chosen section stays, even when its tab is hidden.
    pub(super) fn friends_fall_back_to_add(&mut self, cx: &mut Context<Self>) {
        if self.friends_tab != FriendsTab::Add && no_relationships(&self.stores.relationships) {
            self.select_friends_tab(FriendsTab::Add, cx);
        }
    }

    /// The section change of `set_friends_tab`, without moving the focus.
    fn select_friends_tab(&mut self, tab: FriendsTab, cx: &mut Context<Self>) {
        self.friends_tab = tab;
        if tab == FriendsTab::Add {
            self.request_image("friends-wumpus".to_owned(), WUMPUS.to_owned());
        } else {
            for (user, _) in self.people_rows().1 {
                let (key, url) = avatar_source(&user);
                self.request_image(key, url);
            }
        }
        if tab == FriendsTab::Add && self.add_friend.is_none() {
            let name = cx.new(|cx| {
                let mut editor = Editor::new(editor_style(), cx);
                editor.set_placeholder_message("Enter a username");
                editor
            });
            let note = cx.new(|cx| {
                let mut editor = Editor::new(editor_style(), cx);
                editor.set_placeholder_message("Personalize your request (Optional)");
                editor
            });
            // Enter submits the form; the editor empties itself on Enter, so the text goes back first.
            let name_events = cx.subscribe(&name, |this, editor, event: &EditorEvent, cx| {
                match event {
                    EditorEvent::Submit(text) => {
                        editor.update(cx, |editor, _| editor.set_text(text));
                        this.send_friend_request(cx);
                    }
                    EditorEvent::Edited => {
                        if let Some(form) = this.add_friend.as_mut() {
                            form.result = None;
                        }
                    }
                    EditorEvent::Cancel => {}
                }
                cx.notify();
            });
            let note_events = cx.subscribe(&note, |this, editor, event: &EditorEvent, cx| {
                if let EditorEvent::Submit(text) = event {
                    editor.update(cx, |editor, _| editor.set_text(text));
                    this.send_friend_request(cx);
                }
                cx.notify();
            });
            self.add_friend = Some(AddFriend {
                name,
                note,
                _events: [name_events, note_events],
                result: None,
            });
        }
    }

    fn people_search_field(&mut self, cx: &mut Context<Self>) -> Entity<Editor> {
        if let Some(search) = self.people_search.as_ref() {
            return search.field.clone();
        }
        let field = cx.new(|cx| {
            let mut editor = Editor::new(editor_style(), cx);
            editor.set_placeholder_message("Search");
            editor
        });
        let events = cx.subscribe(&field, |this, editor, event: &EditorEvent, cx| {
            if let (EditorEvent::Edited, Some(search)) = (event, this.people_search.as_mut()) {
                search.query = editor.read(cx).text().to_owned();
            }
            cx.notify();
        });
        self.people_search = Some(PeopleSearch {
            field: field.clone(),
            _events: events,
            query: String::new(),
        });
        field
    }

    /// Send Friend Request (module 596339 with module 237309): a tag or note refused before sending shows its
    /// reason at once; otherwise the request goes with the page's location.
    pub(super) fn send_friend_request(&mut self, cx: &mut Context<Self>) {
        let Some(form) = self.add_friend.as_ref() else {
            return;
        };
        let raw = form.name.read(cx).text().to_owned();
        if raw.trim().is_empty() {
            return;
        }
        let raw_note = form.note.read(cx).text().to_owned();
        match super::relationship_write::add_friend_request(&raw, &raw_note) {
            Ok(prepared) => self.send_relationship_write(
                format!("{FRIEND_REQUEST_KEY}{}", prepared.tag),
                super::relationship_write::PendingWrite {
                    method: reqwest::Method::POST,
                    route: "/users/@me/relationships".to_owned(),
                    body: prepared.body,
                    location: super::relationship_write::location::ADD_FRIEND,
                    user: None,
                    previous: None,
                    tag: Some(prepared.tag),
                },
            ),
            Err(reason) => self.friend_request_failed(reason),
        }
        cx.notify();
    }

    /// Answers to this page's REST calls; true when `key` was one of them.
    pub(super) fn friends_fetched(
        &mut self,
        key: &str,
        report: &serde_json::Value,
        cx: &mut Context<Self>,
    ) -> bool {
        let ok = report["ok"].as_bool().unwrap_or(false);
        if key == OPEN_DM_KEY {
            if ok {
                self.stores.add_private_channel(&report["body"]);
                if let Some(channel) = report["body"]["id"]
                    .as_str()
                    .and_then(|id| id.parse::<Id>().ok())
                {
                    self.select_home(Some(channel));
                    if let Some(video) = self.pending_call.take() {
                        self.start_call(channel, video, true, cx);
                    }
                }
            }
            self.pending_call = None;
            cx.notify();
            return true;
        }
        #[cfg(feature = "capture")]
        if key == super::group_manage::SOLO_KEY {
            if ok {
                self.stores.add_private_channel(&report["body"]);
                if let Some(channel) = report["body"]["id"]
                    .as_str()
                    .and_then(|id| id.parse::<Id>().ok())
                {
                    super::group_manage::set_solo(channel);
                    self.select_home(Some(channel));
                }
            }
            cx.notify();
            return true;
        }
        false
    }

    /// Add Friend's reason for a refused request, under its field.
    pub(super) fn friend_request_failed(&mut self, reason: FriendRequestError) {
        if let Some(form) = self.add_friend.as_mut() {
            form.result = Some(Err(reason));
        }
    }

    /// The answer to a friend request from the network side.
    pub(super) fn friend_request_answered(
        &mut self,
        outcome: Result<String, FriendRequestError>,
        cx: &mut Context<Self>,
    ) {
        if let Some(form) = self.add_friend.as_ref()
            && outcome.is_ok()
        {
            // Cleared first: clearing reports an edit, which drops the last result.
            form.name.update(cx, |editor, _| editor.set_text(""));
            form.note.update(cx, |editor, _| editor.set_text(""));
        }
        if let Some(form) = self.add_friend.as_mut() {
            form.result = Some(outcome);
        }
        cx.notify();
    }

    /// The DM with `user`, opened; created first when there is none.
    pub(super) fn open_dm_with(&mut self, user: Id, cx: &mut Context<Self>) {
        let existing = self
            .stores
            .private_channels
            .iter()
            .find(|channel| channel.recipients == [user])
            .map(|channel| channel.id);
        match existing {
            Some(channel) => self.select_home(Some(channel)),
            None => {
                let _ = self.requests.send(Request::Rest {
                    key: Some(OPEN_DM_KEY.to_owned()),
                    method: reqwest::Method::POST,
                    route: "/users/@me/channels".to_owned(),
                    body: Some(json!({"recipients": [user.to_string()]})),
                });
            }
        }
        cx.notify();
    }

    /// `blockUser` / `removeRelationship` of module 49229: `PUT /users/@me/relationships/{id}` with `{type: 2}` to
    /// block, `DELETE` otherwise (a friend request is `add_friend`). The store changes at once; the gateway's
    /// RELATIONSHIP events confirm it.
    pub(super) fn set_relationship(&mut self, user: Id, block: bool, cx: &mut Context<Self>) {
        let _ = self.requests.send(Request::Rest {
            key: None,
            method: if block {
                reqwest::Method::PUT
            } else {
                reqwest::Method::DELETE
            },
            route: format!("/users/@me/relationships/{user}"),
            body: block.then(|| json!({"type": 2})),
        });
        if block {
            self.stores.relationships.insert(user, 2);
        } else {
            // Not in the pinned client: RelationshipNotifier keeps quiet about a removal of your own.
            super::plugin_hooks::relationship_removed_by_you(Some(user), None, None);
            self.stores.relationships.remove(&user);
        }
        self.stores.clear_relationship_request_flags(user);
        self.rebuild_rows();
        cx.notify();
    }

    /// Ignore, cancel and remove are `DELETE` on the relationship (accept is `accept_friend_request`).
    fn remove_relationship(&mut self, user: Id) {
        let _ = self.requests.send(Request::Rest {
            key: None,
            method: reqwest::Method::DELETE,
            route: format!("/users/@me/relationships/{user}"),
            body: None,
        });
        // Not in the pinned client: RelationshipNotifier keeps quiet about a removal of your own.
        super::plugin_hooks::relationship_removed_by_you(Some(user), None, None);
        self.stores.relationships.remove(&user);
        self.stores.clear_relationship_request_flags(user);
    }

    fn people_rows(&self) -> (String, Vec<(User, u64)>) {
        let query = self
            .people_search
            .as_ref()
            .map(|search| search.query.trim().to_lowercase())
            .unwrap_or_default();
        let matches = |user: &User| {
            query.is_empty()
                || self
                    .nickname_for(user.id)
                    .is_some_and(|name| name.to_lowercase().contains(&query))
                || user.display_name().to_lowercase().contains(&query)
                || user.username.to_lowercase().contains(&query)
        };
        match self.friends_tab {
            FriendsTab::Online | FriendsTab::Add => {
                let list: Vec<(User, u64)> = self
                    .stores
                    .online_friends()
                    .into_iter()
                    .filter(|user| matches(user))
                    .map(|user| (user.clone(), RELATIONSHIP_FRIEND))
                    .collect();
                (dc_intl::t!("BagU2U", online = list.len().to_string()), list)
            }
            FriendsTab::All => {
                let list: Vec<(User, u64)> = self
                    .stores
                    .friends()
                    .into_iter()
                    .filter(|user| matches(user))
                    .map(|user| (user.clone(), RELATIONSHIP_FRIEND))
                    .collect();
                (dc_intl::t!("rHRrhC", count = list.len().to_string()), list)
            }
            FriendsTab::Pending => {
                // Module 596339 `m`: Received (incoming) first, then Sent, each under its own title.
                let list = pending_people_rows(&self.stores, matches);
                let (received, sent) = pending_section_counts(&list);
                let title = if received > 0 {
                    dc_intl::t!("g+3FIa", count = received.to_string())
                } else {
                    dc_intl::t!("npJsRl", count = sent.to_string())
                };
                (title, list)
            }
            FriendsTab::Implicit => (
                "IMPLICIT".to_owned(),
                self.implicit_relationships_rows()
                    .into_iter()
                    .filter(|(user, _)| matches(user))
                    .collect(),
            ),
        }
    }

    fn has_pending(&self) -> bool {
        #[cfg(feature = "capture")]
        if self.capture_requests.is_some_and(|count| count > 0) {
            return true;
        }
        self.stores
            .relationships
            .values()
            .any(|kind| matches!(*kind, RELATIONSHIP_INCOMING | RELATIONSHIP_OUTGOING))
    }

    fn person_row(
        &self,
        user: &User,
        kind: u64,
        probe: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if let Some((key, url)) = missing_person_avatar(user, &self.images) {
            self.want_image(key, url, cx);
        }
        let status = self.stores.status(user.id).to_owned();
        let id = user.id;
        let group = SharedString::from(format!("friend-{}", user.id));
        let menu_open = self.friend_menu.is_some_and(|menu| menu.user == id);
        // `actionButton_5GqXgh`: base-lower, the lowest base while the row is hovered or its menu is open.
        let action = |name: &'static str, key: String, tint: &'static str| {
            div()
                .id(SharedString::from(key))
                .when(probe && name == "chat_bubble", |button| {
                    button.parity("friend-message-action")
                })
                .size(px(36.))
                .rounded_full()
                .bg(if menu_open {
                    color("--background-base-lowest")
                } else {
                    color("--background-base-lower")
                })
                .group_hover(group.clone(), |style| {
                    style.bg(color("--background-base-lowest"))
                })
                // `.actionButton_5GqXgh:hover` the hovered text colour (accept green, deny red), `:active` the active
                // background and text colour (827776); the icon follows the button's colour.
                .text_color(color(tint))
                .hover(move |style| style.text_color(color(action_hover_token(name))))
                .active(|style| {
                    style
                        .bg(color("--interactive-background-active"))
                        .text_color(color("--interactive-text-active"))
                })
                .cursor_pointer()
                .flex()
                .items_center()
                .justify_center()
                .child(
                    gpui::svg()
                        .path(format!("icons/{name}.svg"))
                        .size(px(20.))
                        .flex_none(),
                )
        };
        let subtitle = match kind {
            RELATIONSHIP_INCOMING => {
                let base = dc_intl::tr("Incoming Friend Request");
                match super::plugin_hooks::sort_friends::date_suffix(
                    self.stores.relationship_since.get(&id).map(String::as_str),
                ) {
                    Some(date) => format!("{base} — {date}"),
                    None => base.to_owned(),
                }
            }
            RELATIONSHIP_OUTGOING => {
                let base = dc_intl::tr("Outgoing Friend Request");
                match super::plugin_hooks::sort_friends::date_suffix(
                    self.stores.relationship_since.get(&id).map(String::as_str),
                ) {
                    Some(date) => format!("{base} — {date}"),
                    None => base.to_owned(),
                }
            }
            _ => status_label(&status).to_owned(),
        };
        let actions: Vec<AnyElement> = match kind {
            RELATIONSHIP_INCOMING => vec![
                action(
                    "friend_accept",
                    format!("accept-{id}"),
                    "--interactive-text-default",
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.accept_friend_request(id, super::relationship_write::location::FRIENDS, cx);
                }))
                .into_any_element(),
                action(
                    "friend_ignore",
                    format!("ignore-{id}"),
                    "--interactive-text-default",
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.remove_relationship(id);
                    cx.notify();
                }))
                .into_any_element(),
            ],
            RELATIONSHIP_OUTGOING => vec![
                action(
                    "friend_ignore",
                    format!("cancel-{id}"),
                    "--interactive-text-default",
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.remove_relationship(id);
                    cx.notify();
                }))
                .into_any_element(),
            ],
            _ => vec![
                self.with_tip(
                    format!("friend-message-{id}"),
                    Tip::text(dc_intl::tr("Message"), Side::Top),
                    action(
                        "chat_bubble",
                        format!("message-{id}"),
                        "--interactive-text-default",
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.open_dm_with(id, cx);
                    })),
                    cx,
                )
                .into_any_element(),
                self.with_tip(
                    format!("friend-more-{id}"),
                    Tip::text(dc_intl::tr("More"), Side::Top),
                    action(
                        "more_dots",
                        format!("more-{id}"),
                        "--interactive-text-default",
                    )
                    .on_click(cx.listener(
                        move |this, event: &gpui::ClickEvent, _, cx| {
                            cx.stop_propagation();
                            this.friend_menu = Some(FriendMenu {
                                user: id,
                                at: event.position(),
                            });
                            cx.notify();
                        },
                    )),
                    cx,
                )
                .into_any_element(),
            ],
        };
        div()
            .relative()
            .w_full()
            .min_w(px(0.))
            .pt(px(1.))
            .pl(px(14.))
            .pr(px(26.))
            .child(
                div()
                    .absolute()
                    .left(px(30.))
                    .right(px(36.))
                    .top(px(0.))
                    .h(px(1.))
                    .bg(color("--background-mod-subtle")),
            )
            .child(
                div()
                    .id(SharedString::from(format!("person-{id}")))
                    .when(probe, |row| row.parity("friend-person-row"))
                    .group(group.clone())
                    .on_hover(self.avatar_hover(group.to_string(), cx))
                    .h(px(61.))
                    .px(px(10.))
                    .rounded(px(8.))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .when(menu_open, |this| this.bg(color("--background-mod-normal")))
                    .hover(|style| style.bg(color("--background-mod-subtle")))
                    .rule(motion::Rule::PeopleRow)
                    // A person's row opens the same user menu as their name does elsewhere (a row of the people
                    // list has no server behind it).
                    .on_mouse_up(
                        gpui::MouseButton::Right,
                        cx.listener(move |this, event: &gpui::MouseUpEvent, _, cx| {
                            this.open_context_menu(
                                super::context_menu::Target::User {
                                    user: id,
                                    guild: None,
                                },
                                event.position,
                                cx,
                            );
                            cx.stop_propagation();
                        }),
                    )
                    .when(kind == RELATIONSHIP_FRIEND, |this| {
                        this.on_click(cx.listener(move |this, _, _, cx| this.open_dm_with(id, cx)))
                    })
                    // A pending request opens the person's profile.
                    .when(kind != RELATIONSHIP_FRIEND, |this| {
                        this.on_click(cx.listener(move |this, _, window, cx| {
                            this.open_full_profile(id, window, cx)
                        }))
                    })
                    .child(self.decorated_avatar_custom(
                        user,
                        super::member_avatars::AvatarOptions {
                            guild: None,
                            status: if kind == RELATIONSHIP_FRIEND {
                                &status
                            } else {
                                super::member_avatars::HIDDEN_STATUS
                            },
                            size: super::member_avatars::Size::Member,
                            probe: false,
                            hovered: self.avatar_hovered(&group),
                            only_animate_decoration_on_hover: true,
                            typing: false,
                            avatar_override: None,
                            decoration_override: None,
                            speaking_ring: None,
                            tile_scope: "friend-row",
                        },
                        cx,
                    ))
                    .child(
                        div()
                            .ml(px(12.))
                            .min_w(px(0.))
                            .overflow_hidden()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .child(
                                        div()
                                            .line_height(px(20.))
                                            .font_weight(FontWeight(600.))
                                            .text_color(color("--text-strong"))
                                            .child(super::name_styles::name(
                                                format!("friend-name-{}", user.id),
                                                self.dm_display_name(user),
                                                self.name_styles(user, None).as_ref(),
                                                super::name_styles::Display::Font,
                                            )),
                                    )
                                    // `guildTag_` chiplet (frame friends/tab-all): the server tag 4px after the name,
                                    // before the hover username.
                                    .children(
                                        user.tag
                                            .as_ref()
                                            .map(|tag| self.server_tag_chip(tag).ml(px(4.))),
                                    )
                                    .child({
                                        let (shown, concealed) = self.profile_username(user);
                                        self.streamer_tip(
                                            format!("friend-username-streamer-{}", user.id),
                                            concealed,
                                            div()
                                                .ml(px(5.))
                                                .opacity(0.)
                                                .group_hover(group, |style| style.opacity(1.))
                                                .text_size(px(14.))
                                                .line_height(px(16.))
                                                .font_weight(FontWeight(500.))
                                                .text_color(color("--text-default"))
                                                .child(shown),
                                            cx,
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .text_size(px(14.))
                                    .line_height(px(17.5))
                                    .font_weight(FontWeight(500.))
                                    .text_color(color("--text-muted"))
                                    .child(if kind == RELATIONSHIP_FRIEND {
                                        self.presence_line(user, None, false).unwrap_or_else(|| {
                                            div().child(subtitle.clone()).into_any_element()
                                        })
                                    } else {
                                        div().child(subtitle).into_any_element()
                                    }),
                            ),
                    )
                    .child(div().flex_1())
                    .child(div().flex_none().flex().gap(px(10.)).children(actions)),
            )
            .into_any_element()
    }

    pub(super) fn friends_header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let current = self.friends_tab;
        let requests = self.friend_request_count();
        let implicit_tab = self.implicit_friends_tab_button(current == FriendsTab::Implicit, cx);
        let tab = |id: &'static str, label: &'static str, which: FriendsTab| {
            let active = current == which;
            div()
                .id(id)
                // `item_6zZYhF`: `flex-shrink: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap`.
                .flex_none()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .mx(px(8.))
                .h(px(32.))
                .px(px(12.))
                .py(px(4.))
                .rounded(px(8.))
                .cursor_pointer()
                .flex()
                .items_center()
                .line_height(px(20.))
                .font_weight(FontWeight(500.))
                .when(active, |this| {
                    this.bg(color("--background-mod-strong"))
                        .text_color(color("--text-strong"))
                })
                .when(!active, |this| {
                    this.text_color(color("--interactive-text-default"))
                        .hover(|style| style.bg(color("--background-mod-subtle")))
                })
                .rule(motion::Rule::TabItem)
                .on_click(
                    cx.listener(move |this, _, window, cx| this.set_friends_tab(which, window, cx)),
                )
                .child(label)
                .children(if which == FriendsTab::Pending {
                    super::unread_badges::animated_number(
                        super::motion::key("friends-pending-badge"),
                        requests,
                        "--badge-notification-background",
                        Some("pending-request-badge"),
                    )
                    .map(|badge| badge.ml(px(8.)))
                } else {
                    None
                })
        };
        let adding = current == FriendsTab::Add;
        div()
            .parity_below("chat-header", 1.)
            .flex_none()
            .h(px(49.))
            .border_b_1()
            .border_color(color("--background-mod-subtle"))
            .pl(px(22.))
            .pr(px(8.))
            .flex()
            .items_center()
            .bg(super::settings::client_theme::header_bar_background())
            .child(icon("friends_header", 20., "--channels-default"))
            .child(
                div()
                    .ml(px(6.))
                    .line_height(px(20.))
                    .font_weight(FontWeight(500.))
                    .text_color(color("--text-strong"))
                    .child(dc_intl::tr("Friends")),
            )
            .child(
                div()
                    .ml(px(12.))
                    .size(px(4.))
                    .rounded_full()
                    .bg(color("--background-mod-strong")),
            )
            .child(div().flex_none().w(px(4.)))
            .when(self.stores.has_online_friends(), |header| {
                header.child(tab(
                    "friends-online",
                    dc_intl::tr("Online"),
                    FriendsTab::Online,
                ))
            })
            .when(self.stores.has_friends(), |header| {
                header.child(tab("friends-all", dc_intl::tr("All"), FriendsTab::All))
            })
            .children(implicit_tab)
            .when(self.has_pending(), |this| {
                this.child(tab(
                    "friends-pending",
                    dc_intl::tr("Pending"),
                    FriendsTab::Pending,
                ))
            })
            .child(
                // `addFriend_zrUwGA`: brand fill, or while open a 16% brand tint with brand text.
                div()
                    .id("friends-add")
                    .mx(px(8.))
                    .h(px(32.))
                    .px(px(12.))
                    .rounded(px(8.))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .line_height(px(20.))
                    .font_weight(FontWeight(500.))
                    .when(adding, |this| {
                        this.bg(color("--opacity-blurple-16"))
                            .text_color(color("--text-brand"))
                    })
                    // `.tabBar .addFriend:hover` and `:active` (599618); `[aria-selected=true]` keeps its tint on hover.
                    .when(!adding, |this| {
                        this.bg(color("--control-primary-background-default"))
                            .text_color(color("--white"))
                            .hover(|style| {
                                style
                                    .bg(color("--control-primary-background-hover"))
                                    .text_color(color("--status-positive-text"))
                            })
                    })
                    .active(|style| style.bg(color("--control-primary-background-active")))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.set_friends_tab(FriendsTab::Add, window, cx)
                    }))
                    .child(dc_intl::tr("Add Friend")),
            )
            .child(div().flex_1())
            // `toolbar_ybUK7Z` (8px in) holding `inviteToolbar_zrUwGA` (8px out): New Group DM, a 32px button.
            // Module 596339 gives it the "New Group DM" tooltip (`HfOgA/`), below as module 753190 places it; the
            // icon brightens under the pointer as the other header tools.
            .child(
                div()
                    .pl(px(8.))
                    .pr(px(8.))
                    .child(
                        self.with_tip(
                            "new-group-dm",
                            Tip::text(dc_intl::t("HfOgA/"), Side::Bottom),
                            div()
                                .id("new-group-dm")
                                .group("new-group-dm")
                                .size(px(32.))
                                .cursor_pointer()
                                .flex()
                                .items_center()
                                .justify_center()
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.tip = None;
                                    this.open_group_dm_picker(window, cx);
                                }))
                                .child(
                                    icon("new_group", 20., "--text-muted").group_hover(
                                        "new-group-dm",
                                        |style| {
                                            style.text_color(color("--interactive-text-default"))
                                        },
                                    ),
                                ),
                            cx,
                        ),
                    )
                    .when(
                        super::plugin_hooks::export_messages::export_contacts_on(),
                        |bar| {
                            bar.child(
                                div().pl(px(8.)).child(
                                    self.with_tip(
                                        "export-contacts",
                                        Tip::text("Export Contacts", Side::Bottom),
                                        div()
                                            .id("export-contacts")
                                            .group("export-contacts")
                                            .size(px(32.))
                                            .cursor_pointer()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.tip = None;
                                                this.export_contacts(cx);
                                            }))
                                            .child(
                                                icon("clips_download", 20., "--text-muted")
                                                    .group_hover("export-contacts", |style| {
                                                        style.text_color(color(
                                                            "--interactive-text-default",
                                                        ))
                                                    }),
                                            ),
                                        cx,
                                    ),
                                ),
                            )
                        },
                    ),
            )
    }

    /// `addFriendInputWrapper`, measured in `friends/tab-add-friend`: header 30px in, 20px down; the form 8px
    /// under the title; the wrapper 16px under the subtitle with the username row (56) over the note (91).
    fn add_friend_form(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(form) = self.add_friend.as_ref() else {
            return div().into_any_element();
        };
        let typed = !form.name.read(cx).text().trim().is_empty();
        let note_length = form.note.read(cx).text().chars().count();
        let failed = matches!(form.result, Some(Err(_)));
        let wumpus = self.images.get("friends-wumpus").cloned();
        let line = |tint: &'static str| {
            div()
                .mt(px(8.))
                .text_size(px(14.))
                .line_height(px(18.))
                .text_color(color(tint))
        };
        let helper: AnyElement = match &form.result {
            // `Rtl1Ep`: "Success! Your friend request to **{discordTag}** was sent."
            Some(Ok(username)) => line("--text-feedback-positive")
                .child(super::bold_message(
                    "Rtl1Ep",
                    &[("discordTag", username.into())],
                    FontWeight(600.),
                ))
                .into_any_element(),
            Some(Err(err)) => {
                let row = line("--text-feedback-critical");
                match err {
                    FriendRequestError::IncomingDisabled(tag) => row.child(super::bold_message(
                        "Oxe6Ur",
                        &[("discordTag", tag.into())],
                        FontWeight(600.),
                    )),
                    FriendRequestError::TooManyFriends => row.child(dc_intl::t("tnBalD")),
                    FriendRequestError::AlreadyFriends => row.child(dc_intl::t("VNLneq")),
                    FriendRequestError::LimitedAccess => row.child(dc_intl::t("EouHwv")),
                    FriendRequestError::TooManyBlocked => row.child(dc_intl::t("sIGo1i")),
                    FriendRequestError::TooManyPending => row.child(dc_intl::t("k1K15p")),
                    FriendRequestError::InvalidNote => row.child(dc_intl::t("ckHwck")),
                    FriendRequestError::Generic => row.child(dc_intl::t("paDJBM")),
                }
                .into_any_element()
            }
            None => line("--text-subtle")
                .child(dc_intl::tr(
                    "What you write here will also show up in your DM if you become friends.",
                ))
                .into_any_element(),
        };
        let heading = |text: &'static str| {
            div()
                .h(px(24.))
                .text_size(px(20.))
                .line_height(px(24.))
                .font_weight(FontWeight(600.))
                .text_color(color("--text-strong"))
                .child(text)
        };
        let body_text = |text: &'static str| {
            div()
                .line_height(px(20.))
                .font_weight(FontWeight(500.))
                .text_color(color("--text-default"))
                .child(text)
        };
        let send = div()
            .parity_with_border("send-friend-request", 1.)
            .id("send-friend-request")
            .ml(px(16.))
            .flex_none()
            .w(px(149.02))
            .h(px(32.))
            .rounded(px(8.))
            .border_1()
            .border_color(color("--control-primary-border-default"))
            .bg(color("--control-primary-background-default"))
            .when(!typed, |this| this.opacity(0.5))
            .when(typed, |this| {
                this.cursor_pointer()
                    .hover(|style| style.bg(color("--control-primary-background-hover")))
            })
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(14.))
            .line_height(px(18.))
            .font_weight(FontWeight(500.))
            .text_color(color("--white"))
            .on_click(cx.listener(|this, _, _, cx| this.send_friend_request(cx)))
            .child(dc_intl::tr("Send Friend Request"));
        let wrapper = div()
            .parity_with_border("add-friend-wrapper", 1.)
            .mt(px(16.))
            .px(px(12.))
            .rounded(px(16.))
            .border_1()
            .border_color(if failed {
                color("--border-feedback-critical")
            } else {
                color("--border-subtle")
            })
            .bg(if failed {
                color("--input-background-error-default")
            } else {
                color("--input-background-default")
            })
            .child(
                div()
                    .h(px(56.))
                    .py(px(2.))
                    .flex()
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .h(px(52.))
                            .py(px(4.))
                            .flex()
                            .items_center()
                            .child(div().w_full().child(form.name.clone())),
                    )
                    .child(send),
            )
            .child(
                div()
                    .h(px(91.))
                    .border_t_1()
                    .border_color(color("--border-subtle"))
                    .pt(px(12.))
                    .child(div().h(px(41.)).child(form.note.clone()))
                    .child(
                        div()
                            .mt(px(3.))
                            .h(px(22.))
                            .pt(px(4.))
                            .flex()
                            .justify_end()
                            .text_size(px(14.))
                            .line_height(px(18.))
                            .text_color(color("--text-subtle"))
                            .child(NOTE_LIMIT.saturating_sub(note_length).to_string()),
                    ),
            );
        div()
            .w_full()
            .min_w(px(0.))
            .flex()
            .flex_col()
            .child(
                div()
                    .pt(px(20.))
                    .pb(px(20.))
                    .px(px(30.))
                    .border_b_1()
                    .border_color(color("--border-subtle"))
                    .child(heading(dc_intl::tr("Add Friend")))
                    .child(
                        div()
                            .mt(px(8.))
                            .relative()
                            .child(body_text(dc_intl::tr("You can add friends with their Discord username.")))
                            .child(wrapper)
                            .child(helper)
                            // "Wumpus Waving", 84x72, 16px from right edge and 36px above the subtitle.
                            .children(wumpus.map(|image| {
                                div()
                                    .absolute()
                                    .right(px(16.))
                                    .top(px(-36.))
                                    .child(img(image).w(px(84.)).h(px(72.)))
                            })),
                    ),
            )
            .children(self.friend_codes_section(cx))
            .child(
                div()
                    .pt(px(20.))
                    .pb(px(20.))
                    .px(px(30.))
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(heading(dc_intl::tr("Other Places to Make Friends")))
                    .child(body_text(
                        dc_intl::tr("Don't have a username on hand? Check out our list of public servers that includes everything from gaming to cooking, music, anime and more."),
                    )),
            )
            .child(
                div().pl(px(20.)).child(
                    // `container_OlkxSE`: the Discover button, which opens server discovery.
                    div()
                        .parity_with_border("explore-servers", 1.)
                        .id("explore-servers")
                        .w(px(236.5))
                        .h(px(64.))
                        .py(px(1.))
                        .pl(px(6.))
                        .rounded(px(8.))
                        .border_1()
                        .border_color(color("--border-subtle"))
                        .bg(super::settings::client_theme::solid("--background-base-lower"))
                        .cursor_pointer()
                        .hover(|style| style.bg(color("--interactive-background-hover")))
                        .flex()
                        .items_center()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.open_discover(super::discover::Place::Servers, cx);
                        }))
                        .child(
                            div()
                                .ml(px(8.))
                                .size(px(36.))
                                .flex_none()
                                .rounded(px(8.))
                                .bg(color("--green-360"))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(icon("discover", 24., "--white")),
                        )
                        .child(
                            div()
                                .ml(px(8.))
                                .w(px(140.47))
                                .flex_none()
                                .text_center()
                                .line_height(px(20.))
                                .font_weight(FontWeight(500.))
                                .text_color(color("--text-default"))
                                .child(dc_intl::tr("Explore Discoverable Servers")),
                        )
                        .child(
                            div()
                                .w(px(14.03))
                                .h(px(20.))
                                .flex()
                                .items_center()
                                .child(icon("explore_arrow", 14., "--interactive-text-default")),
                        ),
                ),
            )
            .into_any_element()
    }

    /// The part of a people list of `count` rows to build, or `None` to build all of it. Only the sections whose rows
    /// are all alike are windowed: Pending puts a title between its rows.
    fn near_people(&self, count: usize) -> Option<NearPeople> {
        if self.friends_tab == FriendsTab::Pending || count <= PEOPLE_BUILT_UNMEASURED {
            return None;
        }
        let scroll = people_scroll();
        let viewport = scroll.bounds().size.height;
        // The first row is always built, so its height is the one every row had in the last layout.
        let row = scroll
            .bounds_for_item(0)
            .map(|bounds| bounds.size.height)
            .filter(|row| *row > px(0.) && viewport > px(1.));
        Some(match row {
            Some(row) => NearPeople {
                rows: near_people_rows(count, row, -scroll.offset().y, viewport),
                row,
                settled: true,
            },
            // Never laid out: the first rows now, the rest once their height is known.
            None => NearPeople {
                rows: 0..PEOPLE_BUILT_UNMEASURED,
                row: px(0.),
                settled: false,
            },
        })
    }

    pub(super) fn friends_people(&mut self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        if self.friends_tab == FriendsTab::Add {
            return self.add_friend_form(cx);
        }
        let field = self.people_search_field(cx);
        let search_focused = field.read(cx).focus_handle(cx).is_focused(window);
        let (label, people) = self.people_rows();
        let searching = self
            .people_search
            .as_ref()
            .is_some_and(|search| !search.query.is_empty());
        // 596339 returns the empty state before the search/list when the unfiltered section is empty.
        if people.is_empty() && !searching {
            // `Al` of module 596339: each section's note, and All's Add Friend button 20px under it.
            let note = match self.friends_tab {
                FriendsTab::Online => Some(dc_intl::t("v7HbiQ")),
                FriendsTab::Pending => Some(dc_intl::t("aCYQ+P")),
                FriendsTab::All => Some(dc_intl::t("Y4vMY8")),
                FriendsTab::Implicit => Some("No implicit relationships found."),
                FriendsTab::Add => None,
            };
            if let Some(note) = note {
                let all = self.friends_tab == FriendsTab::All;
                let add = all.then(|| {
                    // `button_Bb-Yop`: 20px under the note.
                    div()
                        .id("friends-empty-add")
                        .mt(px(20.))
                        .h(px(40.))
                        .px(px(15.))
                        .rounded(px(8.))
                        .border_1()
                        .border_color(color("--control-primary-border-default"))
                        .bg(color("--control-primary-background-default"))
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .line_height(px(20.))
                        .font_weight(FontWeight(500.))
                        .text_color(color("--control-primary-text-default"))
                        .child(dc_intl::t("w5uwoI"))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.set_friends_tab(FriendsTab::Add, window, cx);
                        }))
                        .into_any_element()
                });
                return friends_empty_with(note, add).into_any_element();
            }
        }
        let no_results = searching && people.is_empty();
        let near = self.near_people(people.len());
        div()
            .flex()
            .flex_col()
            .flex_1()
            .w_full()
            .min_w(px(0.))
            .min_h(px(0.))
            .child(
                div()
                    .parity_with_border("people-search", if search_focused { 2. } else { 1. })
                    .id("friends-search")
                    .on_mouse_down(
                        gpui::MouseButton::Left,
                        cx.listener(|_, _, _, cx| cx.notify()),
                    )
                    .flex_none()
                    .mt(px(12.))
                    .ml(px(24.))
                    .mr(px(16.))
                    .h(px(40.))
                    .rounded(px(8.))
                    .bg(color("--input-background-default"))
                    .when(search_focused, |field| field.border_2())
                    .when(!search_focused, |field| field.border_1())
                    .border_color(color(if search_focused {
                        "--input-border-active"
                    } else {
                        "--input-border-default"
                    }))
                    .rule(crate::ui::motion::Rule::TextField)
                    .flex()
                    .items_center()
                    .pl(px(if search_focused { 10. } else { 11. }))
                    .child(icon("search_people", 16., "--icon-strong"))
                    .child(
                        div()
                            .ml(px(11.))
                            .flex_1()
                            .min_w(px(0.))
                            .pr(px(if searching { 4. } else { 8. }))
                            .child(field),
                    )
                    .when(searching, |search| {
                        search.child(
                            div()
                                .parity("friends-search-clear")
                                .id("friends-search-clear")
                                .group("friends-search-clear")
                                .flex_none()
                                .size(px(30.))
                                .mr(px(if search_focused { 3. } else { 4. }))
                                .rounded(px(4.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, window, cx| {
                                    if let Some(search) = this.people_search.as_mut() {
                                        search.query.clear();
                                        search.field.update(cx, |editor, cx| {
                                            editor.set_text("");
                                            window.focus(&editor.focus_handle(cx), cx);
                                        });
                                    }
                                    cx.notify();
                                }))
                                .child(
                                    svg()
                                        .path("icons/circle_x_small.svg")
                                        .size(px(16.))
                                        .text_color(color("--icon-subtle"))
                                        .group_hover("friends-search-clear", |style| {
                                            style.text_color(color("--icon-strong"))
                                        }),
                                ),
                        )
                    }),
            )
            .when(no_results, |column| {
                // Search margin-bottom 8 plus the empty people scroller's bottom padding 8.
                column
                    .child(div().flex_none().h(px(16.)))
                    .child(friends_empty(dc_intl::tr(
                        "No one with that name could be found.",
                    )))
            })
            .when(!no_results, |column| {
                column
                    .child(
                        div()
                            .mt(px(24.))
                            .ml(px(24.))
                            .h(px(34.))
                            .text_size(px(14.))
                            .line_height(px(18.))
                            .font_weight(FontWeight(500.))
                            .text_color(color("--text-default"))
                            .child(label),
                    )
                    .child({
                        let scroll = people_scroll();
                        div()
                            .relative()
                            .flex_1()
                            .w_full()
                            .min_w(px(0.))
                            .min_h(px(0.))
                            .child(
                                div()
                                    .id("people-list")
                                    .size_full()
                                    .flex()
                                    .flex_col()
                                    .overflow_y_scroll()
                                    .track_scroll(&scroll)
                                    .children(people.iter().enumerate().map(
                                        |(index, (user, kind))| {
                                            // The Sent section's title (`sectionTitle_wVFOQW`, `title_lBh9qJ`: 16px above
                                            // and below, 24px in) before its first row when Received comes first.
                                            let (received, sent) = pending_section_counts(&people);
                                            let sent_title = self.friends_tab
                                                == FriendsTab::Pending
                                                && received > 0
                                                && index == received;
                                            if let Some(near) = &near
                                                && index != 0
                                                && !near.rows.contains(&index)
                                            {
                                                return far_person_row(near.row, near.settled);
                                            }
                                            div()
                                                .flex_none()
                                                .when(sent_title, |rows| {
                                                    rows.child(
                                                        div()
                                                            .my(px(16.))
                                                            .ml(px(24.))
                                                            .mr(px(20.))
                                                            .text_size(px(14.))
                                                            .line_height(px(18.))
                                                            .font_weight(FontWeight(500.))
                                                            .text_color(color("--text-default"))
                                                            .child(dc_intl::t!(
                                                                "npJsRl",
                                                                count = sent.to_string()
                                                            )),
                                                    )
                                                })
                                                .child(self.person_row(user, *kind, index == 0, cx))
                                                .into_any_element()
                                        },
                                    )),
                            )
                            .child(super::scrollbar::thin_vertical_fade(scroll))
                    })
            })
            .into_any_element()
    }

    /// The friend row's menu: calls and Remove Friend (danger), which asks first.
    pub(super) fn friend_menu_layer(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let menu = self.friend_menu?;
        let user = menu.user;
        let row = |id: &'static str, label: &'static str, danger: bool| {
            div()
                .id(id)
                .h(px(34.))
                .px(px(8.))
                .rounded(px(2.))
                .cursor_pointer()
                .flex()
                .items_center()
                .text_size(px(14.))
                .line_height(px(18.))
                .font_weight(FontWeight(500.))
                .text_color(if danger {
                    color("--text-feedback-critical")
                } else {
                    color("--text-strong")
                })
                .hover(move |style| {
                    style
                        .bg(if danger {
                            color("--background-feedback-mod-critical")
                        } else {
                            color("--interactive-background-hover")
                        })
                        .rounded(px(4.))
                })
                .child(label)
        };
        Some(
            deferred(
                gpui::anchored()
                    .position(menu.at)
                    .snap_to_window_with_margin(px(8.))
                    .child(
                        div()
                            .parity_with_border("friend-menu", 1.)
                            .id("friend-menu")
                            .occlude()
                            // `menu_M3qk4j`, 144 wide at the pointer, 8px inside; items 34 tall.
                            .w(px(144.))
                            .p(px(8.))
                            .rounded(px(8.))
                            .border_1()
                            .border_color(color(super::settings::client_theme::menu_border()))
                            .bg(color("--background-surface-higher"))
                            .shadow(vec![super::shadow_high()])
                            .on_mouse_down_out(cx.listener(
                                |this, event: &gpui::MouseDownEvent, _, cx| {
                                    if this.press_outside(super::keyboard::Layer::FriendMenu, cx)
                                        && event.button != gpui::MouseButton::Right
                                    {
                                        cx.stop_propagation();
                                    }
                                },
                            ))
                            .child(
                                row("friend-video", dc_intl::tr("Start Video Call"), false)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.friend_menu = None;
                                        this.start_dm_call_with(user, true, cx);
                                    })),
                            )
                            .child(
                                row("friend-voice", dc_intl::tr("Start Voice Call"), false)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.friend_menu = None;
                                        this.start_dm_call_with(user, false, cx);
                                    })),
                            )
                            .child(
                                row("friend-remove", dc_intl::tr("Remove Friend"), true).on_click(
                                    cx.listener(move |this, _, _, cx| {
                                        this.friend_menu = None;
                                        this.confirm_remove_friend =
                                            Some(RemoveFriend::Friends(user));
                                        cx.notify();
                                    }),
                                ),
                            ),
                    ),
            )
            .with_priority(1)
            .into_any_element(),
        )
    }

    /// A call from the friends list: the DM opens and the call starts there.
    /// Start Voice Call / Start Video Call of a person: their DM opens (created first when there is none) and the
    /// call starts in it.
    pub(super) fn start_dm_call_with(&mut self, user: Id, video: bool, cx: &mut Context<Self>) {
        let existing = self
            .stores
            .private_channels
            .iter()
            .find(|channel| channel.recipients == [user])
            .map(|channel| channel.id);
        match existing {
            Some(channel) => {
                self.select_home(Some(channel));
                let active = self.stores.calls.is_call_active(channel, None);
                self.start_call(channel, video, !active, cx);
            }
            None => {
                self.pending_call = Some(video);
                self.open_dm_with(user, cx);
            }
        }
    }

    /// "Remove 'name'" (`fPLvZd`, `l5FFq6`).
    pub(super) fn remove_friend_modal(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let prompt = self.confirm_remove_friend?;
        let (user, from_menu) = match prompt {
            RemoveFriend::Menu(user) => (user, true),
            RemoveFriend::Friends(user) => (user, false),
        };
        let name = self
            .stores
            .users
            .get(&user)
            .map(|known| {
                if from_menu {
                    known.username.clone()
                } else {
                    known.display_name().to_owned()
                }
            })
            .unwrap_or_default();
        // `l5FFq6`: the name bold when the menu opened it (module 596339).
        let subtitle = super::bold_message(
            "l5FFq6",
            &[("name", (&name).into())],
            FontWeight(if from_menu { 600. } else { 400. }),
        );
        let spec = super::modal::Spec {
            id: "remove-friend-modal",
            title: dc_intl::t!("fPLvZd", name = &name).into(),
            subtitle: Some(div().child(subtitle).into_any_element()),
            body: None,
            buttons: vec![
                super::modal::button(
                    "remove-friend-cancel",
                    dc_intl::tr("Cancel"),
                    super::modal::Tone::Secondary,
                    |this, _, _| this.confirm_remove_friend = None,
                ),
                super::modal::button(
                    "remove-friend-confirm",
                    dc_intl::tr("Remove Friend"),
                    super::modal::Tone::Critical,
                    move |this, _, _| {
                        this.confirm_remove_friend = None;
                        this.remove_relationship(user);
                    },
                ),
            ],
            close: Box::new(|this, _, _| this.confirm_remove_friend = None),
        };
        Some(super::modal::render_small(spec, cx))
    }
}

/// Context/profile menus use 803664's username modal; Friends uses 596339's display-name alert.
#[derive(Clone, Copy)]
pub(super) enum RemoveFriend {
    Menu(Id),
    Friends(Id),
}

/// The rows of a people list built before any of them has been measured.
const PEOPLE_BUILT_UNMEASURED: usize = 64;

thread_local! {
    static PEOPLE_SCROLL: gpui::ScrollHandle = gpui::ScrollHandle::new();
}

/// The scroll handle of the people list.
fn people_scroll() -> gpui::ScrollHandle {
    PEOPLE_SCROLL.with(Clone::clone)
}

/// The rows of a people list that are built; the others are drawn as empty boxes `row` tall, so the list keeps its
/// height and scroll position.
struct NearPeople {
    rows: std::ops::Range<usize>,
    row: gpui::Pixels,
    /// False until the rows have been measured once.
    settled: bool,
}

/// The rows of a list of `count` rows, each `row` tall, within a viewport of the visible part, which starts `top`
/// into the list and is `height` tall.
fn near_people_rows(
    count: usize,
    row: gpui::Pixels,
    top: gpui::Pixels,
    height: gpui::Pixels,
) -> std::ops::Range<usize> {
    let row = f32::from(row);
    let (top, height) = (f32::from(top).max(0.), f32::from(height));
    let first = (((top - height) / row).floor().max(0.) as usize).min(count);
    let last = (((top + height + height) / row).ceil().max(0.) as usize).min(count);
    first..last
}

/// An empty stand-in for a row of the people list far from view. Should it come into view before the list is drawn
/// again (a jump that moves the list without drawing it), or stand for a row not measured yet, it asks for the list
/// to be drawn again at once.
fn far_person_row(height: gpui::Pixels, settled: bool) -> AnyElement {
    gpui::canvas(
        move |bounds, window, _| {
            let viewport = people_scroll().bounds();
            if !settled || (bounds.bottom() > viewport.top() && bounds.top() < viewport.bottom()) {
                window.request_animation_frame();
            }
        },
        |_, _, _, _| {},
    )
    .flex_none()
    .w_full()
    .h(height)
    .into_any_element()
}

fn pending_people_rows(
    stores: &dc_state::Stores,
    matches: impl Fn(&User) -> bool,
) -> Vec<(User, u64)> {
    let mut list: Vec<(User, u64)> = stores
        .relationships
        .iter()
        .filter(|(_, kind)| matches!(**kind, RELATIONSHIP_INCOMING | RELATIONSHIP_OUTGOING))
        .filter_map(|(user, kind)| Some((stores.users.get(user)?.clone(), *kind)))
        .filter(|(user, _)| matches(user))
        .collect();
    // Received first, then Sent; by name within each.
    list.sort_by_key(|(user, kind)| {
        (
            *kind != RELATIONSHIP_INCOMING,
            user.display_name().to_lowercase(),
        )
    });
    super::plugin_hooks::sort_friends::maybe_sort_pending(
        &mut list,
        &stores.relationship_since,
        RELATIONSHIP_INCOMING,
    );
    list
}

/// How many rows each Pending section holds: (Received, Sent).
pub(super) fn pending_section_counts(list: &[(User, u64)]) -> (usize, usize) {
    let received = list
        .iter()
        .filter(|(_, kind)| *kind == RELATIONSHIP_INCOMING)
        .count();
    (received, list.len() - received)
}

/// Returns `(key, url)` for `want_image` when `user`'s avatar is not yet in `images`.
fn missing_person_avatar(
    user: &User,
    images: &std::collections::HashMap<String, std::sync::Arc<gpui::Image>>,
) -> Option<(String, String)> {
    let (key, url) = avatar_source(user);
    (!images.contains_key(&key)).then_some((key, url))
}

/// The text colour a friend row's action button takes while hovered (`.actionAccept:hover`, `.actionDeny:hover`,
/// `.actionButton:hover` in 827776).
fn action_hover_token(icon: &str) -> &'static str {
    match icon {
        "friend_accept" => "--icon-feedback-positive",
        "friend_ignore" => "--icon-feedback-critical",
        _ => "--interactive-text-hover",
    }
}

#[cfg(test)]
mod action_tests {
    use super::{
        RELATIONSHIP_INCOMING, RELATIONSHIP_OUTGOING, action_hover_token, avatar_source,
        missing_person_avatar, pending_people_rows,
    };
    use serde_json::json;
    use std::collections::HashMap;
    use std::sync::Arc;

    #[test]
    fn accept_and_deny_buttons_tint_on_hover_and_the_rest_whiten() {
        assert_eq!(
            action_hover_token("friend_accept"),
            "--icon-feedback-positive"
        );
        assert_eq!(
            action_hover_token("friend_ignore"),
            "--icon-feedback-critical"
        );
        assert_eq!(
            action_hover_token("chat_bubble"),
            "--interactive-text-hover"
        );
    }

    #[test]
    fn pending_incoming_and_outgoing_rows_demand_uncached_avatars() {
        let mut stores = dc_state::Stores::default();
        stores.dispatch(
            "READY",
            &json!({
                "user": {"id": "1", "username": "me"},
                "users": [
                    {"id": "101", "username": "yeya", "global_name": "Yeya", "avatar": "av_in"},
                    {"id": "102", "username": "out_pal", "global_name": "OutPal", "avatar": "av_out"},
                    {"id": "103", "username": "friend_one", "avatar": "av_friend"}
                ],
                "relationships": [
                    {"id": "101", "type": RELATIONSHIP_INCOMING},
                    {"id": "102", "type": RELATIONSHIP_OUTGOING},
                    {"id": "103", "type": 1}
                ]
            }),
        );

        let rows = pending_people_rows(&stores, |_| true);
        assert_eq!(rows.len(), 2);
        assert_eq!(
            rows.iter()
                .map(|(u, kind)| (u.id, *kind))
                .collect::<Vec<_>>(),
            // Received comes before Sent (module 596339 `m`).
            vec![(101, RELATIONSHIP_INCOMING), (102, RELATIONSHIP_OUTGOING)]
        );

        let mut images = HashMap::new();
        for (user, _) in &rows {
            let expected = avatar_source(user);
            assert_eq!(missing_person_avatar(user, &images), Some(expected.clone()));
            images.insert(
                expected.0,
                Arc::new(gpui::Image::from_bytes(gpui::ImageFormat::Png, vec![0])),
            );
            assert_eq!(missing_person_avatar(user, &images), None);
        }
    }
}

#[cfg(test)]
mod section_tests {
    use super::{
        RELATIONSHIP_FRIEND, RELATIONSHIP_INCOMING, RELATIONSHIP_OUTGOING, no_relationships,
    };

    #[test]
    fn only_no_relationship_of_the_four_kinds_moves_to_add_friend() {
        let mut map = std::collections::HashMap::new();
        assert!(no_relationships(&map));
        // An implicit relationship (5) does not count.
        map.insert(1, 5);
        assert!(no_relationships(&map));
        for kind in [
            RELATIONSHIP_FRIEND,
            2,
            RELATIONSHIP_INCOMING,
            RELATIONSHIP_OUTGOING,
        ] {
            map.insert(2, kind);
            assert!(!no_relationships(&map));
        }
    }
}

#[cfg(test)]
mod pending_tests {
    use super::{
        RELATIONSHIP_INCOMING, RELATIONSHIP_OUTGOING, near_people_rows, pending_section_counts,
    };
    use dc_state::User;
    use gpui::px;

    #[test]
    fn only_people_rows_within_a_viewport_of_view_are_built() {
        // 328 rows of 62px in a 620px viewport scrolled to row 100 (6200..6820): rows touching 5580..7440 are built.
        let near = near_people_rows(328, px(62.), px(6200.), px(620.));
        assert_eq!(near, 90..120);
        // At the top nothing lies above; at the end nothing lies below.
        assert_eq!(near_people_rows(328, px(62.), px(0.), px(620.)), 0..20);
        let end = px(328. * 62. - 620.);
        assert_eq!(near_people_rows(328, px(62.), end, px(620.)), 308..328);
        // A list shorter than the window is built whole, and an offset past the top counts as the top.
        assert_eq!(near_people_rows(5, px(62.), px(-40.), px(620.)), 0..5);
    }

    #[test]
    fn pending_splits_into_received_and_sent() {
        let user = |id| User {
            id,
            ..User::default()
        };
        let list = vec![
            (user(1), RELATIONSHIP_INCOMING),
            (user(2), RELATIONSHIP_INCOMING),
            (user(3), RELATIONSHIP_OUTGOING),
        ];
        assert_eq!(pending_section_counts(&list), (2, 1));
        assert_eq!(pending_section_counts(&list[2..]), (0, 1));
        assert_eq!(dc_intl::t!("g+3FIa", count = "2"), "Received \u{2014} 2");
    }

    #[test]
    fn add_friend_maps_api_error_codes() {
        use super::super::relationship_write::reason;
        use super::FriendRequestError as E;
        assert_eq!(reason(Some(80000), "alice"), E::IncomingDisabled("alice".to_owned()));
        assert_eq!(reason(Some(30002), "alice"), E::TooManyFriends);
        assert_eq!(reason(Some(80007), "alice"), E::AlreadyFriends);
        assert_eq!(reason(Some(40068), "alice"), E::LimitedAccess);
        assert_eq!(reason(Some(340007), "alice"), E::LimitedAccess);
        assert_eq!(reason(Some(30059), "alice"), E::TooManyBlocked);
        assert_eq!(reason(Some(30078), "alice"), E::TooManyPending);
        assert_eq!(reason(Some(80004), "alice"), E::Generic);
        assert_eq!(reason(None, "alice"), E::Generic);
    }
}
