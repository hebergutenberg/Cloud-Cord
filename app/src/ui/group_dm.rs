//! New Message (`jD1qzM`): the group DM picker that the Friends page's New Group DM button and the Direct Messages
//! "+" open. Ported from module 753190 (the modal) and module 584777 (`PrivateChannelRecipientsInviteStore`):
//! with no query the rows are friends plus affinity users who are not friends, blocked or ignored, sorted by
//! affinity (`communicationProbability`) and then by name; typing filters by name. Rows toggle into tags in the
//! search field (Backspace on an empty query drops the last); Up/Down move the highlighted row and Enter toggles it.
//! Create goes through `group_dm_create.rs`: one person opens the DM, more make a group, non-friends get an invite link.
//! Measured in `design/dom/friends/group-dm-darker-cozy.json` and `group-dm-selected-darker-cozy.json`.

use super::{Root, avatar_source, color, editor_style, icon, modal, status_dot};
use crate::editor::{Editor, EditorEvent};
use crate::net::Request;
use crate::parity::Parity;
use crate::ui::motion::Transitions as _;
use dc_state::{Id, User};
use gpui::{
    AnyElement, Context, Entity, Focusable, FontWeight, IntoElement, SharedString, Subscription,
    Window, div, img, prelude::*, px,
};
use serde_json::{Value, json};

/// `K.A({useNitroCapExperiment})` without the experiment: a group DM holds ten people, you included.
pub(super) const GROUP_LIMIT: usize = 10;
const AFFINITIES_KEY: &str = "affinities";
const RELATIONSHIP_BLOCKED: u64 = 2;
const RELATIONSHIP_FRIEND: u64 = 1;
/// The highlighted row's fill, `rgba(79, 80, 90, 0.3)` in the capture; no token carries it.
const ROW_SELECTED: u32 = 0x4f505a4d;

pub(crate) struct GroupDm {
    pub search: Entity<Editor>,
    _events: Subscription,
    pub query: String,
    /// In the order they were picked; the tags show in this order.
    pub selected: Vec<Id>,
    /// The keyboard-highlighted row.
    pub row: usize,
    /// Add to DM (`PWkO7+`) or Invite to Group DM (`NB5DFD`): the open DM, whose people come along.
    pub channel: Option<Id>,
    pub scroll: gpui::ScrollHandle,
}

/// The users of `USER_AFFINITIES_V2` (`/users/@me/affinities/v2/users`, module 404885) with their communication
/// probability. The route answers
/// `{user_affinities: [{other_user_id, communication_probability}]}`; older answers list bare ids.
pub(super) fn affinities(body: &Value) -> Vec<(Id, f64)> {
    body["user_affinities"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            if let Some(id) = entry.as_str() {
                return Some((id.parse().ok()?, 0.));
            }
            let id = entry["other_user_id"]
                .as_str()
                .or_else(|| entry["user_id"].as_str())?
                .parse()
                .ok()?;
            Some((
                id,
                entry["communication_probability"].as_f64().unwrap_or(0.),
            ))
        })
        .collect()
}

/// Store `L()` with an empty query, then the name filter: friends and non-friend affinity users, without blocked
/// people, bots and yourself, sorted by affinity and then by lowercased name.
pub(super) fn candidates(
    friends: &[User],
    affinity: &[(Id, f64)],
    relationships: &std::collections::HashMap<Id, u64>,
    users: &dc_state::users::Users,
    me: Option<Id>,
    query: &str,
) -> Vec<User> {
    let probability = |user: Id| {
        affinity
            .iter()
            .find(|(id, _)| *id == user)
            .map(|(_, score)| *score)
            .unwrap_or(0.)
    };
    let mut list: Vec<User> = friends.iter().filter(|user| !user.bot).cloned().collect();
    for (id, _) in affinity {
        let kind = relationships.get(id).copied();
        if Some(*id) == me
            || kind == Some(RELATIONSHIP_BLOCKED)
            || kind == Some(RELATIONSHIP_FRIEND)
        {
            continue;
        }
        if let Some(user) = users.get(id)
            && !user.bot
            && !list.iter().any(|known| known.id == *id)
        {
            list.push(user.clone());
        }
    }
    let query = query.trim().to_lowercase();
    list.retain(|user| {
        query.is_empty()
            || user.display_name().to_lowercase().contains(&query)
            || user.username.to_lowercase().contains(&query)
    });
    list.sort_by(|a, b| {
        probability(b.id)
            .partial_cmp(&probability(a.id))
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| {
                a.display_name()
                    .to_lowercase()
                    .cmp(&b.display_name().to_lowercase())
            })
    });
    list
}

impl Root {
    /// The DM header's Add to DM: the picker with the open conversation's people already in it.
    pub(super) fn open_add_to_dm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let channel = self.channel;
        self.open_group_dm_picker(window, cx);
        if let Some(picker) = self.group_dm.as_mut() {
            picker.channel = channel;
        }
    }

    /// The open DM's people, who count toward the limit and show checked.
    fn group_dm_members(&self) -> Vec<Id> {
        self.group_dm
            .as_ref()
            .and_then(|picker| picker.channel)
            .and_then(|channel| {
                self.stores
                    .private_channels
                    .iter()
                    .find(|known| known.id == channel)
            })
            .map(|channel| channel.recipients.clone())
            .unwrap_or_default()
    }

    pub(super) fn open_group_dm_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let _ = self.requests.send(Request::Fetch {
            key: AFFINITIES_KEY.to_owned(),
            route: "/users/@me/affinities/v2/users".to_owned(),
        });
        let search = cx.new(|cx| {
            let mut editor = Editor::new(editor_style(), cx);
            editor.set_placeholder("Search".to_owned());
            editor
        });
        let events = cx.subscribe(&search, |this, editor, event: &EditorEvent, cx| {
            if let Some(picker) = this.group_dm.as_mut() {
                match event {
                    EditorEvent::Edited => {
                        picker.query = editor.read(cx).text().to_owned();
                        picker.row = 0;
                        picker.scroll.set_offset(gpui::point(px(0.), px(0.)));
                    }
                    EditorEvent::Submit(text) => {
                        editor.update(cx, |editor, _| editor.set_text(text));
                        this.group_dm_toggle_row(cx)
                    }
                    EditorEvent::Cancel => this.group_dm = None,
                }
            }
            cx.notify();
        });
        window.focus(&search.read(cx).focus_handle(cx), cx);
        self.group_dm = Some(GroupDm {
            search,
            _events: events,
            query: String::new(),
            selected: Vec::new(),
            row: 0,
            channel: None,
            scroll: gpui::ScrollHandle::new(),
        });
        for user in self.group_dm_rows() {
            let (key, url) = avatar_source(&user);
            self.request_image(key, url);
        }
        cx.notify();
    }

    fn group_dm_rows(&self) -> Vec<User> {
        let Some(picker) = self.group_dm.as_ref() else {
            return Vec::new();
        };
        let mut affinity = self
            .fetched
            .get(AFFINITIES_KEY)
            .map(affinities)
            .unwrap_or_default();
        // The affinities route answers 404 for some accounts; the official list still offers the people of open
        // DMs from its cached affinities, so those stand in, after any real ones.
        for channel in &self.stores.private_channels {
            if let Some(user) = self.stores.dm_recipient(channel)
                && !affinity.iter().any(|(id, _)| *id == user.id)
            {
                affinity.push((user.id, 0.));
            }
        }
        let friends: Vec<User> = self.stores.friends().into_iter().cloned().collect();
        let members = self.group_dm_members();
        let mut list = candidates(
            &friends,
            &affinity,
            &self.stores.relationships,
            &self.stores.users,
            self.stores.current_user.as_ref().map(|user| user.id),
            &picker.query,
        );
        // The people already in the conversation are not offered again.
        list.retain(|user| !members.contains(&user.id));
        list
    }

    fn group_dm_toggle(&mut self, user: Id, cx: &mut Context<Self>) {
        let existing = self.group_dm_members().len();
        let Some(picker) = self.group_dm.as_mut() else {
            return;
        };
        if let Some(at) = picker.selected.iter().position(|known| *known == user) {
            picker.selected.remove(at);
        } else if existing + picker.selected.len() + 1 < GROUP_LIMIT {
            picker.selected.push(user);
            // Picking clears the query, as `handleSelect` does.
            if !picker.query.is_empty() {
                picker.query.clear();
                picker.search.update(cx, |editor, _| editor.set_text(""));
            }
        }
        cx.notify();
    }

    fn group_dm_toggle_row(&mut self, cx: &mut Context<Self>) {
        let rows = self.group_dm_rows();
        let Some(row) = self.group_dm.as_ref().map(|picker| picker.row) else {
            return;
        };
        if let Some(user) = rows.get(row) {
            self.group_dm_toggle(user.id, cx);
        }
    }

    /// Keys while the picker is open; true when one was used.
    pub(super) fn group_dm_key(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        let count = self.group_dm_rows().len();
        let Some(picker) = self.group_dm.as_mut() else {
            return false;
        };
        match key {
            "escape" => self.group_dm = None,
            "down" if count > 0 => picker.row = (picker.row + 1) % count,
            "up" if count > 0 => picker.row = (picker.row + count - 1) % count,
            "backspace" if picker.query.is_empty() && !picker.selected.is_empty() => {
                picker.selected.pop();
            }
            _ => return false,
        }
        cx.notify();
        true
    }

    /// Create, Create Group Message or Add: `handleInviteUsers` with the picked people (`group_dm_create.rs`).
    pub(super) fn group_dm_create(&mut self, cx: &mut Context<Self>) {
        let Some(picker) = self.group_dm.as_ref() else {
            return;
        };
        let channel = picker.channel;
        let picked: Vec<Id> = if !picker.selected.is_empty() {
            picker.selected.clone()
        } else if channel.is_none() {
            // `l.length>s&&this.handleSelect(s)`: with nothing picked, Create takes the highlighted row.
            self.group_dm_rows()
                .get(picker.row)
                .map(|user| vec![user.id])
                .unwrap_or_default()
        } else {
            // `null != e && 0 === t.size` disables the button on an open DM.
            Vec::new()
        };
        if picked.is_empty() {
            return;
        }
        let target = self.group_dm_target(channel);
        self.group_dm = None;
        self.group_dm_run(target, &picked, cx);
    }

    /// `u` of `renderSearchBar`: someone picked who is neither a friend nor a bot.
    fn group_dm_picks_stranger(&self) -> bool {
        self.group_dm.as_ref().is_some_and(|picker| {
            picker.selected.iter().any(|user| {
                self.stores.relationships.get(user) != Some(&RELATIONSHIP_FRIEND)
                    && self.stores.users.get(user).is_some_and(|user| !user.bot)
            })
        })
    }

    fn group_dm_tag(&self, user: &User, cx: &mut Context<Self>) -> AnyElement {
        let id = user.id;
        let (avatar_key, avatar_url) = avatar_source(user);
        let avatar = self.images.get(&avatar_key).cloned();
        if avatar.is_none() {
            self.want_image(avatar_key, avatar_url, cx);
        }
        div()
            .flex_none()
            .h(px(30.))
            .pl(px(8.))
            .pr(px(4.))
            .rounded(px(4.))
            .border_1()
            .border_color(color("--border-muted"))
            .bg(color("--background-mod-subtle"))
            .flex()
            .items_center()
            .gap(px(4.))
            .children(avatar.map(|image| img(image).size(px(12.)).rounded_full()))
            .child(
                div()
                    .text_size(px(14.))
                    .line_height(px(18.))
                    .text_color(color("--text-strong"))
                    .child(user.display_name().to_owned()),
            )
            .child(
                div()
                    .id(SharedString::from(format!("group-dm-remove-{id}")))
                    .size(px(18.))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_center()
                    .on_click(cx.listener(move |this, _, _, cx| this.group_dm_toggle(id, cx)))
                    .child(icon("friend_ignore", 16., "--icon-default")),
            )
            .into_any_element()
    }

    fn group_dm_row(&self, user: &User, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(picker) = self.group_dm.as_ref() else {
            return div().into_any_element();
        };
        let id = user.id;
        let members = self.group_dm_members();
        let member = members.contains(&id);
        let checked = member || picker.selected.contains(&id);
        let full = member || (!checked && members.len() + picker.selected.len() + 1 >= GROUP_LIMIT);
        let highlighted = picker.row == index;
        let (avatar_key, avatar_url) = avatar_source(user);
        let avatar = self.images.get(&avatar_key).cloned();
        if avatar.is_none() {
            self.want_image(avatar_key, avatar_url, cx);
        }
        let loading_avatar = avatar.is_none();
        let status = self.stores.status(user.id).to_owned();
        div()
            .id(SharedString::from(format!("group-dm-row-{id}")))
            .h(px(48.))
            .px(px(8.))
            .rounded(px(8.))
            .flex()
            .items_center()
            .gap(px(8.))
            .when(highlighted, |this| this.bg(gpui::rgba(ROW_SELECTED)))
            .when(full, |this| this.opacity(0.5))
            .when(!full, |this| {
                this.cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| this.group_dm_toggle(id, cx)))
            })
            .on_mouse_move(cx.listener(move |this, _, _, cx| {
                if let Some(picker) = this.group_dm.as_mut()
                    && picker.row != index
                {
                    picker.row = index;
                    cx.notify();
                }
            }))
            .child(
                div()
                    .relative()
                    .size(px(32.))
                    .flex_none()
                    .when(loading_avatar, |this| {
                        this.rounded_full().bg(color("--background-mod-subtle"))
                    })
                    .children(avatar.map(|image| img(image).size(px(32.)).rounded_full()))
                    .child(status_dot(&status, "--background-surface-high")),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .line_height(px(20.))
                            .font_weight(FontWeight(500.))
                            .text_color(color("--text-default"))
                            .child(user.display_name().to_owned()),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .line_height(px(16.))
                            .text_color(color("--text-muted"))
                            .child(user.username.clone()),
                    ),
            )
            .child(
                // `checkboxIndicator_vTUVyc`: 20px, radius 4; brand fill with a white check once picked.
                div()
                    .size(px(20.))
                    .flex_none()
                    .rounded(px(4.))
                    .border_1()
                    .border_color(if checked {
                        color("--checkbox-border-selected-default")
                    } else {
                        color("--checkbox-border-default")
                    })
                    .bg(if checked {
                        color("--checkbox-background-selected-default")
                    } else {
                        color("--checkbox-background-default")
                    })
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(checked, |this| {
                        this.child(icon("checkbox_check", 18., "--white"))
                    }),
            )
            .into_any_element()
    }

    pub(super) fn group_dm_modal(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let picker = self.group_dm.as_ref()?;
        let search = picker.search.clone();
        let focused = search.read(cx).focus_handle(cx).is_focused(window);
        let picked: Vec<User> = picker
            .selected
            .iter()
            .filter_map(|id| self.stores.users.get(id).cloned())
            .collect();
        let several = picker.selected.len() > 1 || picker.channel.is_some();
        let members = self.group_dm_members();
        let group = picker.channel.and_then(|channel| {
            self.stores
                .private_channels
                .iter()
                .find(|known| known.id == channel)
                .map(|known| known.kind == 3)
        });
        let title = match group {
            None => "New Message",
            Some(true) => "Invite to Group DM",
            Some(false) => "Add to DM",
        };
        // `getSubtitle`: the room left, counting you and the people already there.
        let remaining = GROUP_LIMIT as i64 - (members.len() + picker.selected.len() + 1) as i64;
        let subtitle = if picker.channel.is_none() {
            format!("Group DMs can have up to {GROUP_LIMIT} members.")
        } else if remaining <= 0 {
            format!("This group has a {GROUP_LIMIT} member limit.")
        } else if remaining == 1 {
            "You can add 1 more person.".to_owned()
        } else {
            format!("You can add {remaining} more people.")
        };
        let waiting = picker.channel.is_some() && picker.selected.is_empty();
        let rows = self.group_dm_rows();
        let tags: Vec<AnyElement> = picked
            .iter()
            .map(|user| self.group_dm_tag(user, cx))
            .collect();
        let row_elements: Vec<AnyElement> = rows
            .iter()
            .enumerate()
            .map(|(index, user)| self.group_dm_row(user, index, cx))
            .collect();
        let empty_tags = tags.is_empty();
        search.update(cx, |editor, _| {
            editor.set_placeholder(if empty_tags {
                "Search".to_owned()
            } else {
                String::new()
            })
        });
        // The Add button and invite link belong to a group's own picker; a one-to-one DM's Add to DM still makes a new
        // group message (`friends/add-to-dm` capture), with one button across the footer.
        let adding = group == Some(true);
        let invite_code = picker
            .channel
            .and_then(|channel| self.invite_codes.get(&channel).cloned());
        let invite_channel = picker.channel;
        let field = div()
            .parity_with_border("group-dm-search", 1.)
            .flex_1()
            .min_h(px(42.))
            .px(px(4.))
            .rounded(px(8.))
            .border_1()
            .border_color(if focused {
                color("--input-border-active")
            } else {
                color("--input-border-default")
            })
            .rule(crate::ui::motion::Rule::TextField)
            .bg(color("--input-background-default"))
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(4.))
            .children(tags)
            .child(
                div()
                    .flex_1()
                    .min_w(px(64.))
                    .h(px(32.))
                    .pl(px(8.))
                    .pr(px(12.))
                    .flex()
                    .items_center()
                    .child(div().w_full().child(search)),
            );
        // The add picker of a group: the Add button beside the field (`addButton`), and under the list the invite link
        // (module 95655's footer: "Or, send an invite link", the link and Create / Copy).
        let add_button = div()
            .id("group-dm-add")
            .ml(px(9.))
            .w(px(100.))
            .h(px(40.))
            .flex_none()
            .rounded(px(8.))
            .flex()
            .items_center()
            .justify_center()
            .bg(color("--control-primary-background-default"))
            .text_size(px(16.))
            .line_height(px(20.))
            .font_weight(FontWeight(500.))
            .text_color(color("--white"))
            .child("Add")
            .when(waiting, |this| this.opacity(0.5))
            .when(!waiting, |this| {
                this.cursor_pointer()
                    .hover(|style| style.bg(color("--control-primary-background-hover")))
                    .on_click(cx.listener(|this, _, _, cx| this.group_dm_create(cx)))
            });
        let invite_footer = div()
            .mx(px(-24.))
            .px(px(24.))
            .pt(px(23.))
            // The modal's own bottom padding makes up the rest of the 24px.
            .pb(px(9.))
            .child(
                div()
                    .text_size(px(16.))
                    .line_height(px(20.))
                    .font_weight(FontWeight(600.))
                    .text_color(color("--text-strong"))
                    .child("Or, send an invite link"),
            )
            .child(
                div()
                    .mt(px(9.))
                    .h(px(40.))
                    .w(px(422.))
                    .pl(px(11.))
                    .pr(px(4.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(color("--input-border-default"))
                    .bg(color("--input-background-default"))
                    .flex()
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(16.))
                            .line_height(px(20.))
                            .text_color(color("--text-muted"))
                            .child(
                                invite_code
                                    .as_deref()
                                    .map(|code| format!("https://discord.gg/{code}"))
                                    .unwrap_or_else(|| "https://discord.gg/example".to_owned()),
                            ),
                    )
                    .child(
                        div()
                            .id("group-dm-invite-link")
                            .h(px(26.))
                            .w(px(82.))
                            .rounded(px(4.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .bg(color("--control-primary-background-default"))
                            .hover(|style| style.bg(color("--control-primary-background-hover")))
                            .text_size(px(14.))
                            .line_height(px(18.))
                            .font_weight(FontWeight(500.))
                            .text_color(color("--white"))
                            .child(if invite_code.is_some() {
                                "Copy"
                            } else {
                                "Create"
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let Some(channel) = invite_channel else {
                                    return;
                                };
                                if let Some(code) = this.invite_codes.get(&channel) {
                                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                                        format!("https://discord.gg/{code}"),
                                    ));
                                } else {
                                    let _ = this.requests.send(crate::net::Request::Rest {
                                        key: Some(super::invite::CREATE_KEY.to_owned()),
                                        method: reqwest::Method::POST,
                                        route: format!("/channels/{channel}/invites"),
                                        body: Some(json!({
                                            "validate": null,
                                            "max_age": 86_400,
                                            "max_uses": 0,
                                            "target_type": null,
                                            "temporary": false,
                                            "flags": 0,
                                        })),
                                    });
                                }
                                cx.notify();
                            })),
                    ),
            );
        let body = div()
            .h(px(if adding { 491. } else { 418. }))
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .child(field)
                    .when(adding, |this| this.child(add_button)),
            )
            .child(
                // `helperTextContainer_VhFsFg`: 418px wide; the longer non-friend text takes a second line.
                div()
                    .mt(px(4.))
                    .min_h(px(16.))
                    .text_size(px(12.))
                    .line_height(px(16.))
                    .text_color(color("--text-subtle"))
                    // `helperText`: `xHuK72` once a non-friend is picked, else `FIHggl`.
                    .child(dc_intl::t(if self.group_dm_picks_stranger() {
                        "xHuK72"
                    } else {
                        "FIHggl"
                    })),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h(px(0.))
                    .ml(px(-8.))
                    .mr(px(-24.))
                    .child(
                        div()
                            .id("group-dm-list")
                            .size_full()
                            .pr(px(16.))
                            .pt(px(12.))
                            .overflow_y_scroll()
                            .track_scroll(&picker.scroll)
                            .children(row_elements),
                    )
                    // `bodyList_dvN-MP` (`753190` via `404938.a` `listProps: { fade: true }`, `auto_tqapBM fade_tqapBM`).
                    .child(super::scrollbar::auto_vertical_fade(picker.scroll.clone())),
            )
            // `bodyScrollingSpacerBottom`: the rule over the footer, the modal's full width.
            .child(div().mx(px(-24.)).h(px(1.)).bg(color("--border-subtle")))
            .when(adding, |this| this.child(invite_footer))
            .into_any_element();
        Some(modal::render(
            modal::Spec {
                id: "group-dm-modal",
                title: title.into(),
                subtitle: Some(div().child(subtitle).into_any_element()),
                body: Some(body),
                buttons: if adding {
                    // Invite to Group DM: the Add button sits beside the field and the invite link closes the body.
                    Vec::new()
                } else if picker.channel.is_some() {
                    vec![modal::button(
                        "group-dm-create",
                        "Create Group Message",
                        if waiting {
                            modal::Tone::PrimaryDisabled
                        } else {
                            modal::Tone::Primary
                        },
                        |this, _, cx| this.group_dm_create(cx),
                    )]
                } else {
                    vec![
                        modal::button(
                            "group-dm-cancel",
                            "Cancel",
                            modal::Tone::Secondary,
                            |this, _, _| this.group_dm = None,
                        ),
                        modal::button(
                            "group-dm-create",
                            if several {
                                "Create Group Message"
                            } else {
                                "Create Message"
                            },
                            if waiting {
                                modal::Tone::PrimaryDisabled
                            } else {
                                modal::Tone::Primary
                            },
                            |this, _, cx| this.group_dm_create(cx),
                        ),
                    ]
                },
                close: Box::new(|this, _, _| this.group_dm = None),
            },
            cx,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn user(id: Id, name: &str) -> User {
        User {
            id,
            username: name.to_owned(),
            global_name: None,
            avatar: None,
            discriminator: "0".to_owned(),
            tag: None,
            bot: false,
            nameplate: None,
            avatar_decoration: None,
            ..Default::default()
        }
    }

    #[test]
    fn affinity_users_join_friends_ranked_by_probability_then_name() {
        let friends = vec![user(1, "zed"), user(2, "amy")];
        let mut users = HashMap::new();
        users.insert(3, user(3, "mor"));
        users.insert(4, user(4, "blocked"));
        let users = dc_state::users::Users::from(users);
        let relationships = HashMap::from([(1, 1), (2, 1), (4, 2)]);
        let affinity = vec![(3, 0.5), (4, 0.9), (1, 0.1)];
        let list = candidates(&friends, &affinity, &relationships, &users, Some(9), "");
        let names: Vec<&str> = list.iter().map(|user| user.username.as_str()).collect();
        assert_eq!(names, ["mor", "zed", "amy"]);
        let found = candidates(&friends, &affinity, &relationships, &users, Some(9), "AM");
        assert_eq!(found.len(), 1);
    }

    #[test]
    fn affinities_read_both_answer_shapes() {
        let objects =
            json!({"user_affinities": [{"other_user_id": "5", "communication_probability": 0.25}]});
        assert_eq!(affinities(&objects), vec![(5, 0.25)]);
        let bare = json!({"user_affinities": ["6"]});
        assert_eq!(affinities(&bare), vec![(6, 0.)]);
    }

    #[test]
    fn bots_are_excluded_from_group_dm_candidates() {
        let mut bot_friend = user(10, "helper-bot");
        bot_friend.bot = true;
        let human = user(11, "alice");
        let mut bot_aff = user(12, "other-bot");
        bot_aff.bot = true;
        let friends = vec![bot_friend, human];
        let users =
            dc_state::users::Users::from(HashMap::from([(12, bot_aff), (13, user(13, "bob"))]));
        let relationships = HashMap::from([(10, 1), (11, 1)]);
        let affinity = vec![(12, 0.9), (13, 0.4)];
        let list = candidates(&friends, &affinity, &relationships, &users, Some(9), "");
        let ids: Vec<Id> = list.into_iter().map(|u| u.id).collect();
        assert_eq!(ids, [13, 11]);
    }
}
