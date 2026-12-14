//! View Reactions (message menu), measured in `design/dom/modals/view-reactions-darker-cozy.json`: the emoji
//! column (each emoji with its count, the chosen one on `--background-mod-normal`), a rule, and who reacted with
//! it, loaded as `TRAFFIC/view-reactions.json` records: `GET /channels/{c}/messages/{m}/reactions/{emoji}?limit=100
//! &type=0` (`type=1` for super reactions). Your own row can take your reaction back. Module 112753 is the modal.

use super::{Root, avatar_source, color, icon, modal};
use crate::net::Request;
use dc_state::{Id, Message, User};
use gpui::{AnyElement, Context, FontWeight, IntoElement, SharedString, div, img, prelude::*, px};

pub(super) const REACTORS_PREFIX: &str = "reactors:";

pub(crate) struct ViewReactions {
    pub channel: Id,
    pub message: Id,
    /// The message's reactions when the modal opened.
    pub reactions: Vec<dc_state::Reaction>,
    /// The chosen tab, in [`tabs`] of the reactions.
    pub selected: usize,
    pub tabs_scroll: gpui::ScrollHandle,
    pub reactors_scroll: gpui::ScrollHandle,
}

/// `name:id` for custom emoji, the character for unicode ones, as the reactions route names them.
fn route_name(reaction: &dc_state::Reaction) -> String {
    super::reaction_route_name(reaction)
}

/// A tab of the modal (module 112753 `j`): a reaction's super reactions or its plain ones, with that kind's count.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Tab {
    /// The reaction's index in the message's reactions.
    pub reaction: usize,
    pub burst: bool,
    pub count: u64,
}

/// The modal's tabs: each reaction's super reactions, if any, then its plain ones, then the most reacted first (a
/// stable sort, so a tie keeps that order).
pub(super) fn tabs(reactions: &[dc_state::Reaction]) -> Vec<Tab> {
    let mut tabs: Vec<Tab> = reactions
        .iter()
        .enumerate()
        .flat_map(|(index, reaction)| {
            [
                (reaction.burst_count > 0).then_some(Tab {
                    reaction: index,
                    burst: true,
                    count: reaction.burst_count,
                }),
                (reaction.count > 0).then_some(Tab {
                    reaction: index,
                    burst: false,
                    count: reaction.count,
                }),
            ]
        })
        .flatten()
        .collect();
    tabs.sort_by_key(|tab| std::cmp::Reverse(tab.count));
    tabs
}

/// The tab the modal opens on: the reaction and kind it was opened for (`selectedReaction`, as a pill's popout
/// passes it), else the first.
pub(super) fn opening_tab(
    reactions: &[dc_state::Reaction],
    tabs: &[Tab],
    wanted: Option<(&str, bool)>,
) -> usize {
    wanted
        .and_then(|(route, burst)| {
            tabs.iter().position(|tab| {
                tab.burst == burst
                    && reactions
                        .get(tab.reaction)
                        .is_some_and(|reaction| route_name(reaction) == route)
            })
        })
        .unwrap_or(0)
}

/// Module 406704 `Id` for a thread: the account can act in an active one, or in an archived one that is not locked
/// where it can send (`L`: SEND_MESSAGES_IN_THREADS and the parent's SEND_MESSAGES).
pub(super) fn can_act_in_thread(archived: bool, locked: bool, can_send: bool) -> bool {
    !archived || (!locked && can_send)
}

/// `eo`'s inline style for a super reaction's tab: the alphas of its fill and its 1px border, both in the emoji's
/// background colour (`xp(backgroundColor, opacity)` and `1.1 * opacity` when chosen, `.025` and `.05` when not).
pub(super) fn burst_tab_alphas(selected: bool, opacity: f32) -> (f32, f32) {
    if selected {
        (opacity, (1.1 * opacity).min(1.))
    } else {
        (0.025, 0.05)
    }
}

pub(super) fn encode(text: &str) -> String {
    text.bytes()
        .map(|byte| {
            if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~' | b':') {
                (byte as char).to_string()
            } else {
                format!("%{byte:02X}")
            }
        })
        .collect()
}

impl Root {
    pub(super) fn open_view_reactions(&mut self, message: Message, cx: &mut Context<Self>) {
        self.open_view_reactions_on(message.channel_id, message.id, message.reactions, None, cx);
    }

    /// The modal on the message `message` of `channel` with these `reactions`, on the tab of `wanted` (the reaction
    /// as its route names it, and whether it is the super reactions).
    pub(super) fn open_view_reactions_on(
        &mut self,
        channel: Id,
        message: Id,
        reactions: Vec<dc_state::Reaction>,
        wanted: Option<(&str, bool)>,
        cx: &mut Context<Self>,
    ) {
        let selected = opening_tab(&reactions, &tabs(&reactions), wanted);
        self.view_reactions = Some(ViewReactions {
            channel,
            message,
            reactions,
            selected,
            tabs_scroll: gpui::ScrollHandle::new(),
            reactors_scroll: gpui::ScrollHandle::new(),
        });
        self.load_reactors(cx);
    }

    /// The chosen tab and its reaction.
    fn selected_reaction(&self) -> Option<(Tab, &dc_state::Reaction)> {
        let view = self.view_reactions.as_ref()?;
        let tab = *tabs(&view.reactions).get(view.selected)?;
        Some((tab, view.reactions.get(tab.reaction)?))
    }

    fn reactors_key(&self) -> Option<String> {
        let view = self.view_reactions.as_ref()?;
        let (tab, reaction) = self.selected_reaction()?;
        Some(super::reaction_tip::reactors_key(
            REACTORS_PREFIX,
            view.message,
            &route_name(reaction),
            tab.burst,
        ))
    }

    /// The server of the message the modal is open on, whose nicknames and avatars its rows show.
    pub(super) fn view_reactions_guild(&self) -> Option<Id> {
        let view = self.view_reactions.as_ref()?;
        self.reaction_guild(view.channel)
    }

    pub(super) fn load_reactors(&mut self, cx: &mut Context<Self>) {
        let Some(view) = self.view_reactions.as_ref() else {
            return;
        };
        let Some(key) = self.reactors_key() else {
            return;
        };
        let Some((tab, reaction)) = self.selected_reaction() else {
            return;
        };
        let route = format!(
            "/channels/{}/messages/{}/reactions/{}?limit=100&type={}",
            view.channel,
            view.message,
            encode(&route_name(reaction)),
            u8::from(tab.burst)
        );
        let _ = self.requests.send(Request::Fetch { key, route });
        cx.notify();
    }

    /// A row of `ed`: the 32px avatar (the server's, in a server: the modal provides its guild id to `Avatar`), the
    /// name as the channel knows the user (module 562153 `getName`), then the username.
    fn reactor_row(
        &self,
        user: &User,
        mine: bool,
        removable: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let guild = self.view_reactions_guild();
        let avatar = self
            .images
            .get(&self.guild_avatar_source_in(user, guild).0)
            .or_else(|| self.images.get(&avatar_source(user).0))
            .cloned();
        let name = self
            .view_reactions
            .as_ref()
            .map(|view| self.reactor_display_name(view.channel, user))
            .unwrap_or_else(|| user.display_name().to_owned());
        let group = SharedString::from(format!("reactor-{}", user.id));
        let user_id = user.id;
        let time_label = self.view_reactions.as_ref().and_then(|view| {
            let (_, reaction) = self.selected_reaction()?;
            super::plugin_hooks::reaction_timestamps::timestamp_label(
                view.channel,
                view.message,
                user.id,
                &reaction.name,
                reaction.emoji_id,
            )
        });
        let sub_text = match time_label {
            Some(ts) => format!("{} at {ts}", user.username),
            None => user.username.clone(),
        };
        div()
            .id(SharedString::from(format!("reactor-row-{}", user.id)))
            .group(group.clone())
            .h(px(52.))
            .pl(px(16.))
            .flex()
            .items_center()
            .cursor_pointer()
            // A reactor opens their profile.
            .on_click(cx.listener(move |this, _, window, cx| {
                this.view_reactions = None;
                this.open_full_profile(user_id, window, cx);
            }))
            .child(
                div()
                    .size(px(32.))
                    .children(avatar.map(|image| img(image).size(px(32.)).rounded_full())),
            )
            .child(
                div()
                    .ml(px(10.))
                    .flex_1()
                    .min_w(px(0.))
                    .flex()
                    .flex_col()
                    // Not in the pinned client: RoleColorEverywhere's `reactorsList`
                    // (`plugin_hooks/role_color_everywhere.rs`).
                    .child(super::plugin_hooks::role_colored(
                        div().line_height(px(20.)).font_weight(FontWeight(500.)),
                        self.role_color_everywhere(
                            super::plugin_hooks::RolePlace::ReactorsList,
                            user.id,
                        ),
                        color("--text-default").into(),
                        name,
                    ))
                    .child(
                        div()
                            .text_size(px(12.))
                            .line_height(px(14.))
                            .text_color(color("--text-muted"))
                            .child(sub_text),
                    ),
            )
            // `S`: the account's own reaction, or anyone's for a moderator.
            .when(mine || removable, |this| {
                this.child(
                    div()
                        .id("reactor-remove")
                        .size(px(32.))
                        .rounded(px(8.))
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .justify_center()
                        .opacity(0.)
                        .group_hover(group, |style| style.opacity(1.))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.remove_reactor(user_id, mine, cx)
                        }))
                        .child(icon("friend_ignore", 16., "--text-subtle")),
                )
            })
            .into_any_element()
    }

    /// Module 112753 `ed` `S`: a moderator may take back anyone's reaction, with MANAGE_MESSAGES in the channel
    /// (`can(MANAGE_MESSAGES, channel)`) where the account can still act (module 406704 `Id`: not a thread, an active
    /// one, or an archived one that is not locked and where it can send).
    pub(super) fn can_remove_reactors(&self, channel: Id) -> bool {
        use dc_state::permissions::{
            MANAGE_MESSAGES, SEND_MESSAGES, SEND_MESSAGES_IN_THREADS, can_in_channel,
        };
        let Some(me) = self.stores.me() else {
            return false;
        };
        self.stores.guilds.iter().any(|guild| {
            if let Some(known) = guild.channels.iter().find(|known| known.id == channel) {
                return can_in_channel(guild, known, me, MANAGE_MESSAGES);
            }
            let Some(thread) = guild.threads.iter().find(|known| known.id == channel) else {
                return false;
            };
            let Some(parent) = guild
                .channels
                .iter()
                .find(|known| known.id == thread.parent_id)
            else {
                return false;
            };
            let can = |bits| can_in_channel(guild, parent, me, bits);
            can(MANAGE_MESSAGES)
                && can_act_in_thread(
                    thread.archived,
                    thread.locked,
                    can(SEND_MESSAGES_IN_THREADS) && can(SEND_MESSAGES),
                )
        })
    }

    /// The remove button of a row (`ee.et` with the row's user, `location: Message`, the tab's kind): the account's
    /// own reaction as the pills take it back, anyone else's on the typed route with their id. There is no
    /// confirmation; the row leaves the list at once (`MESSAGE_REACTION_REMOVE`).
    fn remove_reactor(&mut self, user: Id, mine: bool, cx: &mut Context<Self>) {
        let Some(view) = self.view_reactions.as_ref() else {
            return;
        };
        let (channel, message) = (view.channel, view.message);
        let Some((tab, reaction)) = self.selected_reaction() else {
            return;
        };
        let emoji = route_name(reaction);
        if mine {
            self.send_and_apply_reaction(
                channel,
                message,
                super::menu::ReactionOp {
                    emoji,
                    add: false,
                    location: "Message",
                    burst: tab.burst,
                },
                cx,
            );
            return;
        }
        let _ = self.requests.send(Request::React {
            channel,
            message,
            emoji: emoji.clone(),
            add: false,
            location: "Message",
            burst: tab.burst,
            user: Some(user),
        });
        self.note_reactor(
            message,
            &emoji,
            tab.burst,
            &serde_json::json!({"id": user.to_string()}),
            false,
        );
        cx.notify();
    }

    /// A reaction's emoji picture under the keys the pills use, asked for when the modal is the first to show it
    /// (a message the client no longer holds).
    fn reaction_image(&self, reaction: &dc_state::Reaction) -> Option<std::sync::Arc<gpui::Image>> {
        let (key, url) = match reaction.emoji_id {
            Some(id) => (
                format!("emoji-id:{id}"),
                Some(super::media_image::custom_reaction_emoji_url(
                    id,
                    reaction.animated,
                    self.pref_on("animate_emojis", true),
                )),
            ),
            None => (
                format!("emoji:{}", reaction.name),
                dc_tokens::emoji_file(&reaction.name)
                    .map(|file| format!("{}/assets/{file}", dc_proto::pin::WEBAPP_ORIGIN)),
            ),
        };
        let image = self.images.get(&key).cloned();
        if image.is_none()
            && let Some(url) = url
        {
            self.images.want(key, url);
        }
        image
    }

    /// `er` over a super reaction's list (`burstEmojiSection_quI2qP`: a centred column, 32px above and below): the
    /// emoji at 32px, 8px over its name in `body-md/medium` (`:name:`, or a unicode emoji's first shortcode). The
    /// official header first plays the emoji's super reaction effect with the emoji hidden (`hideEmoji`) and shows
    /// it when the effect ends; the effect is not drawn here, so the emoji shows at once.
    fn burst_header(&self) -> Option<AnyElement> {
        let (tab, reaction) = self.selected_reaction()?;
        if !tab.burst {
            return None;
        }
        let image = self.reaction_image(reaction);
        let label = super::reaction_tip::emoji_label(&reaction.name, reaction.emoji_id.is_some());
        Some(
            div()
                .relative()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .py(px(32.))
                .child(
                    div()
                        .size(px(32.))
                        .mb(px(8.))
                        .children(image.map(|image| img(image).size(px(32.)))),
                )
                .child(
                    div()
                        .text_size(px(16.))
                        .line_height(px(20.))
                        .font_weight(FontWeight(500.))
                        .text_color(color("--text-default"))
                        .child(label),
                )
                .into_any_element(),
        )
    }

    pub(super) fn view_reactions_modal(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let view = self.view_reactions.as_ref()?;
        let me: Option<Id> = self.stores.current_user.as_ref().map(|user| user.id);
        let removable = self.can_remove_reactors(view.channel);
        let pills: Vec<AnyElement> = tabs(&view.reactions)
            .into_iter()
            .enumerate()
            .filter_map(|(index, tab)| Some((index, tab, view.reactions.get(tab.reaction)?)))
            .map(|(index, tab, reaction)| {
                let picked = index == view.selected;
                // `eo`: a super reaction's tab is tinted with the emoji's colours (module 478840 `V`).
                let look = tab
                    .burst
                    .then(|| {
                        super::burst_colors::burst_look(
                            &reaction.burst_colors,
                            f64::from(super::saturation()),
                        )
                    })
                    .flatten();
                let image = self.reaction_image(reaction);
                div()
                    .id(SharedString::from(format!("reaction-tab-{index}")))
                    .mb(px(8.))
                    .w(px(73.))
                    .h(px(32.))
                    .px(px(4.))
                    .rounded(px(8.))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .when(look.is_none() && picked, |this| {
                        this.bg(color("--background-mod-normal"))
                    })
                    .when(look.is_none() && !picked, |this| {
                        this.hover(|style| style.bg(color("--background-mod-subtle")))
                    })
                    // The inline style wins over the classes' hover.
                    .when_some(look, |this, look| {
                        let (fill, border) = burst_tab_alphas(picked, look.opacity);
                        this.bg(super::rgba_of(look.background, fill))
                            .border_1()
                            .border_color(super::rgba_of(look.background, border))
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(view) = this.view_reactions.as_mut() {
                            view.selected = index;
                            view.reactors_scroll.set_offset(gpui::point(px(0.), px(0.)));
                        }
                        this.load_reactors(cx);
                    }))
                    .child(
                        div()
                            .pl(px(4.))
                            .pr(px(8.))
                            .py(px(4.))
                            .children(image.map(|image| img(image).size(px(24.)))),
                    )
                    .child(
                        div()
                            .text_size(px(14.))
                            .line_height(px(18.))
                            .font_weight(FontWeight(600.))
                            .text_color(color("--text-default"))
                            .when_some(look, |this, look| {
                                this.text_color(super::rgba_of(look.accent, 1.))
                            })
                            .child(tab.count.to_string()),
                    )
                    .into_any_element()
            })
            .collect();
        let reactors: Vec<User> = self
            .reactors_key()
            .and_then(|key| self.fetched.get(&key))
            .and_then(|body| body.as_array())
            .into_iter()
            .flatten()
            .filter_map(User::from_value)
            .collect();
        let rows: Vec<AnyElement> = reactors
            .iter()
            .map(|user| self.reactor_row(user, Some(user.id) == me, removable, cx))
            .collect();
        // `container_quI2qP`: 517 tall under a full-width rule, 17px below the title, clamped on short windows.
        let body_h = 517_f32.min((self.viewport.1 - 190.).max(200.));
        let body = div()
            .mt(px(1.))
            .mx(px(-24.))
            .h(px(body_h))
            .border_t_1()
            .border_color(color("--border-subtle"))
            .pl(px(24.))
            .flex()
            .child(
                div()
                    .relative()
                    .w(px(98.))
                    .h_full()
                    .border_r_1()
                    .border_color(color("--border-subtle"))
                    .child(
                        div()
                            .id("reaction-tabs")
                            .size_full()
                            .pt(px(16.))
                            .overflow_y_scroll()
                            .track_scroll(&view.tabs_scroll)
                            .children(pills),
                    )
                    // `scroller_quI2qP` (`516521.Ch` with `fade: true`, `thin_tqapBM fade_tqapBM`).
                    .child(super::scrollbar::thin_vertical_fade(
                        view.tabs_scroll.clone(),
                    )),
            )
            .child(
                // `reactorsContainer_quI2qP`: a super reaction's header over the list.
                div()
                    .flex_1()
                    .min_w(px(1.))
                    .h_full()
                    .flex()
                    .flex_col()
                    .children(self.burst_header())
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_h(px(0.))
                            .child(
                                div()
                                    .id("reactors")
                                    .size_full()
                                    .pt(px(12.))
                                    // `reactors_quI2qP`: 24px end padding beside the `auto` scroller's stable 16px
                                    // gutter.
                                    .pr(px(40.))
                                    .overflow_y_scroll()
                                    .track_scroll(&view.reactors_scroll)
                                    .children(rows),
                            )
                            // `reactors_quI2qP` (`475825.Ei` with `fade: true`, `auto_tqapBM fade_tqapBM`).
                            .child(super::scrollbar::auto_vertical_fade(
                                view.reactors_scroll.clone(),
                            )),
                    ),
            )
            .into_any_element();
        Some(modal::render(
            modal::Spec {
                id: "view-reactions-modal",
                title: "Reactions".into(),
                subtitle: None,
                body: Some(body),
                buttons: Vec::new(),
                close: Box::new(|this, _, _| this.view_reactions = None),
            },
            cx,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::{Tab, opening_tab, tabs};

    fn reaction(name: &str, count: u64, burst_count: u64) -> dc_state::Reaction {
        dc_state::Reaction {
            name: name.to_owned(),
            emoji_id: None,
            animated: false,
            count,
            me: false,
            burst_count,
            me_burst: false,
            burst_colors: Vec::new(),
        }
    }

    #[test]
    fn super_and_plain_reactions_are_tabs_of_their_own_most_reacted_first() {
        let reactions = [
            reaction("a", 1, 0),
            reaction("b", 5, 2),
            reaction("c", 0, 3),
        ];
        let tab = |reaction, burst, count| Tab {
            reaction,
            burst,
            count,
        };
        assert_eq!(
            tabs(&reactions),
            [
                tab(1, false, 5),
                tab(2, true, 3),
                tab(1, true, 2),
                tab(0, false, 1)
            ]
        );
    }

    #[test]
    fn a_moderator_can_act_in_a_thread_unless_it_is_archived_and_locked() {
        use super::can_act_in_thread;
        assert!(can_act_in_thread(false, true, false));
        assert!(can_act_in_thread(true, false, true));
        assert!(!can_act_in_thread(true, false, false));
        assert!(!can_act_in_thread(true, true, true));
    }

    #[test]
    fn a_super_reaction_tab_is_tinted_by_its_emoji() {
        use super::burst_tab_alphas;
        let (fill, border) = burst_tab_alphas(true, 0.2);
        assert_eq!(fill, 0.2);
        assert!((border - 0.22).abs() < 1e-6);
        assert_eq!(burst_tab_alphas(false, 0.2), (0.025, 0.05));
        assert_eq!(burst_tab_alphas(true, 0.95).1, 1.);
    }

    #[test]
    fn the_modal_opens_on_the_reaction_it_was_opened_for() {
        let reactions = [reaction("a", 1, 0), reaction("b", 5, 2)];
        let list = tabs(&reactions);
        assert_eq!(opening_tab(&reactions, &list, Some(("a", false))), 2);
        assert_eq!(opening_tab(&reactions, &list, Some(("b", true))), 1);
        assert_eq!(opening_tab(&reactions, &list, Some(("b", false))), 0);
        // Unknown, or opened from the message menu: the first tab.
        assert_eq!(opening_tab(&reactions, &list, Some(("z", false))), 0);
        assert_eq!(opening_tab(&reactions, &list, None), 0);
    }
}
