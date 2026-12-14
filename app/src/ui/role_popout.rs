//! The popout a role mention opens: module 593284 (`O` for the popout, `P` for a row), the header of module 282006, the
//! styles `rolePopout_ku1OHH`, `roleHeader_ku1OHH` and `roleScroller_ku1OHH` of stylesheet 44141 (240px wide, a 1px
//! `--border-subtle` border, 8px radius, `--shadow-high`, `max-height: calc(100vh - 20px)`; a 40px header with 12px above
//! and 16px / 8px beside it; the scroller 4px below the header and 8px above the bottom edge).
//!
//! The members are the guild member store's, filtered by the role (everyone for `@everyone`) and sorted by nick or
//! name. Opening preloads (module 545868): `GET /guilds/{id}/roles/{role}/member-ids`, whose ids are then asked of the
//! gateway (`requestMembersById`), and `GET /guilds/{id}/roles/member-counts` for the number in the header.

use super::motion::{PopKind, PopSide, Popout};
use super::sticker_popout::text;
use super::{Root, avatar_source, color};
use crate::net::Request;
use dc_state::members::Member;
use dc_state::{Id, User};
use gpui::{
    AnyElement, Bounds, Context, FontWeight, IntoElement, Pixels, SharedString, anchored, deferred,
    div, point, prelude::*, px,
};

/// `GUILD_ROLE_MEMBER_IDS` answers.
pub(super) const IDS_PREFIX: &str = "rolepop-ids:";
/// `GUILD_ROLE_MEMBER_COUNTS` answers.
pub(super) const COUNTS_PREFIX: &str = "rolepop-counts:";
/// `rolePopout`'s width.
const WIDTH: f32 = 240.;
/// The gap `Popout` leaves between the target and the popout.
const GAP: f32 = 8.;
/// `max-height: calc(100vh - 20px)`.
const VIEWPORT_MARGIN: f32 = 20.;
/// The rows of the member list (`member_Iy0c7A` inner height 40px plus its 1px above and below).
const ROW: f32 = 42.;

pub(super) struct RolePopout {
    guild: Id,
    /// The role; the guild's own id for `@everyone`.
    role: Id,
    anchor: Bounds<Pixels>,
    scroll: gpui::ScrollHandle,
}

/// `n === x ? all : members.filter(m => m.roles.includes(n))` sorted by `nick ?? name` (lodash `sortBy` compares
/// strings by code unit).
pub(super) fn with_role(members: &[Member], guild: Id, role: Id) -> Vec<&Member> {
    let mut list: Vec<&Member> = members
        .iter()
        .filter(|member| role == guild || member.roles.contains(&role))
        .collect();
    list.sort_by(|a, b| sort_name(a).cmp(sort_name(b)));
    list
}

fn sort_name(member: &Member) -> &str {
    member
        .nick
        .as_deref()
        .unwrap_or_else(|| member.user.display_name())
}

/// `Intl.NumberFormat(locale).format(count)` for English: thousands grouped by commas.
pub(super) fn group_digits(count: u64) -> String {
    let digits = count.to_string();
    let mut out = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

/// The header's second span: `\u{a0}\u{2014} {count}` (module 282006), nothing without a count.
pub(super) fn count_label(count: Option<u64>) -> Option<String> {
    count.map(|count| format!("\u{a0}\u{2014} {}", group_digits(count)))
}

/// The line under the rows when the role has more members than the store knows (`9oMmZC`: "+{count} more").
pub(super) fn more_label(count: Option<u64>, listed: usize) -> Option<String> {
    let count = count?;
    (count > listed as u64).then(|| format!("+{} more", count - listed as u64))
}

/// `--shadow-high`, as the profile popout paints it.
fn shadow_high() -> Vec<gpui::BoxShadow> {
    vec![
        gpui::BoxShadow {
            color: gpui::hsla(0., 0., 1., 0.08),
            offset: point(px(0.), px(0.)),
            blur_radius: px(0.),
            spread_radius: px(1.),
            inset: false,
        },
        gpui::BoxShadow {
            color: gpui::hsla(0., 0., 0., 0.24),
            offset: point(px(0.), px(12.)),
            blur_radius: px(24.),
            spread_radius: px(0.),
            inset: false,
        },
    ]
}

impl Root {
    /// A role mention (or `@everyone`) was clicked: the popout opens beside it and the preloads go out.
    pub(super) fn open_role_popout(
        &mut self,
        role: Option<Id>,
        anchor: Bounds<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let Some(guild) = self.current_guild().map(|guild| guild.id) else {
            return;
        };
        self.open_role_popout_in(guild, role, anchor, cx);
    }

    pub(super) fn open_role_popout_in(
        &mut self,
        guild: Id,
        role: Option<Id>,
        anchor: Bounds<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let role = role.unwrap_or(guild);
        // `null == p`: a role the source guild no longer has draws nothing.
        let Some(server) = self.stores.guild(guild) else {
            return;
        };
        if role != guild && !server.roles.contains_key(&role) {
            return;
        }
        self.tip = None;
        self.tip_pending = None;
        if role != guild {
            let ids = format!("{IDS_PREFIX}{guild}:{role}");
            if self.requested.insert(ids.clone()) {
                let _ = self.requests.send(Request::Fetch {
                    key: ids,
                    route: format!("/guilds/{guild}/roles/{role}/member-ids"),
                });
            }
            let counts = format!("{COUNTS_PREFIX}{guild}");
            if self.requested.insert(counts.clone()) {
                let _ = self.requests.send(Request::Fetch {
                    key: counts,
                    route: format!("/guilds/{guild}/roles/member-counts"),
                });
            }
        }
        self.role_popout = Some(RolePopout {
            guild,
            role,
            anchor,
            scroll: gpui::ScrollHandle::new(),
        });
        self.link_popout(super::keyboard::Layer::RolePopout);
        self.request_role_popout_images();
        cx.notify();
    }

    pub(super) fn close_role_popout(&mut self, cx: &mut Context<Self>) {
        if self.role_popout.take().is_some() {
            // The profile opened from one of its rows goes with it.
            self.drop_popout_links(super::keyboard::Layer::RolePopout);
            cx.notify();
        }
    }

    /// The mention the open list was opened from.
    pub(super) fn role_popout_anchor(&self) -> Option<Bounds<Pixels>> {
        self.role_popout.as_ref().map(|open| open.anchor)
    }

    /// The member ids arrived: the ones the store lacks are asked of the gateway, as `requestMembersById` does.
    pub(super) fn role_popout_fetched(
        &mut self,
        key: &str,
        body: serde_json::Value,
        cx: &mut Context<Self>,
    ) {
        if let Some(rest) = key.strip_prefix(IDS_PREFIX)
            && let Some((guild, _)) = rest.split_once(':')
            && let Ok(guild) = guild.parse::<Id>()
        {
            let wanted: Vec<Id> = body
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|id| id.as_str().and_then(|id| id.parse().ok()))
                .filter(|id| self.stores.members.get(guild, *id).is_none())
                .collect();
            if !wanted.is_empty() {
                let _ = self.requests.send(Request::GuildMembers {
                    guilds: vec![guild],
                    query: String::new(),
                    limit: 0,
                    user_ids: wanted,
                });
            }
        }
        self.fetched.insert(key.to_owned(), body);
        cx.notify();
    }

    fn role_member_count(&self, guild: Id, role: Id) -> Option<u64> {
        if role == guild {
            return None;
        }
        self.fetched
            .get(&format!("{COUNTS_PREFIX}{guild}"))?
            .get(role.to_string())?
            .as_u64()
    }

    fn role_row(&self, member: &Member, guild: Id, cx: &mut Context<Self>) -> AnyElement {
        let user: &User = &member.user;
        let status = self
            .stores
            .presence
            .get(user.id, Some(guild))
            .map_or("offline", |presence| presence.status.as_str());
        let name = member
            .nick
            .clone()
            .unwrap_or_else(|| user.display_name().to_owned());
        let tint = self
            .stores
            .guild(guild)
            .and_then(|guild| guild.role_color(&member.roles))
            .map_or_else(|| color("--channels-default"), gpui::rgb);
        // `selected: isShown` (module 593284 `P`): the row whose profile is open keeps
        // `--interactive-background-selected` (`.selected_J1Adu_ .childContainer_J1Adu_`, stylesheet of module 996205).
        let selected = self
            .profile
            .as_ref()
            .is_some_and(|popout| popout.user == user.id)
            && self.popout_parent(super::keyboard::Layer::Profile)
                == Some(super::keyboard::Layer::RolePopout);
        let item = div()
            .h(px(ROW - 2.))
            .when(selected, |row| {
                row.bg(color("--interactive-background-selected"))
            })
            .w(px(WIDTH - 2. - 16.))
            .pl(px(8.))
            .pr(px(8.))
            .rounded(px(8.))
            .flex()
            .items_center()
            // `clickable_J1Adu_` (and its hover) only while not selected.
            .when(!selected, |row| {
                row.hover(|style| style.bg(color("--interactive-background-hover")))
            })
            .child(self.member_avatar(user, status, false, false, cx))
            .child(
                div()
                    .ml(px(12.))
                    .min_w(px(0.))
                    .flex_1()
                    .truncate()
                    .font_weight(FontWeight(500.))
                    .line_height(px(20.))
                    .text_color(tint)
                    .child(SharedString::from(name)),
            );
        div()
            .flex_none()
            .h(px(ROW))
            .pt(px(1.))
            .ml(px(8.))
            .child(self.profile_trigger(format!("rolepop-{}", user.id), user.id, item, cx))
            .into_any_element()
    }

    /// Avatars of the members the popout lists.
    pub(super) fn request_role_popout_images(&mut self) {
        let Some(open) = self.role_popout.as_ref() else {
            return;
        };
        let wanted: Vec<User> =
            with_role(self.stores.members.of(open.guild), open.guild, open.role)
                .into_iter()
                .map(|member| member.user.clone())
                .collect();
        for user in wanted {
            let (key, url) = avatar_source(&user);
            self.request_image(key, url);
        }
    }

    pub(super) fn role_popout_layer(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let open = self.role_popout.as_ref()?;
        let guild = self.stores.guild(open.guild)?;
        let title = if open.role == open.guild {
            "@everyone".to_owned()
        } else {
            guild.roles.get(&open.role)?.clone()
        };
        let members = with_role(self.stores.members.of(open.guild), open.guild, open.role);
        let count = self.role_member_count(open.guild, open.role);
        let rows: Vec<AnyElement> = members
            .iter()
            .map(|member| self.role_row(member, open.guild, cx))
            .collect();
        let more = more_label(count, rows.len());
        let header = div()
            .flex_none()
            .h(px(40.))
            .pt(px(12.))
            .pl(px(16.))
            .pr(px(8.))
            .flex()
            .text_size(px(14.))
            .line_height(px(18.))
            .font_weight(FontWeight(500.))
            .text_color(color("--channels-default"))
            .child(
                div()
                    .min_w(px(0.))
                    .overflow_hidden()
                    .text_ellipsis()
                    .whitespace_nowrap()
                    .child(SharedString::from(title)),
            )
            .children(
                count_label(count).map(|label| div().flex_none().child(SharedString::from(label))),
            );
        let limit = (self.viewport.1 - VIEWPORT_MARGIN).max(80.);
        let popout = div()
            .id("role-popout")
            .w(px(WIDTH))
            .max_h(px(limit))
            .flex()
            .flex_col()
            .rounded(px(8.))
            .border_1()
            .border_color(color("--border-subtle"))
            .bg(color("--background-surface-higher"))
            .shadow(shadow_high())
            .occlude()
            .child(
                div()
                    .relative()
                    .min_h(px(0.))
                    .mb(px(8.))
                    .mt(px(4.))
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .id("role-popout-scroller")
                            // `display: flex` on `rolePopout` lets the scroller take the card's height, capped by its
                            // `max-height`, and scroll the rest.
                            .min_h(px(0.))
                            .flex()
                            .flex_col()
                            .overflow_y_scroll()
                            .track_scroll(&open.scroll)
                            .child(header)
                            .children(rows)
                            .children(more.map(|label| {
                                // `N.A` with `className: roleHeader`: the same 40px line as the header.
                                text(14., 18., 500., "--channels-default")
                                    .flex_none()
                                    .h(px(40.))
                                    .pl(px(16.))
                                    .pr(px(8.))
                                    .pt(px(12.))
                                    .child(SharedString::from(label))
                            })),
                    )
                    // `roleScroller_ku1OHH` (module 593284 `c.Ip`, `thin_tqapBM`).
                    .child(super::scrollbar::thin_vertical(open.scroll.clone())),
            );
        // `position: "right"` (module 593284 `A` through `Popout`, module 265872: `align: "top"`, `spacing: 8`,
        // `autoInvert`, `nudgeAlignIntoViewport`): beside the mention with its top at the mention's top, or on the
        // left when the right has no room and the left has more (`calculateState`, module 623646). The default
        // `TRANSLATE` animation slides it in from the side it opened on.
        let left = opens_left(
            f32::from(open.anchor.left()),
            f32::from(open.anchor.right()),
            WIDTH,
            self.viewport.0,
        );
        let (corner, at, side) = if left {
            (
                gpui::Anchor::TopRight,
                point(open.anchor.left() - px(GAP), open.anchor.top()),
                PopSide::Left,
            )
        } else {
            (
                gpui::Anchor::TopLeft,
                point(open.anchor.right() + px(GAP), open.anchor.top()),
                PopSide::Right,
            )
        };
        Some(
            deferred(
                anchored()
                    .anchor(corner)
                    .position(at)
                    .snap_to_window_with_margin(px(8.))
                    .child(super::keyboard::outside(
                        div()
                            .id("role-popout-card")
                            .debug_selector(|| "role-popout-card".to_owned())
                            .occlude()
                            .popout("role-popout", PopKind::Translate, side)
                            .child(popout)
                            .child(self.popout_card_probe(super::keyboard::Layer::RolePopout)),
                        super::keyboard::Layer::RolePopout,
                        cx,
                    )),
            )
            .with_priority(4)
            .into_any_element(),
        )
    }
}

/// Whether a popout asked for on the right of its target opens on the left instead (`autoInvert`, `calculateState`
/// in module 623646): the room left on the right is `viewport - (right + GAP + width)`, on the left
/// `left - GAP - width`; it inverts when the right is short and the left has more.
fn opens_left(left: f32, right: f32, width: f32, viewport: f32) -> bool {
    let room_right = viewport - (right + GAP + width);
    let room_left = left - GAP - width;
    room_right < 0. && room_left > room_right
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_popout_opens_right_of_the_mention_unless_it_does_not_fit() {
        assert!(!opens_left(480., 560., 240., 1280.));
        // 1280 - (1100 + 8 + 240) < 0 and there is more room on the left.
        assert!(opens_left(1040., 1100., 240., 1280.));
        // Neither fits: it stays where the room is larger.
        assert!(!opens_left(100., 300., 240., 400.));
    }

    fn member(id: Id, name: &str, nick: Option<&str>, roles: &[Id]) -> Member {
        Member {
            user: User {
                id,
                username: name.to_owned(),
                ..User::default()
            },
            nick: nick.map(str::to_owned),
            avatar: None,
            avatar_decoration: None,
            roles: roles.to_vec(),
            joined_at: None,
            pending: false,
            display_name_styles: None,
            timeout_until: None,
            unusual_dm_activity_until: None,
            flags: 0,
            premium_since: None,
        }
    }

    #[test]
    fn only_members_with_the_role_are_listed_sorted_by_nick_then_name() {
        let members = vec![
            member(1, "zed", None, &[10]),
            member(2, "ann", Some("Zoe"), &[10]),
            member(3, "bob", None, &[11]),
            member(4, "cy", None, &[10, 11]),
        ];
        let listed: Vec<Id> = with_role(&members, 99, 10)
            .iter()
            .map(|m| m.user.id)
            .collect();
        // Code-unit order: the nick `Zoe` (capital Z) sorts before `cy` and `zed`.
        assert_eq!(listed, vec![2, 4, 1]);
    }

    #[test]
    fn everyone_lists_every_member() {
        let members = vec![member(1, "a", None, &[]), member(2, "b", None, &[5])];
        assert_eq!(with_role(&members, 99, 99).len(), 2);
    }

    #[test]
    fn the_header_count_is_grouped_and_follows_a_non_breaking_dash() {
        assert_eq!(
            count_label(Some(1234)).as_deref(),
            Some("\u{a0}\u{2014} 1,234")
        );
        assert_eq!(count_label(Some(7)).as_deref(), Some("\u{a0}\u{2014} 7"));
        assert_eq!(count_label(None), None);
        assert_eq!(group_digits(1_000_000), "1,000,000");
    }

    #[test]
    fn the_more_line_counts_the_members_the_store_does_not_know() {
        assert_eq!(more_label(Some(12), 5).as_deref(), Some("+7 more"));
        assert_eq!(more_label(Some(5), 5), None);
        assert_eq!(more_label(None, 5), None);
    }
}
