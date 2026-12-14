//! Someone else's profile popout (`user-profile-popout`): the profile theme around a 300px card, Add Friend and More
//! on the banner, the 80px avatar (it opens the full profile), names with pronouns and badges, mutual friends and
//! servers, the bio, and "Message @name" (module 784886: Enter sends to their DM, opens it and closes the popout).
//! Measured in `design/dom/popouts/user-popout-other-darker-cozy.json`.

use super::motion::{PopKind, PopSide, Popout as _};
use super::profile::Popout;
use super::profile_menu::Which;
use super::{Root, color, icon};
use crate::editor::{Editor, EditorEvent};
use crate::parity::Parity;
use dc_state::Id;
use gpui::{
    AnyElement, BoxShadow, Context, Entity, FontWeight, Hsla, IntoElement, MouseButton,
    MouseDownEvent, Pixels, Point, ScrollHandle, Subscription, anchored, deferred, div, hsla, img,
    linear_color_stop, linear_gradient, point, prelude::*, px, rgb,
};
use std::cell::Cell;
use std::rc::Rc;

/// Minimum height of the profile popout quick-DM box (`--custom-channel-textarea-text-area-height`,
/// Phoenix `profile-message-input` `0x1421bff68`).
const POPOUT_MESSAGE_MIN_HEIGHT: f32 = 44.;

/// Maximum height of the profile popout quick-DM scroller: `50vh` (`--custom-channel-textarea-text-area-max-height`,
/// Phoenix `0x1421c00e9` `height * 0.5`), clamped to stay at least one line tall and leave banner room on short windows.
fn popout_message_max_height(viewport_height: f32) -> f32 {
    let room = (viewport_height - 220.).max(POPOUT_MESSAGE_MIN_HEIGHT);
    (viewport_height * 0.5).clamp(POPOUT_MESSAGE_MIN_HEIGHT, room)
}

/// The popout's message field, its vertical scroll handle, caret-follow memory, and subscription.
pub(crate) struct PopoutMessage {
    pub editor: Entity<Editor>,
    scroll: ScrollHandle,
    caret_seen: Rc<Cell<Option<(usize, usize)>>>,
    _events: Subscription,
}

fn ordered_roles(guild: &dc_state::Guild, member: &dc_state::members::Member) -> Vec<Id> {
    let mut roles: Vec<_> = member
        .roles
        .iter()
        .copied()
        .filter(|id| *id != guild.id && guild.roles.contains_key(id))
        .collect();
    roles.sort_by_key(|id| {
        let role = guild.role_info.get(id).copied().unwrap_or_default();
        (role.guild_connection, std::cmp::Reverse(role.position), *id)
    });
    roles
}

impl Root {
    pub(super) fn profile_role_chips(
        &self,
        user: Id,
        strong: Hsla,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        self.profile_role_chip_list(self.guild?, user, strong, Some(cx))
    }

    pub(super) fn profile_role_chips_for(
        &self,
        guild: Id,
        user: Id,
        strong: Hsla,
    ) -> Option<AnyElement> {
        self.profile_role_chip_list(guild, user, strong, None)
    }

    fn profile_role_chip_list(
        &self,
        guild: Id,
        user: Id,
        strong: Hsla,
        mut cx: Option<&mut Context<Self>>,
    ) -> Option<AnyElement> {
        let guild = self.stores.guilds.iter().find(|known| known.id == guild)?;
        let member = self.stores.members.get(guild.id, user)?;
        let roles = ordered_roles(guild, member);
        let none = roles.is_empty();
        // 403369 passes allowEditing for the profile popout, including a member with no roles.
        let can_add =
            cx.is_some() && self.my_permission(guild.id, None, dc_state::permissions::MANAGE_ROLES);
        // Not in the pinned client: PermissionsViewer's button after the list (`plugin_hooks/permissions_viewer.rs`).
        let viewer = match cx.as_deref_mut() {
            Some(cx) => self.permissions_viewer_button(guild.id, user, cx),
            None => None,
        };
        if none && !can_add {
            return None;
        }
        let palette = self.profile_palette(user, Some(guild.id), false);
        let border = palette.token(if palette.themed {
            "--user-profile-border"
        } else {
            "--border-subtle"
        });
        let dot_halo = palette.token("--background-base-lowest");
        // Not in the pinned client: BetterRoleDot can draw them with dots (`plugin_hooks/better_role_dot.rs`).
        let role_dot_style = self.popout_role_dots();
        let guild_shows_icons = guild.features.iter().any(|feature| feature == "ROLE_ICONS");
        Some(
            div()
                .parity("profile-roles")
                .mt(px(2.))
                .flex()
                .flex_wrap()
                .gap(px(4.))
                .children(roles.into_iter().map(|id| {
                    let role = guild.role_info.get(&id).copied().unwrap_or_default();
                    let tint = if role.color == 0 {
                        color("--primary-300")
                    } else {
                        rgb(role.color)
                    };
                    let indicator = match (role_dot_style, guild.role_colors_of(id)) {
                        // `roleDot` (`m.W` of 545442): 12px halo with a 10px inner dot.
                        (true, Some(colors)) => div()
                            .mx(px(4.))
                            .size(px(12.))
                            .flex_none()
                            .rounded_full()
                            .bg(dot_halo)
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                gpui::img(super::role_gradient::circle(&colors, 10, 1.))
                                    .size(px(10.)),
                            ),
                        (true, None) => div()
                            .mx(px(4.))
                            .size(px(12.))
                            .flex_none()
                            .rounded_full()
                            .bg(dot_halo)
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(div().size(px(10.)).rounded_full().bg(tint)),
                        // `roleCircle` (`m.R` of 545442): the gradient or solid tint on the 12px circle.
                        (false, Some(colors)) => div().mx(px(4.)).size(px(12.)).flex_none().child(
                            gpui::img(super::role_gradient::circle(&colors, 12, 1.)).size(px(12.)),
                        ),
                        (false, None) => div()
                            .mx(px(4.))
                            .size(px(12.))
                            .flex_none()
                            .rounded_full()
                            .bg(tint),
                    };
                    let role_icon = self.role_icon_art(guild, id, 12.).or_else(|| {
                        let picture = guild.role_icons.get(&id)?;
                        if !guild_shows_icons && !picture.subscription {
                            return None;
                        }
                        let emoji = picture.unicode_emoji.as_deref()?;
                        Some(
                            div()
                                .text_size(px(12.))
                                .line_height(px(12.))
                                .child(emoji.to_owned())
                                .into_any_element(),
                        )
                    });
                    let weak_right = self.weak.clone();
                    let weak_left = self.weak.clone();
                    let weak_remove = self.weak.clone();
                    let me = self.stores.current_user.as_ref().map(|u| u.id);
                    let removable = can_add
                        && !role.guild_connection
                        && !role.managed
                        && me.is_some_and(|me| {
                            dc_state::permissions::role_is_higher(guild, me, &guild.my_roles, id)
                        });
                    let clickable = super::plugin_hooks::clickable_roles::is_enabled();
                    let probe_key = format!("profile-role-{id}");
                    let role_name = guild.roles[&id].clone();
                    let guild_id = guild.id;
                    div()
                        .id(gpui::SharedString::from(probe_key.clone()))
                        .relative()
                        .min_h(px(24.))
                        .max_w_full()
                        .pl(px(2.))
                        .pr(px(if removable { 0. } else { 8. }))
                        .border_1()
                        .border_color(border)
                        .rounded(px(8.))
                        .flex()
                        .items_center()
                        .when(clickable, |this| {
                            let key = probe_key.clone();
                            this.cursor_pointer().on_mouse_up(
                                gpui::MouseButton::Left,
                                move |_, _, app: &mut gpui::App| {
                                    let _ = weak_left.update(app, |this, cx| {
                                        this.clickable_role_open(id, &key, cx);
                                    });
                                },
                            )
                        })
                        .child(self.anchor_probe(&probe_key))
                        // Module 166005 `K`: the chip's `dev-context` menu (Copy Role ID) in developer mode, in the
                        // popout and the full profile alike.
                        .on_mouse_up(
                            gpui::MouseButton::Right,
                            move |event: &gpui::MouseUpEvent, _, app: &mut gpui::App| {
                                let _ = weak_right.update(app, |this, cx| {
                                    if this.open_role_chip_menu(id, event.position, cx) {
                                        cx.stop_propagation();
                                    }
                                });
                            },
                        )
                        // Not in the pinned client: BetterRoleDot copies a dot's colour.
                        .child(match cx.as_deref_mut() {
                            Some(cx) if role_dot_style && role.color != 0 => self.role_dot_copy(
                                format!("popout-{id}"),
                                role.color,
                                indicator,
                                cx,
                            ),
                            _ => indicator.into_any_element(),
                        })
                        .when(role.guild_connection, |this| {
                            this.child(icon("share_link", 12., "--text-default"))
                        })
                        .child(
                            div()
                                .min_w(px(0.))
                                .truncate()
                                .text_size(px(12.))
                                .line_height(px(16.))
                                .font_weight(FontWeight(400.))
                                .text_color(strong)
                                .child(role_name.clone()),
                        )
                        // `.roleIcon_xL50-d`: 12px, 4px after the name.
                        .children(role_icon.map(|art| div().flex_none().ml(px(4.)).child(art)))
                        .when(removable, |chip| {
                            chip.child(
                                div()
                                    .id(gpui::SharedString::from(format!(
                                        "profile-role-remove-{id}"
                                    )))
                                    .aria_label(dc_intl::format(
                                        "QrxwhY",
                                        &[(
                                            "roleName",
                                            dc_intl::Arg::Str(role_name.as_str().into()),
                                        )],
                                    ))
                                    .flex_none()
                                    .w(px(23.))
                                    .h(px(24.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .child(icon(
                                        "sb_close",
                                        12.,
                                        if super::popout_roles::remove_icon_is_dark(role.color) {
                                            "--primary-630"
                                        } else {
                                            "--interactive-icon-default"
                                        },
                                    ))
                                    .on_mouse_up(
                                        gpui::MouseButton::Left,
                                        move |_, _, app: &mut gpui::App| {
                                            app.stop_propagation();
                                            let _ = weak_remove.update(app, |this, cx| {
                                                this.remove_member_role(guild_id, user, id, cx);
                                            });
                                        },
                                    )
                                    .on_click(|_, _, cx| cx.stop_propagation()),
                            )
                        })
                }))
                .when_some(cx.filter(|_| can_add), |row, cx| {
                    row.child(self.profile_role_add_button(guild.id, user, none, cx))
                })
                .children(viewer)
                .into_any_element(),
        )
    }

    /// The "Message @name" field for `user`'s popout.
    pub(super) fn popout_message(&mut self, user: Id, cx: &mut Context<Self>) -> PopoutMessage {
        let name = self
            .stores
            .users
            .get(&user)
            .map(|known| known.display_name().to_owned())
            .unwrap_or_default();
        let palette = self.profile_palette(user, self.guild, false);
        let max_len = self.account_premium().max_message_length();
        let editor = cx.new(|cx| {
            // `editor_q6l9qz`: 14px on 22px lines on the profile's own tokens.
            let style = crate::editor::EditorStyle {
                size: 14.,
                line_height: 22.,
                text: palette.token("--text-default").into(),
                placeholder: palette.token("--text-muted").into(),
                caret: palette.token("--text-default").into(),
                ..super::editor_style()
            };
            let mut editor = Editor::new(style, cx);
            editor.set_max_utf16(max_len);
            editor.set_placeholder(dc_intl::format("0ZQw/X", &[("name", name.clone().into())]));
            editor.set_ellipsis_placeholder(true);
            editor
        });
        let events = cx.subscribe(&editor, move |this, _, event: &EditorEvent, cx| {
            match event {
                EditorEvent::Submit(text) => {
                    let content = text.trim().to_owned();
                    if !content.is_empty()
                        && content.encode_utf16().count()
                            <= this.account_premium().max_message_length()
                    {
                        this.message_from_popout(user, content, cx);
                    }
                }
                EditorEvent::Cancel => this.profile = None,
                EditorEvent::Edited => {}
            }
            cx.notify();
        });
        PopoutMessage {
            editor,
            scroll: ScrollHandle::new(),
            caret_seen: Rc::new(Cell::new(None)),
            _events: events,
        }
    }

    /// `p.p({userId, content, openChannel: true})`: the message in their DM (made first when there is none), the DM
    /// opened, the popout closed.
    fn message_from_popout(&mut self, user: Id, content: String, cx: &mut Context<Self>) {
        let existing = self
            .stores
            .private_channels
            .iter()
            .find(|channel| channel.recipients == [user])
            .map(|channel| channel.id);
        self.send_link_to_dm(user, content);
        match existing {
            Some(channel) => self.select_home(Some(channel)),
            None => self.open_dm_after_send = true,
        }
        self.profile = None;
        cx.notify();
    }

    pub(super) fn other_popout(
        &self,
        popout: &Popout,
        window: &gpui::Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let user = self.stores.users.get(&popout.user)?.clone();
        let id = user.id;
        // Module 589022: an app (a bot that is a user) gets the bot popout of module 476897.
        let bot = super::profile_bot::app_bot(&user);
        let palette = self.profile_palette(id, self.guild, false);
        let light = palette.theme.as_ref().map_or(
            super::theme() == dc_tokens::Theme::Light,
            super::profile_theme::ProfileTheme::light,
        );
        let strong: Hsla = palette.text;
        let body = self.fetched.get(&format!("profile:{id}"));
        let private = !bot && body.is_some_and(|body| body["private"] == true);
        let display_name = self
            .smyn_first_name(
                &user,
                self.guild,
                super::plugin_hooks::show_me_your_name::Place::ProfilePopout,
            )
            .unwrap_or_else(|| self.guild_display_name(&user));
        let presence = self.stores.status(id).to_owned();
        let banner = if palette.themed {
            palette.top
        } else {
            self.banner_color(&user)
        };
        let for_guild = self.guild.is_some_and(|guild| {
            body.is_some_and(|body| {
                body["guild_member_profile"].is_object()
                    && body["guild_member_profile"]["guild_id"]
                        .as_str()
                        .is_none_or(|id| id == guild.to_string().as_str())
            })
        });
        let pronouns = body
            .and_then(|body| {
                for_guild
                    .then(|| {
                        body["guild_member_profile"]["pronouns"]
                            .as_str()
                            .filter(|pronouns| !pronouns.is_empty())
                    })
                    .flatten()
                    .or_else(|| body["user_profile"]["pronouns"].as_str())
            })
            .filter(|pronouns| !pronouns.is_empty())
            .map(str::to_owned);
        let bio = body
            .and_then(|body| {
                for_guild
                    .then(|| {
                        body["guild_member_profile"]["bio"]
                            .as_str()
                            .filter(|bio| !bio.is_empty())
                    })
                    .flatten()
                    .or_else(|| body["user_profile"]["bio"].as_str())
            })
            .filter(|bio| !bio.is_empty())
            .map(str::to_owned);
        let bio = super::dm_profile::shown_bio(id, bio);
        let subtle = palette.subtle;
        let default: Hsla = palette.token("--text-default").into();
        let header: AnyElement = div()
            .relative()
            .h(px(138.))
            .flex_none()
            .child(
                div()
                    .parity("profile-banner")
                    .h(px(105.))
                    .rounded_t(px(6.))
                    .overflow_hidden()
                    .relative()
                    .bg(banner)
                    .children(self.profile_banner_image(id).map(|image| {
                        img(image)
                            .size_full()
                            .rounded_t(px(6.))
                            .object_fit(gpui::ObjectFit::Cover)
                    }))
                    .children(self.live_banner(id, 300., 105., cx)),
            )
            .child(
                // `avatar_WRLIGC clickable`: "View Full Profile".
                div()
                    .absolute()
                    .left(px(8.))
                    .top(px(53.))
                    .size(px(92.))
                    .rounded_full()
                    .bg(palette.top)
                    .child(
                        div()
                            .size(px(92.))
                            .rounded_full()
                            .bg(palette.overlay)
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                self.with_tip(
                                    "popout-avatar-tip",
                                    super::tooltip::Tip::text(
                                        dc_intl::t!("+Xp3hq"),
                                        super::tooltip::Side::Top,
                                    ),
                                    div()
                                        .id("popout-avatar")
                                        .group("other-popout-avatar")
                                        .relative()
                                        .size(px(80.))
                                        .rounded_full()
                                        .cursor_pointer()
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.profile = None;
                                            this.open_full_profile(id, window, cx);
                                        }))
                                        .child(self.profile_avatar_hoverable(
                                            &user,
                                            self.guild,
                                            &presence,
                                            "other-popout-avatar",
                                            cx,
                                        )),
                                    cx,
                                ),
                            ),
                    ),
            )
            // The custom status bubble beside the avatar, placed against it as this account's popout places its own
            // (`outer_rmCN9_` 95px right of and 43px below the avatar's ring).
            .children(self.status_bubble_at(
                id,
                self.guild,
                &palette,
                ("popout-status-bubble", 8. + 95., 53. + 43.),
                window,
                cx,
            ))
            .into_any_element();
        // The buttons on the banner sit on the top layer, above the profile effect (z-index 3 against its 2), so they
        // are drawn after it as children of the card body: 32px down when the private heading precedes the header.
        let actions: AnyElement = if bot {
            // 476897's banner holds only the bot overflow menu (module 630891).
            div()
                .parity("profile-actions")
                .absolute()
                .top(px(14.))
                .right(px(10.))
                .flex()
                .child(self.bot_more_button(id, "bot-popout-more", cx))
                .into_any_element()
        } else {
            div()
                .parity("profile-actions")
                .absolute()
                .top(px(if private { 46. } else { 14. }))
                .right(px(10.))
                .flex()
                .gap(px(8.))
                .child(self.profile_friend_button_at(id, "popout-friend", cx))
                .child(self.profile_more_button_at(id, "popout-more", cx))
                .into_any_element()
        };
        // The bot popout draws no profile effect.
        let effect = self
            .profile_effect_sku(id)
            .filter(|_| !bot)
            .and_then(|sku| {
                let hovering = self.profile_effect_hovered("popout");
                self.profile_effect_layer(
                    "popout",
                    sku,
                    super::profile_effects::Surface::profile(300., hovering),
                    window,
                    cx,
                )
            });
        let names: AnyElement = if bot {
            // Module 465829 with the app tag, the note button (243166) shown while the card is hovered.
            let hovering = self.profile_effect_hovered("popout");
            self.profile_names(
                "bot-popout",
                &user,
                self.guild,
                &palette,
                Some(hovering),
                false,
                cx,
            )
            .into_any_element()
        } else {
            let has_pronouns = pronouns.is_some();
            let has_tag = user.tag.is_some() && !super::plugin_hooks::declutter::hides_clan_tag();
            div()
                .flex()
                .flex_col()
                .child(
                    div()
                        .h(px(24.))
                        .flex()
                        .items_center()
                        .child(
                            div()
                                .id("popout-display-name")
                                .cursor_pointer()
                                .hover(|style| style.underline())
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.profile = None;
                                    this.open_full_profile(id, window, cx);
                                }))
                                .text_size(px(20.))
                                .line_height(px(24.))
                                .font_weight(FontWeight(600.))
                                .text_color(strong)
                                .child(super::name_styles::probed(
                                    super::name_styles::name(
                                        format!("popout-name-{id}"),
                                        display_name.clone(),
                                        self.name_styles(&user, self.guild).as_ref(),
                                        super::name_styles::Display::Animated,
                                    ),
                                    "profile-name-styled",
                                )),
                        )
                        // Not in the pinned client: MoreUserTags (`plugin_hooks/more_user_tags.rs`).
                        .children(self.more_user_tags_profile_tag(&user, self.guild)),
                )
                .child(
                    div()
                        .min_h(px(24.))
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_x(px(if has_pronouns || has_tag { 6. } else { 9.33 }))
                        .gap_y(px(2.))
                        .text_size(px(14.))
                        .line_height(px(18.))
                        .text_color(strong)
                        .child({
                            let (shown, concealed) = self.profile_username(&user);
                            let line = div()
                                .id("popout-username")
                                .cursor_pointer()
                                .hover(|style| style.underline())
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.profile = None;
                                    this.open_full_profile(id, window, cx);
                                }))
                                .child(shown);
                            // Module 297413: a concealed name carries "Streamer Mode Enabled".
                            if concealed {
                                self.with_tip(
                                    "popout-username-streamer",
                                    super::tooltip::Tip::text(
                                        dc_intl::t("Br1ls3"),
                                        super::tooltip::Side::Top,
                                    ),
                                    line,
                                    cx,
                                )
                                .into_any_element()
                            } else {
                                line.into_any_element()
                            }
                        })
                        .when_some(pronouns, |this, pronouns| {
                            let tip = super::tooltip::Tip::text(
                                dc_intl::t!("GI2A8C"),
                                super::tooltip::Side::Top,
                            )
                            .after(300);
                            let target = div()
                                .id(gpui::SharedString::from(format!("popout-pronouns-{id}")))
                                .mr(px(2.))
                                .child(pronouns);
                            this.child(
                                div()
                                    .mx(px(1.))
                                    .flex_none()
                                    .size(px(4.))
                                    .rounded_full()
                                    .bg(default),
                            )
                            .child(self.with_tip(
                                format!("popout-pronouns-tip-{id}"),
                                tip,
                                target,
                                cx,
                            ))
                        })
                        .children(
                            (!super::plugin_hooks::declutter::hides_clan_tag())
                                .then_some(user.tag.as_ref())
                                .flatten()
                                .map(|tag| {
                                    if let Some(url) = tag.badge_url()
                                        && !self.images.contains_key(&url)
                                    {
                                        self.want_image(url.clone(), url, cx);
                                    }
                                    self.profile_server_tag_button(
                                        tag,
                                        &palette,
                                        format!("popout-tag-{id}"),
                                        cx,
                                    )
                                }),
                        )
                        .children(self.badge_pill("popout", id, &palette, cx))
                        .children(self.timezones_profile_badge(format!("tz-pop-{id}"), id, cx))
                        .when(super::plugin_hooks::review_db::config().is_some(), |row| {
                            let name = display_name.clone();
                            row.child(
                                div()
                                    .id(gpui::SharedString::from(format!("rdb-pop-{id}")))
                                    .px(px(6.))
                                    .py(px(1.))
                                    .rounded(px(4.))
                                    .bg(super::color("--background-mod-subtle"))
                                    .cursor_pointer()
                                    .text_size(px(11.))
                                    .text_color(super::color("--text-link"))
                                    .child("Reviews")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.profile = None;
                                        this.open_review_db_modal(id, name.clone(), cx);
                                    })),
                            )
                        }),
                )
                .into_any_element()
        };
        let content: AnyElement = div()
            .pl(px(16.))
            .pt(px(4.))
            // The reference reserves an additional 8px scrollbar gutter.
            .pr(px(16.))
            .pb(px(8.))
            .flex()
            .flex_col()
            .gap(px(12.))
            .children(self.profile_fetch_warning(id))
            .child(names)
            .when(!bot, |this| {
                this.children(self.profile_mutuals("popout", id, &palette, cx))
            })
            .when(bot, |this| {
                // 791556 as the DM profile draws it (`body-sm` for one count, avatars before the friends).
                this.children(self.profile_mutuals("bot-popout", id, &palette, cx))
            })
            .when(bot, |this| {
                this.children(self.bot_popout_buttons(id, &palette, cx))
            })
            // Module 348434: the private notice (501193 in the profile's `Overlay`) sits after the mutuals and
            // before the bio.
            .when(private, |this| {
                this.child(div().parity("private-profile-notice").child(
                    super::profile_board::private_notice(&display_name, &palette),
                ))
            })
            .when_some(bio, |this, bio| {
                this.children(self.clamped_bio_with_opts(
                    id,
                    &bio,
                    strong,
                    &palette,
                    ClampedBioOpts {
                        hide_personal_info: self.streamer_hides_personal(),
                        view_full_bio_disabled: false,
                        close_popout: true,
                    },
                    cx,
                ))
            })
            .children(self.game_collection(
                "popout",
                super::dm_profile::BreadcrumbSurface::Popout,
                id,
                &palette,
                cx,
            ))
            .children(self.live_activity_cards(
                id,
                super::live_activity::Surface::Popout,
                strong,
                subtle,
                cx,
            ))
            .children(self.profile_voice_card(id, &palette, false, cx))
            .when(bot, |this| {
                this.children(self.profile_commands_section(id, &palette, cx))
                    .children(self.bot_roles_section(id, &palette, cx))
            })
            .when(!bot, |this| {
                this.children(self.profile_role_chips(id, strong, cx))
            })
            // Not in the pinned client: ShowConnections (`plugin_hooks/show_connections.rs`).
            .children(self.connections_row(id, false, cx))
            .children(self.github_repos_popout_card(id, cx))
            .children(self.song_spotlight_profile_section(id, false, cx))
            .into_any_element();
        let window_height = f32::from(window.viewport_size().height);
        let message_max_h = popout_message_max_height(window_height);
        // 848674: a bot's popout has the field only when the account may write to it (module 570287).
        let message_shown = !bot || self.bot_can_message(id);
        let message: Option<AnyElement> =
            popout
                .message
                .as_ref()
                .filter(|_| message_shown)
                .map(|message| {
                    let focus_editor = message.editor.clone();
                    let scroll = message.scroll.clone();
                    div()
                        .px(px(16.))
                        .pb(px(12.))
                        .child(
                            // `scrollableContainer_2x8-Qn` / Phoenix `profile-message-input`: grows from 44px up to
                            // 50vh with `overflow-x: hidden; overflow-y: scroll`, sticky top-right 44px emoji slot.
                            div()
                                .relative()
                                .min_h(px(POPOUT_MESSAGE_MIN_HEIGHT))
                                .max_h(px(message_max_h))
                                .rounded(px(8.))
                                .bg(palette.token("--background-mod-subtle"))
                                .overflow_hidden()
                                .flex()
                                .items_start()
                                .child(
                                    div()
                                        .id("profile-message-scroll")
                                        .relative()
                                        .flex_1()
                                        .min_w_0()
                                        .min_h(px(POPOUT_MESSAGE_MIN_HEIGHT))
                                        .max_h(px(message_max_h))
                                        .overflow_y_scroll()
                                        .track_scroll(&scroll)
                                        .pl(px(15.))
                                        .py(px(11.))
                                        .cursor(gpui::CursorStyle::IBeam)
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            move |event: &MouseDownEvent, window, cx| {
                                                focus_editor.update(cx, |editor, cx| {
                                                    editor.on_mouse_down(event, window, cx);
                                                });
                                            },
                                        )
                                        .child(message.editor.clone())
                                        .child(super::caret_follow(
                                            message.editor.clone(),
                                            scroll.clone(),
                                            message.caret_seen.clone(),
                                        )),
                                )
                                .child({
                                    let field = message.editor.clone();
                                    div()
                                        .h(px(POPOUT_MESSAGE_MIN_HEIGHT))
                                        .flex_none()
                                        .mr(px(4.))
                                        .flex()
                                        .items_center()
                                        .child(
                                            div()
                                                .id("popout-emoji")
                                                .size(px(32.))
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .cursor_pointer()
                                                .on_click(cx.listener(
                                                    move |this,
                                                          event: &gpui::ClickEvent,
                                                          window,
                                                          cx| {
                                                        let at = event.position();
                                                        this.picker_field = Some(field.clone());
                                                        this.open_picker(
                                                            super::picker::Target::Field,
                                                            gpui::point(at.x, at.y - px(24.)),
                                                            window,
                                                            cx,
                                                        );
                                                    },
                                                ))
                                                .children(self.images.get("emoji_button").cloned().map(
                                                    |picture| {
                                                        img(picture).size(px(18.)).grayscale(true)
                                                    },
                                                )),
                                        )
                                })
                                .child(super::scrollbar::thin_vertical_fade(scroll)),
                        )
                        .into_any_element()
                });
        // The frame of module 744808 over the popout (`user-profile-popout`), when the window is taller than 480px.
        let (frame_back, frame_front) = if bot {
            (Vec::new(), Vec::new())
        } else {
            self.profile_frame_layers(
                id,
                304.,
                None,
                super::profile_frames::FrameSurface::Popout,
                window_height,
            )
        };
        // A framed popout (`themeContainer_NOlkhE.custom-profile-frame`): room for the bottom staple below it, a
        // `max-height` short of both overflows, and in place of its ring and `--shadow-high` the `:before` backdrop's
        // `20px 20px 30px` shadow at the theme's `--custom-profile-frame-drop-shadow-opacity`.
        let themed = palette.theme.is_some();
        let framed = (!bot)
            .then(|| {
                self.profile_frame_margins(
                    id,
                    super::profile_frames::FrameSurface::Popout,
                    themed,
                    window_height,
                )
            })
            .flatten()
            .zip(self.profile_frame(id));
        let (frame_bottom, height_cut) = framed.as_ref().map_or((0., 0.), |(margins, frame)| {
            (margins.bottom, frame.popout_height_cut(themed))
        });
        let shadows = if framed.is_some() {
            vec![BoxShadow {
                color: hsla(
                    0.,
                    0.,
                    0.,
                    super::profile_frames::drop_shadow_opacity(super::theme()),
                ),
                offset: point(px(20.), px(20.)),
                blur_radius: px(30.),
                spread_radius: px(0.),
                inset: false,
            }]
        } else {
            vec![super::shadow_border_in(light), super::shadow_high_in(light)]
        };
        let card = div()
            .parity("user-popout")
            .id("profile-popout")
            .aria_label(dc_intl::format(
                "KRe1Fk",
                &[("name", dc_intl::Arg::Str(display_name.as_str().into()))],
            ))
            .on_hover(cx.listener(|this, inside: &bool, _, cx| {
                this.profile_effect_hover("popout", *inside, cx);
            }))
            .occlude()
            .relative()
            .w(px(304.))
            .max_h(window.viewport_size().height - px(20. + height_cut))
            .p(px(2.))
            .children(frame_back)
            .rounded(px(8.))
            .bg(linear_gradient(
                180.,
                linear_color_stop(palette.top, 0.),
                linear_color_stop(palette.bottom, 1.),
            ))
            .shadow(shadows)
            .child(
                div()
                    .relative()
                    .rounded(px(6.))
                    .max_h(window.viewport_size().height - px(24. + height_cut))
                    .bg(palette.overlay)
                    .pb(px(4.))
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    // `banner_B_p0HC` of module 312381 in the popout: 8px around the lock and Private Profile in
                    // `--text-default`, 8px pulled under the header; `--background-surface-higher`, or on a themed
                    // profile the top of the theme's gradient (primary to secondary over 600px).
                    .when(private, |this| {
                        let text = palette.token("--text-default");
                        this.child(
                            div()
                                .parity("private-profile-heading")
                                .h(px(32.))
                                .flex_none()
                                .mb(px(-8.))
                                .rounded_t(px(6.))
                                .map(|band| match palette.theme.as_ref() {
                                    Some(theme) => {
                                        let (top, bottom) =
                                            super::profile_theme::popout_private_band(theme, 32.);
                                        band.bg(gpui::linear_gradient(
                                            180.,
                                            gpui::linear_color_stop(top, 0.),
                                            gpui::linear_color_stop(bottom, 1.),
                                        ))
                                    }
                                    None => band.bg(color("--background-surface-higher")),
                                })
                                .flex()
                                .items_center()
                                .justify_center()
                                .gap(px(4.))
                                .child(
                                    gpui::svg()
                                        .path("icons/access_lock.svg")
                                        .size(px(16.))
                                        .text_color(text),
                                )
                                .child(
                                    div()
                                        .text_size(px(14.))
                                        .line_height(px(16.))
                                        .font_weight(FontWeight(600.))
                                        .text_color(text)
                                        .child(dc_intl::t!("KPnd2O")),
                                ),
                        )
                    })
                    .child(header)
                    .child(
                        div()
                            .relative()
                            .min_h(px(0.))
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .id("profile-body-scroll")
                                    .min_h(px(0.))
                                    .overflow_y_scroll()
                                    .track_scroll(&popout.scroll)
                                    .child(content),
                            )
                            // `body_NOlkhE` (`95362.Ip` with `fade: true`, `thin_tqapBM fade_tqapBM`).
                            .child(super::scrollbar::thin_vertical_fade(popout.scroll.clone())),
                    )
                    .children(message.map(|message| div().flex_none().child(message)))
                    .when(bot, |c| {
                        c.children(self.bot_conjure_footer(id, self.guild, &palette, cx))
                    })
                    .children(effect)
                    .child(actions),
            )
            .children(frame_front);
        let at: Point<Pixels> = if popout.left {
            point(popout.anchor.left() - px(320.), popout.anchor.top())
        } else {
            point(popout.anchor.right() + px(popout.gap), popout.anchor.top())
        };
        let card = card.child(self.popout_card_probe(super::keyboard::Layer::Profile));
        // A user popout opened from the activity popout's header is one of its portals.
        let card = card.when(self.inventory_profile_child(), |card| {
            card.child(self.inventory_child_probe(cx))
        });
        let card = super::keyboard::outside(card, super::keyboard::Layer::Profile, cx);
        Some(
            deferred(
                anchored()
                    .position(at)
                    .snap_to_window_with_margin(px(12.))
                    // `animatorLeft` for a member, `animatorRight` for a message author, both translate
                    // (design/dom/popouts/pt-decorated-member, channel/profile-popout).
                    // A framed card's `margin-block-end` keeps its bottom staple inside the window.
                    .child(div().pb(px(frame_bottom)).child(card.popout(
                        "user-popout",
                        PopKind::Translate,
                        if popout.left {
                            PopSide::Left
                        } else {
                            PopSide::Right
                        },
                    ))),
            )
            .with_priority(1)
            .into_any_element(),
        )
    }

    /// The banner friend button under any probe key, its menu opening to the left of it.
    pub(super) fn profile_friend_button_at(
        &self,
        user: Id,
        probe: &'static str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let relationship = self.stores.relationships.get(&user).copied();
        let glyph = match relationship {
            Some(super::friends::RELATIONSHIP_FRIEND) => "user_check",
            Some(super::friends::RELATIONSHIP_OUTGOING | super::friends::RELATIONSHIP_INCOMING) => {
                "user_clock"
            }
            _ => "user_plus",
        };
        // A blocked person has no friend actions either: the button is drawn disabled.
        // Not in the pinned client: with CancelFriendRequest an outgoing request is cancelled here (`plugin_hooks.rs`).
        let cancel = relationship == Some(super::friends::RELATIONSHIP_OUTGOING)
            && super::plugin_hooks::cancel_friend_request();
        let outgoing = !cancel
            && matches!(
                relationship,
                Some(super::friends::RELATIONSHIP_OUTGOING | super::blocked::RELATIONSHIP_BLOCKED)
            );
        let sidebar = probe.starts_with("dm-profile");
        let palette = self.profile_palette(user, if sidebar { None } else { self.guild }, sidebar);
        let light = palette
            .theme
            .as_ref()
            .is_some_and(super::profile_theme::ProfileTheme::light);
        div()
            .id(probe)
            .relative()
            .child(self.anchor_probe(probe))
            .child(if cancel {
                super::plugin_hooks::cancel_request_round(glyph, palette.themed, light)
            } else {
                super::dm_profile::round_button_themed(glyph, palette.themed, light)
            })
            .when(outgoing, |this| this.opacity(0.5))
            .when(!outgoing, |this| this.cursor_pointer())
            .on_click(cx.listener(move |this, _, _, cx| match relationship {
                Some(super::friends::RELATIONSHIP_OUTGOING) if cancel => {
                    this.set_relationship(user, false, cx)
                }
                None | Some(0) => this.add_friend(user, super::relationship_write::location::profile(probe), cx),
                Some(
                    super::friends::RELATIONSHIP_OUTGOING | super::blocked::RELATIONSHIP_BLOCKED,
                ) => {}
                Some(_) => this.open_profile_menu_at(user, Which::Friend, probe, false, cx),
            }))
            .into_any_element()
    }

    pub(super) fn profile_more_button_at(
        &self,
        user: Id,
        probe: &'static str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let sidebar = probe.starts_with("dm-profile");
        let palette = self.profile_palette(user, if sidebar { None } else { self.guild }, sidebar);
        let light = palette
            .theme
            .as_ref()
            .is_some_and(super::profile_theme::ProfileTheme::light);
        div()
            .id(probe)
            .relative()
            .cursor_pointer()
            .child(self.anchor_probe(probe))
            .child(super::dm_profile::round_button_themed(
                "more_horizontal",
                palette.themed,
                light,
            ))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.open_profile_menu_at(user, Which::Overflow, probe, false, cx)
            }))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn profile_roles_follow_hierarchy_and_put_linked_roles_last() {
        let mut stores = dc_state::Stores::default();
        stores.dispatch("GUILD_CREATE", &json!({
            "id":"100", "name":"fixture", "channels":[],
            "roles":[
                {"id":"100","name":"everyone","position":0},
                {"id":"101","name":"lower","position":1},
                {"id":"102","name":"older","position":5},
                {"id":"103","name":"newer","position":5},
                {"id":"104","name":"linked","position":10,"tags":{"guild_connections":null}}
            ],
            "members":[{"user":{"id":"200","username":"member"},"roles":["104","103","999","101","100","102"]}]
        }));
        assert_eq!(
            ordered_roles(&stores.guilds[0], stores.members.get(100, 200).unwrap()),
            [102, 103, 101, 104]
        );
    }
}

thread_local! {
    /// The bios (by user and text) whose laid-out height went past the clamp, so View Full Bio shows under them.
    static TRUNCATED_BIOS: std::cell::RefCell<std::collections::HashSet<(Id, u64)>> = Default::default();
}

/// `descriptionClamp_BcddaK` clamps the bio to three lines; module 442228 marks it truncated when the clamp left
/// lines out (`scrollHeight - clientHeight > 1`) or its box is over 57.75px (`maxBioHeight_BcddaK` then caps it at
/// 55px).
pub(super) const BIO_CLAMP_LINES: usize = 3;
const BIO_TALL: f32 = 57.75;
const BIO_MAX_HEIGHT: f32 = 55.;

fn bio_key(user: Id, bio: &str) -> (Id, u64) {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    bio.hash(&mut hasher);
    (user, hasher.finish())
}

/// Module `442228` display options: Streamer Mode hide guard, disabled View Full Bio (for editor preview `641318`),
/// and closing the popout on click (`onClose`).
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct ClampedBioOpts {
    pub hide_personal_info: bool,
    pub view_full_bio_disabled: bool,
    pub close_popout: bool,
}

/// `442228.js`: returns `false` when Streamer Mode hides personal info or bio is empty.
pub(super) fn should_show_clamped_bio(hide_personal_info: bool, bio: &str) -> bool {
    !hide_personal_info && !bio.trim().is_empty()
}

/// Module 559506 shows its warning for a failed profile read unless the user is a friend or asked to be one
/// (module 83931 `W`: `FRIEND` or `PENDING_INCOMING`).
pub(super) fn fetch_warning_shown(failed: bool, relationship: Option<u64>) -> bool {
    failed && !matches!(relationship, Some(1) | Some(3))
}

impl Root {
    /// "Unable to load parts of profile" (module 559506): the `warning` inline notice of module 683071
    /// (`container_0v8Ae1`: 12px inside, `--radius-sm` corners, 8px between the 16px icon and `body-sm/normal`
    /// `text-strong`) once the profile read failed (`UserProfileStore` `fetchError`).
    pub(super) fn profile_fetch_warning(&self, user: Id) -> Option<AnyElement> {
        // `fetchError` lasts until a read succeeds: a later answer puts the profile in `fetched`.
        let key = super::profile::profile_key(user);
        let failed = self.fetch_failures.contains_key(&key) && !self.fetched.contains_key(&key);
        if !fetch_warning_shown(failed, self.stores.relationships.get(&user).copied()) {
            return None;
        }
        Some(
            div()
                .p(px(12.))
                .rounded(px(8.))
                .border_1()
                .border_color(color("--inlinenotice-border-warning"))
                .bg(color("--background-feedback-mod-warning"))
                .flex()
                .gap(px(8.))
                .child(
                    div()
                        .flex_none()
                        .h(px(18.))
                        .flex()
                        .items_center()
                        .child(icon("warning_triangle", 16., "--icon-feedback-warning")),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .text_size(px(14.))
                        .line_height(px(18.))
                        .text_color(color("--text-strong"))
                        .child(dc_intl::t("L9wE7H")),
                )
                .into_any_element(),
        )
    }

    /// The bio of module 442228 (the popout, redesigned DM profile, and profile editor preview `641318`): clamped to
    /// three lines, the third ending in "…", and with View Full Bio (`viewFullBio_BcddaK`, 8px above, a `sm` secondary
    /// button in `body-xs/normal`) once it is cut, which opens the full profile.
    pub(super) fn clamped_bio_with_opts(
        &self,
        user: Id,
        bio: &str,
        strong: Hsla,
        palette: &super::dm_profile::Palette,
        opts: ClampedBioOpts,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !should_show_clamped_bio(opts.hide_personal_info, bio) {
            return None;
        }
        let key = bio_key(user, bio);
        let truncated = TRUNCATED_BIOS.with(|set| set.borrow().contains(&key));
        let root = cx.weak_entity();
        let cut = std::rc::Rc::new(std::cell::Cell::new(false));
        let seen = cut.clone();
        let disabled = opts.view_full_bio_disabled;
        let close_popout = opts.close_popout;
        Some(
            div()
                .id(gpui::SharedString::from(format!("clamped-bio-{user}")))
                .aria_label(dc_intl::t("ZzAR2Y"))
                .flex()
                .flex_col()
                .child(
                    div()
                        // `maxBioHeight_BcddaK` once the box was found taller than 57.75px.
                        .when(truncated, |this| this.max_h(px(BIO_MAX_HEIGHT)))
                        .overflow_hidden()
                        .child(self.bio_clamped(bio, strong, BIO_CLAMP_LINES, cut, cx))
                        .on_children_prepainted(move |bounds, _, cx| {
                            let Some(height) =
                                bounds.first().map(|bounds| f32::from(bounds.size.height))
                            else {
                                return;
                            };
                            if (seen.get() || height > BIO_TALL)
                                && TRUNCATED_BIOS.with(|set| set.borrow_mut().insert(key))
                            {
                                let _ = root.update(cx, |_, cx| cx.notify());
                            }
                        }),
                )
                .when(truncated, |this| {
                    let btn = div()
                        .id("view-full-bio")
                        .text_size(px(12.))
                        .line_height(px(16.))
                        .font_weight(FontWeight(400.))
                        .text_color(palette.token("--text-strong"))
                        .child(dc_intl::t("YDiPq8"))
                        .when(disabled, |b| b.opacity(0.5).cursor_not_allowed())
                        .when(!disabled, |b| {
                            b.cursor_pointer()
                                .hover(|style| style.underline())
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    if close_popout {
                                        this.profile = None;
                                    }
                                    this.open_full_profile(user, window, cx);
                                }))
                        });
                    // `viewFullBio_BcddaK`: 8px top margin, inline text button (`123292` `textButton` secondary).
                    this.child(div().mt(px(8.)).flex().child(btn))
                })
                .into_any_element(),
        )
    }

    pub(super) fn clamped_bio(
        &self,
        user: Id,
        bio: &str,
        strong: Hsla,
        palette: &super::dm_profile::Palette,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        self.clamped_bio_with_opts(
            user,
            bio,
            strong,
            palette,
            ClampedBioOpts {
                hide_personal_info: self.streamer_hides_personal(),
                view_full_bio_disabled: false,
                close_popout: false,
            },
            cx,
        )
    }
}

#[cfg(test)]
mod bio_tests {
    use super::*;

    #[test]
    fn the_fetch_warning_skips_friends_and_incoming_requests() {
        assert!(fetch_warning_shown(true, None));
        assert!(fetch_warning_shown(true, Some(4)));
        assert!(!fetch_warning_shown(true, Some(1)));
        assert!(!fetch_warning_shown(true, Some(3)));
        assert!(!fetch_warning_shown(false, None));
    }

    #[test]
    fn clamped_bio_respects_streamer_mode_and_empty_bio() {
        assert!(should_show_clamped_bio(false, "Hello world"));
        assert!(!should_show_clamped_bio(true, "Hello world"));
        assert!(!should_show_clamped_bio(false, "   "));
    }

    #[test]
    fn popout_message_max_height_matches_half_viewport_with_floor() {
        assert_eq!(popout_message_max_height(1080.), 540.);
        assert_eq!(popout_message_max_height(720.), 360.);
        assert_eq!(popout_message_max_height(440.), 220.);
        assert_eq!(popout_message_max_height(300.), 80.);
        assert_eq!(popout_message_max_height(100.), 44.);
    }
}
