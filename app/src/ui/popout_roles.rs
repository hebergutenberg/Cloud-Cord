//! The role list of a profile popout (module 166005 `Ql`, styles module 434367): a chip per role with a remove button,
//! and the add button that opens the Add Role picker (module 465738: a search field over the roles the account may
//! give). Giving or taking a role writes the member's whole role list, `PATCH /guilds/:g/members/:u` (module 727419
//! `updateMemberRoles`). Frames: menus2/self-popout-add-role.

use super::keyboard::Layer;
use super::{Root, color, editor_style, icon, member_actions};
use crate::editor::{Editor, EditorEvent};
use crate::parity::Parity;
use dc_state::{Id, permissions};
use gpui::{
    Anchor, AnyElement, Context, Entity, Focusable, IntoElement, ScrollHandle, Subscription,
    Window, anchored, deferred, div, point, prelude::*, px, rgb,
};
use serde_json::json;

/// The open Add Role picker.
pub(super) struct Picker {
    guild: Id,
    user: Id,
    input: Entity<Editor>,
    scroll: ScrollHandle,
    _events: Subscription,
    _blur: Subscription,
}

/// A role the picker or the list shows.
#[derive(Clone)]
struct Entry {
    id: Id,
    name: String,
    color: u32,
    removable: bool,
}

/// The member's role list after `role` is given (`i.includes(e)||(i=[...i,e])`).
fn with_role(mut roles: Vec<Id>, role: Id) -> Vec<Id> {
    if !roles.contains(&role) {
        roles.push(role);
    }
    roles
}

/// The roles of a member the store holds; `None` for a member it does not know.
fn known_roles(stores: &dc_state::Stores, guild: Id, user: Id) -> Option<Vec<Id>> {
    stores
        .members
        .get(guild, user)
        .map(|member| member.roles.clone())
}

/// The member's role list after `role` is taken (`filter(e=>e!==t.id)`).
fn without_role(roles: Vec<Id>, role: Id) -> Vec<Id> {
    roles.into_iter().filter(|id| *id != role).collect()
}

/// Whether a role's name matches what was typed in the picker.
fn matches_filter(name: &str, typed: &str) -> bool {
    if typed.trim().is_empty() {
        return true;
    }
    // The ordered character match of 91871, used by 465738's customMatchSorter.
    let name = name.to_lowercase();
    let mut remaining = name.chars();
    typed
        .to_lowercase()
        .chars()
        .all(|wanted| remaining.any(|ch| ch == wanted))
}

/// `maxVisibleItems` of the listbox under the field (`X2` of module 873200 passes 5 to module 941030, and 465738
/// sets none): more roles scroll inside it.
const PICKER_VISIBLE_ROWS: usize = 5;
/// `select.OPTION_HEIGHT` of the listbox's rows.
const PICKER_ROW: f32 = 40.;

/// The listbox: `padding: var(--space-4)` around a scroller as high as the visible rows (module 941030's
/// `style.height`).
fn picker_list_height(rows: usize) -> f32 {
    if rows == 0 {
        0.
    } else {
        8. + PICKER_ROW * rows.min(PICKER_VISIBLE_ROWS) as f32
    }
}

/// The picker's window: 9px of padding (8 and its border), the 40px field and the listbox.
fn picker_height(rows: usize) -> f32 {
    9. + 40. + picker_list_height(rows) + 9.
}

/// 265872 / 623646: bottom-centred with 8px spacing, invert when it has more room, ceil the horizontal alignment.
fn picker_position(anchor: [f32; 4], viewport: [f32; 2], height: f32) -> [f32; 2] {
    let [left, top, width, anchor_height] = anchor;
    let x = (left + (width - 268.) / 2.)
        .clamp(12., (viewport[0] - 268. - 12.).max(12.))
        .ceil();
    let below = top + anchor_height + 8.;
    let above = top - 8. - height;
    let below_space = viewport[1] - below - height;
    let y = if below_space < 0. && above > below_space {
        above
    } else {
        below
    };
    [x, y.clamp(0., (viewport[1] - height).max(0.))]
}

impl Root {
    /// The roles of `user` in `guild`, highest first, the way the list orders them, each with whether this account
    /// may take it (`X.wO` and not managed, with Manage Roles; a linked-account role only from oneself).
    fn popout_role_entries(&self, guild: Id, user: Id) -> Vec<Entry> {
        let Some(known) = self.stores.guild(guild) else {
            return Vec::new();
        };
        let Some(member) = self.stores.members.get(guild, user) else {
            return Vec::new();
        };
        let me = self.stores.current_user.as_ref().map(|me| me.id);
        let manage = self.my_permission(guild, None, permissions::MANAGE_ROLES);
        let mut roles: Vec<Id> = member
            .roles
            .iter()
            .copied()
            .filter(|id| *id != guild && known.roles.contains_key(id))
            .collect();
        roles.sort_by_key(|id| {
            let role = known.role_info.get(id).copied().unwrap_or_default();
            (role.guild_connection, std::cmp::Reverse(role.position), *id)
        });
        roles
            .into_iter()
            .map(|id| {
                let info = known.role_info.get(&id).copied().unwrap_or_default();
                let removable = !info.guild_connection
                    && manage
                    && !info.managed
                    && me.is_some_and(|me| {
                        permissions::role_is_higher(known, me, &known.my_roles, id)
                    });
                Entry {
                    id,
                    name: known.roles.get(&id).cloned().unwrap_or_default(),
                    color: info.color,
                    removable,
                }
            })
            .collect()
    }

    /// Whether the account may give roles to `user` here (`canAddRoles`: Manage Roles).
    fn popout_can_add_roles(&self, guild: Id) -> bool {
        self.my_permission(guild, None, permissions::MANAGE_ROLES)
    }

    /// The roles the picker offers (`roleFilter` `A`): not @everyone, not managed, below the account's top role, not
    /// held yet, and matching what was typed; highest first.
    fn picker_entries(stores: &dc_state::Stores, guild: Id, user: Id, typed: &str) -> Vec<Entry> {
        let (Some(known), Some(member), Some(me)) = (
            stores.guild(guild),
            stores.members.get(guild, user),
            stores.current_user.as_ref().map(|me| me.id),
        ) else {
            return Vec::new();
        };
        let mut roles: Vec<(i64, Id)> = known
            .roles
            .keys()
            .copied()
            .filter(|id| *id != guild && !member.roles.contains(id))
            .filter(|id| {
                let info = known.role_info.get(id).copied().unwrap_or_default();
                !info.managed
                    && !info.guild_connection
                    && permissions::role_is_higher(known, me, &known.my_roles, *id)
            })
            .map(|id| (known.role_info.get(&id).map_or(0, |info| info.position), id))
            .collect();
        roles.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        roles
            .into_iter()
            .filter_map(|(_, id)| {
                let name = known.roles.get(&id)?.clone();
                matches_filter(&name, typed).then(|| Entry {
                    id,
                    color: known.role_info.get(&id).map_or(0, |info| info.color),
                    name,
                    removable: false,
                })
            })
            .collect()
    }

    /// The chips and the add button (`roleListContainer_xL50-d`): none for a person without roles when the account
    /// cannot give any.
    pub(super) fn popout_roles(
        &self,
        guild: Id,
        user: Id,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let entries = self.popout_role_entries(guild, user);
        let can_add = self.popout_can_add_roles(guild);
        if entries.is_empty() && !can_add {
            return None;
        }
        let none = entries.is_empty();
        let mut row = div()
            .id("popout-roles")
            .relative()
            .mt(px(2.))
            .min_h(px(24.))
            .flex()
            .flex_wrap()
            .gap(px(4.))
            .child(self.anchor_probe("popout-roles"));
        for entry in entries {
            let tint = if entry.color == 0 {
                color("--primary-300")
            } else {
                rgb(entry.color)
            };
            let role = entry.id;
            let role_name = entry.name.clone();
            row = row.child(
                div()
                    .id(gpui::SharedString::from(format!("popout-role-chip-{role}")))
                    .aria_label(role_name.clone())
                    .h(px(24.))
                    .max_w_full()
                    .border_1()
                    .border_color(color("--border-subtle"))
                    .rounded(px(8.))
                    .flex()
                    .items_center()
                    // Module 166005 `K` / 417454 `b_`: the chip's `dev-context` menu (Copy Role ID `sMsaLg`).
                    .on_mouse_up(
                        gpui::MouseButton::Right,
                        cx.listener(move |this, event: &gpui::MouseUpEvent, _, cx| {
                            if this.open_role_chip_menu(role, event.position, cx) {
                                cx.stop_propagation();
                            }
                        }),
                    )
                    .child(
                        match self
                            .stores
                            .guild(guild)
                            .and_then(|known| known.role_colors_of(entry.id))
                        {
                            // `roleCircle`: the gradient on the circle's own box (module 545442 `R`).
                            Some(colors) => {
                                div().ml(px(6.)).mr(px(4.)).size(px(12.)).flex_none().child(
                                    gpui::img(super::role_gradient::circle(&colors, 12, 1.))
                                        .size(px(12.)),
                                )
                            }
                            None => div()
                                .ml(px(6.))
                                .mr(px(4.))
                                .size(px(12.))
                                .flex_none()
                                .rounded_full()
                                .bg(tint),
                        },
                    )
                    .child(
                        div()
                            .min_w(px(0.))
                            .truncate()
                            .text_size(px(12.))
                            .line_height(px(16.))
                            .text_color(color("--text-default"))
                            .child(entry.name.clone()),
                    )
                    // `.roleIcon_xL50-d`: 12px, 4px after the name.
                    .children(self.stores.guild(guild).and_then(|known| {
                        self.role_icon_art(known, entry.id, 12.)
                            .map(|art| div().flex_none().ml(px(4.)).child(art))
                    }))
                    .when(entry.removable, |chip| {
                        chip.child(
                            div()
                                .id(gpui::SharedString::from(format!(
                                    "popout-role-remove-{role}"
                                )))
                                .aria_label(dc_intl::format(
                                    "QrxwhY",
                                    &[("roleName", dc_intl::Arg::Str(role_name.as_str().into()))],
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
                                    if remove_icon_is_dark(entry.color) {
                                        "--primary-630"
                                    } else {
                                        "--interactive-icon-default"
                                    },
                                ))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.remove_member_role(guild, user, role, cx);
                                })),
                        )
                    })
                    .when(!entry.removable, |chip| chip.child(div().w(px(8.)))),
            );
        }
        if can_add {
            row = row.child(self.profile_role_add_button(guild, user, none, cx));
        }
        Some(row.into_any_element())
    }

    /// `addButton_xL50-d` / `showLabel_xL50-d` of 166005: an empty list shows the label without a chip border.
    pub(super) fn profile_role_add_button(
        &self,
        guild: Id,
        user: Id,
        none: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette = self.profile_palette(user, Some(guild), false);
        let tint = palette.token("--interactive-text-default");
        let hover = palette.token("--interactive-text-hover");
        let focus = self.stop("popout-role-add", cx).tab_index(0).tab_stop(true);
        let ringed = self.keyboard_mode() && self.keys.stops.has_focus(&focus);
        let key_focus = focus.clone();
        div()
            .parity("profile-role-add")
            .id("popout-role-add")
            .aria_label(dc_intl::t("e3Wlyw"))
            .track_focus(&focus)
            .tab_index(0)
            .relative()
            .h(px(24.))
            .min_w(px(24.))
            .rounded(px(8.))
            .when(none, |button| button.pr(px(4.)))
            .flex()
            .items_center()
            .justify_center()
            .gap(px(2.))
            .cursor_pointer()
            .text_size(px(12.))
            .line_height(px(16.))
            .font_weight(gpui::FontWeight(400.))
            .text_color(tint)
            .hover(move |style| style.text_color(hover))
            .child(
                gpui::svg()
                    .path("icons/plus_small.svg")
                    .size(px(18.))
                    .flex_none(),
            )
            .when(none, |button| button.child(dc_intl::t!("e3Wlyw")))
            .child(self.anchor_probe("popout-role-add"))
            .when(ringed, |button| {
                button.child(super::keyboard::hollow_ring(8.))
            })
            .on_key_down(
                cx.listener(move |this, event: &gpui::KeyDownEvent, window, cx| {
                    if key_focus.is_focused(window)
                        && matches!(event.keystroke.key.as_str(), "enter" | "space")
                    {
                        cx.stop_propagation();
                        this.open_role_picker(guild, user, window, cx);
                    }
                }),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.open_role_picker(guild, user, window, cx);
            }))
            .into_any_element()
    }

    /// The add button: the picker opens with its field focused.
    pub(super) fn open_role_picker(
        &mut self,
        guild: Id,
        user: Id,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input = cx.new(|cx| {
            let mut style = editor_style();
            style.line_height = 20.;
            let mut input = Editor::new(style, cx);
            input.set_keeps_text(true);
            input.set_reports_all_edits(true);
            input.set_single_line(true);
            input.set_placeholder(dc_intl::t("XPGZXP").to_owned());
            input
        });
        let events = cx.subscribe(&input, move |this, editor, event: &EditorEvent, cx| {
            if !this
                .role_picker
                .as_ref()
                .is_some_and(|open| open.input.entity_id() == editor.entity_id())
            {
                return;
            }
            match event {
                EditorEvent::Edited => {
                    if let Some(open) = this.role_picker.as_ref() {
                        open.scroll.set_offset(point(px(0.), px(0.)));
                    }
                }
                // Enter takes the first role of the list.
                EditorEvent::Submit(_) => {
                    let typed = editor.read(cx).text().to_owned();
                    if let Some(first) = Self::picker_entries(&this.stores, guild, user, &typed)
                        .into_iter()
                        .next()
                    {
                        this.add_member_role(guild, user, first.id, cx);
                    }
                }
                EditorEvent::Cancel => this.close_layer(Layer::RolePicker, cx),
            }
            cx.notify();
        });
        let focus = input.read(cx).focus_handle(cx);
        let blur = cx.on_blur(&focus, window, |this, _, cx| {
            this.close_layer(Layer::RolePicker, cx);
        });
        self.role_picker = Some(Picker {
            guild,
            user,
            input,
            scroll: ScrollHandle::new(),
            _events: events,
            _blur: blur,
        });
        self.link_popout(Layer::RolePicker);
        window.focus(&focus, cx);
        cx.notify();
    }

    /// A role of the picker chosen: the list goes back with it added, and the picker closes (`onSelect` `y`).
    pub(super) fn add_member_role(
        &mut self,
        guild: Id,
        user: Id,
        role: Id,
        cx: &mut Context<Self>,
    ) {
        self.close_layer(Layer::RolePicker, cx);
        // The request carries the whole list: without the member's known roles it would replace them all.
        if let Some(roles) = self.known_member_roles(guild, user) {
            self.send_member_roles(guild, user, with_role(roles, role));
        }
        cx.notify();
    }

    /// The chip's X: the list goes back without the role (`F` of module 166005).
    pub(super) fn remove_member_role(
        &mut self,
        guild: Id,
        user: Id,
        role: Id,
        cx: &mut Context<Self>,
    ) {
        if let Some(roles) = self.known_member_roles(guild, user) {
            self.send_member_roles(guild, user, without_role(roles, role));
        }
        cx.notify();
    }

    /// The roles the member has now, or `None` when the member is not known (nothing may be written then).
    fn known_member_roles(&self, guild: Id, user: Id) -> Option<Vec<Id>> {
        known_roles(&self.stores, guild, user)
    }

    fn send_member_roles(&mut self, guild: Id, user: Id, roles: Vec<Id>) {
        let list: Vec<String> = roles.iter().map(ToString::to_string).collect();
        let _ = self.requests.send(member_actions::member_patch(
            guild,
            user,
            "roles",
            json!(list),
        ));
    }

    /// The picker over the popout (`container_7in7_8`, 268 wide): the search field and the roles, above the list's
    /// top edge with 8px between.
    pub(super) fn role_picker_layer(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let open = self.role_picker.as_ref()?;
        let (guild, user) = (open.guild, open.user);
        let typed = open.input.read(cx).text().to_owned();
        let entries = Self::picker_entries(&self.stores, guild, user, &typed);
        let bounds = self.tip_anchors.borrow().get("popout-role-add").copied()?;
        let height = picker_height(entries.len());
        let list_height = picker_list_height(entries.len());
        let [left, top] = picker_position(
            [
                bounds.left().into(),
                bounds.top().into(),
                bounds.size.width.into(),
                bounds.size.height.into(),
            ],
            [
                window.viewport_size().width.into(),
                window.viewport_size().height.into(),
            ],
            height,
        );
        let scrollable = entries.len() > PICKER_VISIBLE_ROWS;
        let scroll = open.scroll.clone();
        let rows = entries.into_iter().enumerate().map(|(index, entry)| {
            let role = entry.id;
            div()
                .id(gpui::SharedString::from(format!("role-picker-{role}")))
                .h(px(PICKER_ROW))
                .flex_none()
                .rounded(px(4.))
                .flex()
                .items_center()
                .cursor_pointer()
                .hover(|style| style.bg(color("--interactive-background-hover")))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.add_member_role(guild, user, role, cx);
                }))
                .child(
                    div()
                        .size(px(32.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .pl(px(8.))
                        .child(
                            div()
                                .when(index == 0, |dot| dot.parity("profile-role-picker-dot"))
                                .size(px(12.))
                                .rounded_full()
                                .bg(if entry.color == 0 {
                                    // DEFAULT_ROLE_COLOR (`652215.TpD`) in the picker differs from the profile chip fallback.
                                    rgb(0x99aab5)
                                } else {
                                    rgb(entry.color)
                                }),
                        ),
                )
                .child(
                    div()
                        .ml(px(4.))
                        .min_w_0()
                        .truncate()
                        .text_size(px(16.))
                        .line_height(px(20.))
                        .text_color(color("--text-default"))
                        .child(entry.name),
                )
        });
        let card = div()
            .parity_with_border("profile-role-picker", 1.)
            .id("role-picker")
            .occlude()
            .w(px(268.))
            .h(px(height))
            .p(px(8.))
            .border_1()
            .border_color(color("--border-subtle"))
            .rounded(px(8.))
            .bg(color("--modal-background"))
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(
                // `selectField_vWC4bk` focused: a 40px box with the 2px brand border.
                div()
                    .parity_with_border("profile-role-picker-field", 2.)
                    .h(px(40.))
                    .flex_none()
                    .w_full()
                    .rounded(px(8.))
                    .border_2()
                    .border_color(color("--input-border-active"))
                    .bg(color("--input-background-default"))
                    .px(px(10.))
                    .flex()
                    .items_center()
                    .child(open.input.clone()),
            )
            .child(
                // `listBox_b5PEJH` (`941030`, `E.Ei` `auto_tqapBM`): rows past the fifth scroll inside with an 8px thumb
                // in a 16px gutter; hidden when `entries.len() <= PICKER_VISIBLE_ROWS` (`:not(.scrollable_b5PEJH)`).
                div().flex_none().h(px(list_height)).p(px(4.)).child(
                    div()
                        .relative()
                        .size_full()
                        .child(
                            div()
                                .id("role-picker-list")
                                .size_full()
                                .when(scrollable, |list| {
                                    list.pr(px(super::scrollbar::AUTO.gutter))
                                })
                                .flex()
                                .flex_col()
                                .overflow_y_scroll()
                                .track_scroll(&scroll)
                                .children(rows),
                        )
                        .when(scrollable, |box_| {
                            box_.child(super::scrollbar::auto_vertical(scroll))
                        }),
                ),
            );
        Some(
            deferred(
                anchored()
                    .anchor(Anchor::TopLeft)
                    .position(point(px(left), px(top)))
                    .snap_to_window_with_margin(px(8.))
                    .child(super::keyboard::outside(
                        card,
                        super::keyboard::Layer::RolePicker,
                        cx,
                    )),
            )
            .with_priority(2)
            .into_any_element(),
        )
    }

    /// Module `417454` (`P.A.unassignGuildRoleConnection`): removes a linked role from `@me`.
    #[allow(dead_code)]
    pub(super) fn unassign_linked_role(&mut self, guild: Id, role: Id, cx: &mut Context<Self>) {
        let _ = self.requests.send(crate::net::Request::Rest {
            key: Some(format!("unassign-linked-role:{guild}:{role}")),
            method: reqwest::Method::DELETE,
            route: format!("/users/@me/guilds/{guild}/member/role-connections/{role}"),
            body: None,
        });
        cx.notify();
    }

    /// Module `417454` (`overflowRolesPopout_nie4FD`): `+N` roles overflow popout headed by `PCs0oo`.
    pub(super) fn role_overflow_popout_layer(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let open = self.role_overflow_popout.as_ref()?;
        let left = open
            .anchor
            .left()
            .min((px(self.viewport.0) - px(208.)).max(px(8.)));
        let top = open.anchor.bottom() + px(6.);
        let header = dc_intl::format(
            "PCs0oo",
            &[("numRoles", dc_intl::Arg::Num(open.roles.len() as f64))],
        );
        let mut pills = div().flex().flex_wrap();
        for item in &open.roles {
            let role_id = item.id;
            let tint = if item.color == 0 {
                color("--primary-300")
            } else {
                rgb(item.color)
            };
            let mut border_color: gpui::Rgba = tint;
            border_color.a *= 0.6;
            pills = pills.child(
                div()
                    .id(gpui::SharedString::from(format!(
                        "overflow-role-pill-{role_id}"
                    )))
                    .aria_label(item.name.clone())
                    .h(px(22.))
                    .p(px(4.))
                    .mr(px(4.))
                    .mb(px(4.))
                    .rounded(px(4.))
                    .border_1()
                    .border_color(border_color)
                    .bg(color("--background-mod-normal"))
                    .flex()
                    .items_center()
                    .on_mouse_up(
                        gpui::MouseButton::Right,
                        cx.listener(move |this, event: &gpui::MouseUpEvent, _, cx| {
                            if this.open_role_chip_menu(role_id, event.position, cx) {
                                cx.stop_propagation();
                            }
                        }),
                    )
                    .child(if item.linked {
                        div()
                            .mx(px(4.))
                            .flex_none()
                            .child(icon("discover_flower_check", 14., "--primary-300"))
                            .into_any_element()
                    } else {
                        div()
                            .mx(px(4.))
                            .size(px(12.))
                            .flex_none()
                            .rounded_full()
                            .bg(tint)
                            .into_any_element()
                    })
                    .child(
                        div()
                            .max_w(px(160.))
                            .mr(px(4.))
                            .truncate()
                            .text_size(px(12.))
                            .line_height(px(16.))
                            .font_weight(gpui::FontWeight(500.))
                            .text_color(color("--text-default"))
                            .child(item.name.clone()),
                    ),
            );
        }
        Some(
            deferred(
                div()
                    .id("role-overflow-popout")
                    .aria_label(header.clone())
                    .occlude()
                    .absolute()
                    .left(left)
                    .top(top)
                    .w(px(200.))
                    .p(px(8.))
                    .rounded(px(4.))
                    .border_1()
                    .border_color(color("--border-subtle"))
                    .bg(color("--background-mod-normal"))
                    .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                        this.role_overflow_popout = None;
                        cx.notify();
                    }))
                    .child(
                        div()
                            .mb(px(8.))
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .child(icon("menu_flag", 12., "--primary-400"))
                            .child(
                                div()
                                    .text_size(px(14.))
                                    .line_height(px(18.))
                                    .font_weight(gpui::FontWeight(500.))
                                    .text_color(color("--primary-400"))
                                    .child(header),
                            ),
                    )
                    .child(pills),
            )
            .with_priority(3)
            .into_any_element(),
        )
    }
}

/// Entry inside the `417454` (`overflowRolesPopout_nie4FD`) popout.
#[derive(Clone, Debug)]
pub(super) struct OverflowRoleEntry {
    pub id: Id,
    pub name: String,
    pub color: u32,
    pub linked: bool,
}

/// Open `417454` `+N` overflow roles popout state on `Root`.
#[derive(Clone, Debug)]
pub(super) struct RoleOverflowPopout {
    pub roles: Vec<OverflowRoleEntry>,
    pub anchor: gpui::Bounds<gpui::Pixels>,
}

/// Module `417454` (`m.OK(m.LX(color)) < 0.3`): returns `true` when the role color dot is bright
/// enough that the hover remove `X` icon should use dark `--primary-630` instead of white.
pub(crate) fn remove_icon_is_dark(rgb: u32) -> bool {
    let r = ((rgb >> 16) & 0xff) as f32 / 255.0;
    let g = ((rgb >> 8) & 0xff) as f32 / 255.0;
    let b = (rgb & 0xff) as f32 / 255.0;
    let lum = 0.2126 * r + 0.7152 * g + 0.0722 * b;
    lum >= 0.7
}

/// Module `417454.Ay` (`wrap == false`): computes how many role pills fit on a single row before
/// overflowing into the `34px` `+N` overflow pill.
#[allow(dead_code)]
pub(crate) fn visible_role_count(estimated_widths: &[f32], container_width: f32) -> usize {
    const GAP: f32 = 4.0;
    const OVERFLOW_BTN: f32 = 34.0;
    let total: f32 = estimated_widths.iter().sum::<f32>()
        + GAP * estimated_widths.len().saturating_sub(1) as f32;
    if total <= container_width {
        return estimated_widths.len();
    }
    let budget = (container_width - OVERFLOW_BTN - GAP).max(0.0);
    let mut used = 0.0;
    let mut count = 0;
    for &w in estimated_widths {
        let next = if count == 0 { w } else { used + GAP + w };
        if next > budget {
            break;
        }
        used = next;
        count += 1;
    }
    count
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unknown_member_has_no_list_to_write_back() {
        assert_eq!(known_roles(&dc_state::Stores::default(), 1, 2), None);
    }

    #[test]
    fn giving_a_role_keeps_the_list_and_adds_it_once() {
        assert_eq!(with_role(vec![1, 2], 3), vec![1, 2, 3]);
        assert_eq!(with_role(vec![1, 2], 2), vec![1, 2]);
    }

    #[test]
    fn taking_a_role_leaves_the_others() {
        assert_eq!(without_role(vec![1, 2, 3], 2), vec![1, 3]);
        assert_eq!(without_role(vec![1], 5), vec![1]);
    }

    #[test]
    fn the_picker_filters_by_what_was_typed_ignoring_case() {
        assert!(matches_filter("cloudcord plain", ""));
        assert!(matches_filter("cloudcord plain", "PLA"));
        assert!(matches_filter("cloudcord plain", "gpl"));
        assert!(matches_filter("cloudcord plain", "   "));
        assert!(!matches_filter("cloudcord plain", "plg"));
        // The source's subsequence matcher finds r...e...d in "cloudcord".
        assert!(matches_filter("cloudcord plain", "red"));
        assert!(!matches_filter("cloudcord plain", "plain!"));
    }

    #[test]
    fn the_picker_reads_role_positions_after_gateway_updates() {
        let mut stores = dc_state::Stores::default();
        stores.dispatch("READY", &json!({"user": {"id": "1", "username": "Owner"}}));
        stores.dispatch(
            "GUILD_CREATE",
            &json!({
                "id": "100", "name": "Roles", "owner_id": "1",
                "channels": [],
                "roles": [
                    {"id": "100", "name": "@everyone", "position": 0, "permissions": "0"},
                    {"id": "10", "name": "Bots", "position": 2, "permissions": "0"},
                    {"id": "11", "name": "Founder", "position": 1, "permissions": "8"},
                    {"id": "12", "name": "Tester", "position": 2, "permissions": "0"}
                ],
                "members": [{"user": {"id": "2", "username": "Member"}, "roles": []}]
            }),
        );
        let ordered = |stores: &dc_state::Stores| {
            Root::picker_entries(stores, 100, 2, "")
                .into_iter()
                .map(|role| role.id)
                .collect::<Vec<_>>()
        };
        assert_eq!(ordered(&stores), [10, 12, 11]);
        stores.dispatch(
            "GUILD_ROLE_UPDATE",
            &json!({
                "guild_id": "100",
                "role": {"id": "11", "name": "Founder", "position": 3, "permissions": "8"}
            }),
        );
        assert_eq!(ordered(&stores), [11, 10, 12]);
    }

    #[test]
    fn the_picker_is_106_high_with_one_role_as_in_the_frame() {
        assert_eq!(picker_height(1), 106.);
        assert_eq!(picker_height(0), 58.);
        // Five rows show (module 941030 `maxVisibleItems` 5); eight roles scroll inside the same height.
        assert_eq!(picker_list_height(5), 208.);
        assert_eq!(picker_list_height(8), picker_list_height(5));
        assert_eq!(picker_height(8), 9. + 40. + 208. + 9.);
    }

    #[test]
    fn role_picker_centres_on_the_add_button_and_flips_at_the_window_edge() {
        assert_eq!(
            picker_position([722., 606., 66.9375, 24.], [1280., 720.], 146.),
            [622., 452.]
        );
        assert_eq!(
            picker_position([722., 100., 66.9375, 24.], [1280., 720.], 146.),
            [622., 132.]
        );
        assert_eq!(
            picker_position([0., 100., 24., 24.], [1280., 720.], 146.),
            [12., 132.]
        );
        assert_eq!(
            picker_position([1240., 100., 24., 24.], [1280., 720.], 146.),
            [1000., 132.]
        );
    }

    #[test]
    fn member_roles_list_overflow_contrast_and_intl_match_module_417454() {
        assert_eq!(visible_role_count(&[40., 50., 60.], 200.), 3);
        assert_eq!(visible_role_count(&[60., 60., 60., 60.], 180.), 2);
        assert!(remove_icon_is_dark(0xffffff));
        assert!(!remove_icon_is_dark(0x1e1f22));
        assert_eq!(
            dc_intl::format("PCs0oo", &[("numRoles", 0.0.into())]),
            "No Roles"
        );
        assert_eq!(
            dc_intl::format("PCs0oo", &[("numRoles", 1.0.into())]),
            "Role"
        );
        assert_eq!(
            dc_intl::format("PCs0oo", &[("numRoles", 3.0.into())]),
            "Roles"
        );
        assert!(dc_intl::format("QrxwhY", &[("roleName", "Admin".into())]).contains("Admin"));
        assert!(!dc_intl::t("sMsaLg").is_empty());
        assert!(!dc_intl::t("e3Wlyw").is_empty());
        assert!(!dc_intl::t("fEptJP").is_empty());
    }
}
