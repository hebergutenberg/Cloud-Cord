//! The "In voice" card of a profile popout (`design/dom/voice-user-menu/row-left-click-darker-cozy.json`): the clicked
//! person's voice channel as a `container_M2WrKU` > `overlay_P1YEjQ` card with the avatar tile, the channel, the server,
//! the channel status line and an "Open Voice" button.

use super::{Root, dm_profile::Palette, icon, voice_user_popout::StreamOf};
use dc_state::{ChannelKind, Id};
use gpui::{AnyElement, Context, FontWeight, IntoElement, SharedString, div, img, prelude::*, px};

impl Root {
    /// Prefer the current server, then a voice channel this account can see in another server.
    pub(super) fn profile_voice_card(
        &self,
        user: Id,
        palette: &Palette,
        activity_tab: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (guild_id, channel, streaming) = self
            .guild
            .into_iter()
            .chain(
                self.stores
                    .guilds
                    .iter()
                    .map(|guild| guild.id)
                    .filter(|id| Some(*id) != self.guild),
            )
            .find_map(|guild_id| {
                let state = self
                    .stores
                    .voice_states
                    .get(&guild_id)?
                    .iter()
                    .find(|state| state.user_id == user)?;
                let channel = self
                    .stores
                    .guild(guild_id)?
                    .channels
                    .iter()
                    .find(|channel| channel.id == state.channel_id)?;
                (matches!(channel.kind, ChannelKind::Voice | ChannelKind::Other(13))
                    && self.my_permission(
                        guild_id,
                        Some(channel),
                        dc_state::permissions::VIEW_CHANNEL,
                    ))
                .then_some((guild_id, channel, state.self_stream))
            })?;
        if (activity_tab && !streaming) || self.is_blocked(user) || self.stores.is_ignored(user) {
            return None;
        }
        let guild = self.stores.guild(guild_id)?;
        let target = channel.id;
        let mut members = self.stores.voice_members(guild_id, target);
        members
            .retain(|member| !self.client_side_block_hides_voice_member(member.user_id, guild_id));
        members.sort_by_key(|member| (member.user_id != user, member.user_id));
        let tile_users: Vec<Id> = members.iter().map(|member| member.user_id).collect();
        let max_avatars = if streaming { 2 } else { 4 };
        let shown = if members.len() > max_avatars {
            max_avatars - 1
        } else {
            members.len()
        };
        let avatar_size = px(if streaming { 16. } else { 19. });
        let remaining = members.len() - shown;
        let avatars = members
            .into_iter()
            .take(shown)
            .map(|member| {
                let person = self.voice_user_identity(Some(guild_id), member.user_id);
                let (key, url) = self.guild_avatar_source_in(&person, Some(guild_id));
                let picture = self.images.get(&key).cloned();
                if picture.is_none() {
                    self.want_image(key, url, cx);
                }
                div()
                    .size(avatar_size)
                    .flex_none()
                    .rounded_full()
                    .bg(palette.token("--background-mod-strong"))
                    .children(picture.map(|picture| img(picture).size(avatar_size).rounded_full()))
            })
            .collect::<Vec<_>>();
        let can_connect =
            self.my_permission(guild_id, Some(channel), dc_state::permissions::CONNECT);
        let strong = palette.token("--text-strong");
        let subtle = palette.token("--text-subtle");
        let preview = (streaming && can_connect).then(|| {
            let stream = StreamOf {
                guild: guild_id,
                channel: target,
                owner: user,
            };
            let (action, can_watch, _, _) = self.voice_watch_state(stream, channel);
            let key = super::stream_previews::key_of(guild_id, target, user);
            let root = cx.weak_entity();
            cx.defer(move |cx| {
                let _ = root.update(cx, |root, _| root.stream_preview_want(key));
            });
            let group = SharedString::from(format!("profile-stream-preview-{user}"));
            div()
                .id(group.clone())
                .group(group.clone())
                .relative()
                .flex_none()
                .when(activity_tab, |tile| tile.size(px(96.)))
                .when(!activity_tab, |tile| tile.w_full().aspect_ratio(16. / 9.))
                .rounded(px(6.))
                .overflow_hidden()
                .bg(palette.token("--background-mod-strong"))
                .flex()
                .items_center()
                .justify_center()
                .child(match self.stream_preview_image(guild_id, target, user) {
                    Some(image) => img(image)
                        .size_full()
                        .object_fit(gpui::ObjectFit::Contain)
                        .into_any_element(),
                    None => div()
                        .px(px(6.))
                        .text_size(px(12.))
                        .text_color(palette.text)
                        .child(dc_intl::t("uQZTBV"))
                        .into_any_element(),
                })
                .when(can_watch, |tile| {
                    tile.cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.profile = None;
                            this.status_popout = None;
                            if activity_tab {
                                this.close_full_profile(cx);
                            }
                            this.voice_watch_stream(guild_id, target, user, cx);
                            cx.notify();
                            cx.stop_propagation();
                        }))
                        .child(
                            div()
                                .absolute()
                                .inset_0()
                                .flex()
                                .items_center()
                                .justify_center()
                                .opacity(0.)
                                .group_hover(group.clone(), |style| style.opacity(1.))
                                .child(
                                    div()
                                        .px(px(10.))
                                        .py(px(6.))
                                        .rounded(px(6.))
                                        .bg(super::color("--opacity-black-60"))
                                        .text_color(super::color("--white"))
                                        .text_size(px(12.))
                                        .font_weight(FontWeight(600.))
                                        .child(action),
                                ),
                        )
                })
        });
        if !self.stores.channel_status.has_requested(guild_id) {
            let root = cx.weak_entity();
            cx.defer(move |cx| {
                let _ = root.update(cx, |root, _| root.request_channel_info(guild_id));
            });
        }
        let status = self.stores.channel_status.get_channel_status(guild_id, target);
        let joined = self.in_voice_channel(target);
        let can_set = joined && self.my_permission(
            guild_id, Some(channel), dc_state::permissions::SET_VOICE_CHANNEL_STATUS,
        );
        let stage = channel.kind == ChannelKind::Other(13);
        let names = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .when(streaming, |names| names.gap(px(2.)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .h(px(18.))
                    .line_height(px(18.))
                    .gap(px(4.))
                    .child(icon(
                        if stage {
                            "stage_channel"
                        } else {
                            "channel_type_voice"
                        },
                        12.,
                        "--text-strong",
                    ))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(px(14.))
                            .font_weight(FontWeight(600.))
                            .text_color(strong)
                            .child(channel.name.clone()),
                    ),
            )
            .when(!streaming || activity_tab, |details| {
                details.child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(px(12.))
                        .line_height(px(16.))
                        .text_color(subtle)
                        .child(dc_intl::format(
                            "hq/Qze",
                            &[("guildName", guild.name.clone().into())],
                        )),
                )
            })
            .when(!activity_tab, |details| {
                if let Some(text) = status {
                    let rendered =
                        if let Some(spans) = super::channel_status::emoji_spans(Some(text)) {
                            let pieces = spans
                                .iter()
                                .map(|span| self.piece(span, subtle.into(), 12., 500., 14.))
                                .collect();
                            div().min_w_0().overflow_hidden().h(px(16.)).child(
                                crate::inline::inline(pieces, px(16.))
                                    .truncate()
                                    .direction(crate::inline::Direction::AutoStart),
                            )
                        } else {
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(px(12.))
                                .line_height(px(16.))
                                .text_color(subtle)
                                .child(text.to_owned())
                        };
                    // `details_Bu4Al8`: 4px between the channel and its status line.
                    details.child(rendered.when(!streaming, |line| line.mt(px(4.))))
                } else if !streaming && can_set {
                    details.child(
                        div()
                            .mt(px(4.))
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .h(px(16.))
                            .line_height(px(16.))
                            .text_size(px(12.))
                            .text_color(subtle)
                            .child(dc_intl::t("Mgpxiw"))
                            .child(icon("channel_status_pencil", 12., "--text-subtle")),
                    )
                } else {
                    details
                }
            });
        let participants = if streaming {
            div()
                .flex_none()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_center()
                .gap(px(2.))
                .children(avatars)
                .when(remaining > 0, |tile| {
                    tile.child(
                        div()
                            .size(avatar_size)
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(10.))
                            .text_color(subtle)
                            .child(format!("+{remaining}")),
                    )
                })
                .into_any_element()
        } else {
            self.voice_users_tile(guild_id, &tile_users, palette, cx)
        };
        let join = can_connect.then(|| {
            let hover = palette.token("--control-secondary-background-hover");
            div()
                .id(("profile-voice-join", target))
                .cursor_pointer()
                .h(px(32.))
                .px(px(12.))
                .rounded(px(8.))
                .when(activity_tab, |button| button.self_start())
                // `actions_Bu4Al8`: 4px of margin above the button row outside a modal.
                .when(!activity_tab, |button| button.mt(px(4.)))
                .bg(palette.token("--control-secondary-background-default"))
                .hover(move |style| style.bg(hover))
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(14.))
                .font_weight(FontWeight(500.))
                .text_color(palette.token("--control-secondary-text-default"))
                .child(if activity_tab && !joined {
                    dc_intl::tr("Join")
                } else {
                    voice_button_label(joined, stage)
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.profile = None;
                    if activity_tab {
                        this.close_full_profile(cx);
                    }
                    if joined {
                        this.open_voice_view(guild_id, target, cx);
                    } else {
                        this.request_join_voice(guild_id, target, cx);
                    }
                    cx.notify();
                }))
        });
        let details = if activity_tab {
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(names)
                .child(div().flex().child(participants))
                .children(join)
        } else {
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(if streaming {
                    div()
                        .flex()
                        .gap(px(6.))
                        .items_center()
                        .child(names)
                        .child(participants)
                } else {
                    // `content_Bu4Al8`: the tile, then the details 8px after it.
                    div()
                        .flex()
                        .gap(px(8.))
                        .items_center()
                        .child(participants)
                        .child(names)
                })
                .children(join)
        };
        Some(
            div()
                // `card_Bu4Al8`: 8px of padding, 12px in the full profile.
                .p(px(if activity_tab { 12. } else { 8. }))
                .rounded(px(8.))
                .bg(palette.token("--user-profile-overlay-background"))
                .flex()
                .flex_col()
                .gap(px(8.))
                // `header_Bu4Al8`: the title with its 12px info icon, and the 16px more button.
                .child(
                    div()
                        .h(px(16.))
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(4.))
                                .text_size(px(12.))
                                .line_height(px(16.))
                                .font_weight(FontWeight(500.))
                                .text_color(strong)
                                .child(if streaming {
                                    dc_intl::t("HV97U/")
                                } else {
                                    dc_intl::t("msxteM")
                                })
                                .when(streaming, |row| row.child(super::voice_invite::live_pill()))
                                .when(!streaming, |row| {
                                    row.child(icon("circle_info", 12., "--text-subtle"))
                                }),
                        )
                        .child(icon("more_horizontal", 16., "--text-subtle")),
                )
                .child(
                    div()
                        .flex()
                        .when(!activity_tab, |body| body.flex_col())
                        .gap(px(8.))
                        .children(preview)
                        .child(details),
                )
                .into_any_element(),
        )
    }

    /// Module 287746 `M`: the 60px `container_vg4rr1` tile with up to four of the channel's people at the spots of
    /// `S`; past four the second circle (the fourth from ten on) shows how many more there are (`overflowCount_vg4rr1`).
    fn voice_users_tile(
        &self,
        guild: Id,
        users: &[Id],
        palette: &Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let light = palette
            .theme
            .as_ref()
            .is_some_and(super::profile_theme::ProfileTheme::light);
        let themed = palette.theme.is_some();
        let spots = TILE_SPOTS[users.len().saturating_sub(1).min(TILE_SPOTS.len() - 1)];
        let overflow = users.len() > 4;
        let more = users.len().saturating_sub(3);
        let count_at = if more >= 10 { 3 } else { 1 };
        // `avatar_vg4rr1`: a 2px outline in `--background-surface-highest` (white 24% / 72% on a profile theme), the
        // same colours as `overflowCount_vg4rr1`.
        let ring = palette.token(match (themed, light) {
            (true, true) => "--opacity-white-72",
            (true, false) => "--opacity-white-24",
            _ => "--background-surface-highest",
        });
        let circles =
            spots
                .iter()
                .zip(users)
                .enumerate()
                .map(|(index, (&(top, left, size), &person))| {
                    let circle = div()
                        .absolute()
                        .top(px(top))
                        .left(px(left))
                        .size(px(size))
                        .rounded_full()
                        .shadow(vec![super::shadow_high()]);
                    if overflow && index == count_at {
                        // `overflowCount_vg4rr1` fills with the same colour as the outline.
                        return circle
                            .p(px(1.))
                            .bg(ring)
                            .flex()
                            .items_center()
                            .justify_center()
                            // `footnote/semibold`: 10px in a 12px line.
                            .text_size(px(10.))
                            .line_height(px(12.))
                            .font_weight(FontWeight(600.))
                            .text_color(palette.token("--text-default"))
                            .child(if more > 99 {
                                ">99".to_owned()
                            } else {
                                format!("+{more}")
                            });
                    }
                    let identity = self.voice_user_identity(Some(guild), person);
                    let (key, url) = self.guild_avatar_source_in(&identity, Some(guild));
                    let picture = self.images.get(&key).cloned();
                    if picture.is_none() {
                        self.want_image(key, url, cx);
                    }
                    circle.child(
                        div()
                            .absolute()
                            .top(px(-2.))
                            .left(px(-2.))
                            .size(px(size + 4.))
                            .rounded_full()
                            .bg(ring)
                            .p(px(2.))
                            .children(
                                picture.map(|picture| img(picture).size(px(size)).rounded_full()),
                            ),
                    )
                });
        let (background, before) = match (themed, light) {
            (true, true) => (palette.token("--opacity-white-52"), None),
            (true, false) => (palette.token("--background-mod-strong"), None),
            _ => (
                palette.token("--card-background-default"),
                Some(palette.token("--background-mod-subtle")),
            ),
        };
        div()
            .relative()
            .flex_none()
            .size(px(60.))
            .rounded(px(8.))
            .border_1()
            .border_color(palette.token("--border-subtle"))
            .bg(background)
            .children(before.map(|overlay| {
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .rounded(px(8.))
                    .bg(overlay)
            }))
            .children(circles)
            .into_any_element()
    }
}

/// Module 287746 `S`: where each circle of the voice tile sits (top, left, size), by how many people it shows.
const TILE_SPOTS: [&[(f32, f32, f32)]; 4] = [
    &[(15., 15., 28.)],
    &[(7., 7., 20.), (25., 25., 26.)],
    &[(5., 10., 18.), (15., 31., 22.), (29., 5., 24.)],
    &[
        (5., 5., 22.),
        (7., 33., 18.),
        (33., 7., 18.),
        (31., 31., 22.),
    ],
];

/// The label of module 70963 outside a modal: Open or Join, Voice or Stage (a guild channel here; DMs say Call).
fn voice_button_label(joined: bool, stage: bool) -> &'static str {
    match (joined, stage) {
        (true, false) => dc_intl::t("BXxdl7"),
        (true, true) => dc_intl::t("Acqcot"),
        (false, false) => dc_intl::t("96ANUN"),
        (false, true) => dc_intl::t("7vb2cc"),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_button_opens_the_channel_this_client_is_in_and_joins_another() {
        assert_eq!(super::voice_button_label(true, false), "Open Voice");
        assert_eq!(super::voice_button_label(false, false), "Join Voice");
        assert_eq!(super::voice_button_label(true, true), "Open Stage");
        assert_eq!(super::voice_button_label(false, true), "Join Stage");
    }
}
