//! Home: the DM sidebar, the friends panel and direct messages. Geometry is from `design/dom/home/friends-darker-cozy.json`.

use super::tooltip::{Body, Side, Tip};
use super::{Root, color, icon, motion};
use crate::parity::Parity;
use dc_state::{Id, PrivateChannel};
use gpui::{
    AnyElement, Context, FontWeight, IntoElement, SharedString, div, img, prelude::*, px, svg,
};

/// The in-app icon on the Home button: `nd` of module 396655 draws it 48px wide (`SIZE_48`) in the 40px
/// `childWrapper_JJ-hgR`, centred, so the tile's rounded mask shows its middle 40 of 48.
#[derive(Clone, Hash, PartialEq, Eq)]
struct RailIconSource(std::sync::Arc<gpui::Image>);

struct RailIcon;

/// The part of a `width` x `height` picture drawn 48px wide that a centred 40px tile shows: (x, y, width, height).
fn rail_icon_crop(width: u32, height: u32) -> (u32, u32, u32, u32) {
    let keep = |side: u32| ((u64::from(side) * 40 + 24) / 48).max(1) as u32;
    let (kept_width, kept_height) = (keep(width), keep(height));
    (
        (width - kept_width) / 2,
        (height - kept_height) / 2,
        kept_width,
        kept_height,
    )
}

impl gpui::Asset for RailIcon {
    type Source = RailIconSource;
    type Output = Option<std::sync::Arc<gpui::RenderImage>>;

    fn load(
        source: Self::Source,
        cx: &mut gpui::App,
    ) -> impl std::future::Future<Output = Self::Output> + Send + 'static {
        let renderer = cx.svg_renderer();
        async move {
            let decoded = source.0.to_image_data(renderer).ok()?;
            let size = decoded.size(0);
            let (width, height) = (u32::from(size.width), u32::from(size.height));
            if width == 0 || height == 0 {
                return None;
            }
            let pixels = image::RgbaImage::from_raw(width, height, decoded.as_bytes(0)?.to_vec())?;
            let (x, y, width, height) = rail_icon_crop(width, height);
            let cropped = image::imageops::crop_imm(&pixels, x, y, width, height).to_image();
            Some(std::sync::Arc::new(gpui::RenderImage::new(vec![
                image::Frame::new(cropped),
            ])))
        }
    }
}

thread_local! {
    static HOME_SIDEBAR_SCROLL: gpui::ScrollHandle = gpui::ScrollHandle::new();
    /// The conversations whose rows end the home sidebar's list, in the order they were last drawn.
    static HOME_DM_ROWS: std::cell::RefCell<Vec<Id>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// The scroll handle of the home sidebar's list, shared with the code that asks which DM rows are in view.
pub(super) fn home_sidebar_scroll() -> gpui::ScrollHandle {
    HOME_SIDEBAR_SCROLL.with(Clone::clone)
}

/// The rows of the DM list in `ids` that are far from view, each with the height it took when last laid out.
///
/// A row is far when both its own last place and the last place of the slot it now takes lie more than a viewport
/// above or below the visible part of the list. Such rows are drawn as empty boxes of the same height, so the list
/// keeps its height and scroll position while a long list builds only the rows near the view.
fn far_dm_rows(ids: &[Id]) -> std::collections::HashMap<Id, gpui::Pixels> {
    let previous = HOME_DM_ROWS.with(|rows| rows.replace(ids.to_vec()));
    let scroll = home_sidebar_scroll();
    let viewport = scroll.bounds();
    let count = scroll.children_count();
    // The rows are the children before the list's bottom padding.
    if previous.is_empty() || count < previous.len() + 1 || viewport.size.height <= px(1.) {
        return std::collections::HashMap::new();
    }
    let start = count - 1 - previous.len();
    let slots: Vec<gpui::Bounds<gpui::Pixels>> = (0..previous.len())
        .filter_map(|index| scroll.bounds_for_item(start + index))
        .collect();
    if slots.len() != previous.len() {
        return std::collections::HashMap::new();
    }
    far_rows(
        &previous,
        &slots,
        ids,
        viewport.top() - scroll.offset().y,
        viewport.size.height,
    )
}

/// [`far_dm_rows`] once the last layout is known: `previous` rows were laid out at `slots` (unscrolled), and the
/// visible part of the list starts at `top` and is `height` tall.
fn far_rows(
    previous: &[Id],
    slots: &[gpui::Bounds<gpui::Pixels>],
    ids: &[Id],
    top: gpui::Pixels,
    height: gpui::Pixels,
) -> std::collections::HashMap<Id, gpui::Pixels> {
    let near = |bounds: &gpui::Bounds<gpui::Pixels>| {
        bounds.bottom() >= top - height && bounds.top() <= top + height + height
    };
    let last: std::collections::HashMap<Id, &gpui::Bounds<gpui::Pixels>> =
        previous.iter().copied().zip(slots).collect();
    let mut far = std::collections::HashMap::new();
    for (index, id) in ids.iter().enumerate() {
        let Some(own) = last.get(id) else {
            continue;
        };
        let slot_near = slots.get(index).is_none_or(near);
        if !slot_near && !near(own) {
            far.insert(*id, own.size.height);
        }
    }
    far
}

/// An empty stand-in for a DM row far from view. Should it come into view before the list is drawn again (a jump
/// that moves the list without drawing it), it asks for the list to be drawn again at once.
fn far_dm_row(height: gpui::Pixels) -> AnyElement {
    gpui::canvas(
        move |bounds, window, _| {
            let viewport = home_sidebar_scroll().bounds();
            if bounds.bottom() > viewport.top() && bounds.top() < viewport.bottom() {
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

impl Root {
    pub(super) fn select_home(&mut self, channel: Option<Id>) {
        let same_channel = channel == self.channel;
        let timed = crate::latency::enabled()
            && channel.is_some_and(|channel| channel != 0)
            && (!same_channel || self.guild.is_some());
        if timed && let Some(channel) = channel {
            crate::latency::nav_begin(channel, true);
        }
        self.gift_menu_open = false;
        self.better_backreading_save_current();
        // `CHANNEL_SELECT` of module 578818: opening the system DM clears the urgent message flag.
        self.urgent_message_channel_selected(channel);
        self.keep_current_channel_record_home(channel);
        self.recent_dm_record(channel);
        let from = self.route();
        self.history.visit(
            from,
            super::history::Route {
                guild: None,
                channel,
                favorites: false,
                nitro: false,
                guild_guide: false,
                channel_browser: false,
                discover: None,
                quests: false,
                shop: false,
                message_requests: false,
                library: false,
            },
        );
        let was_elsewhere = self.guild.is_some()
            || self.shop_active()
            || self.discover_active()
            || self.quests_active()
            || self.nitro_open;
        self.favorites_view = false;
        self.discover.open = false;
        self.shop.open = false;
        self.quests.open = false;
        self.message_requests.open = false;
        self.library.open = false;
        self.nitro_open = false;
        self.guild_guide_open = false;
        self.channel_browser_open = false;
        let channel_changed = channel != self.channel;
        if channel_changed {
            super::motion::arrival::clear();
            super::motion::reactions::clear();
            self.picker = None;
            self.plus_menu = false;
        }
        self.guild = None;
        self.channel = channel;
        let cached = timed && self.open_channel_has_messages();
        if channel_changed || was_elsewhere {
            self.trim_offscreen_encoded_on_route_change();
        }
        if channel.is_some() {
            self.keys.pending_composer_focus = true;
        }
        if !same_channel {
            self.pins_loading_more = false;
        }
        // A message menu and the delete question act on the channel that was open when they were asked.
        self.clear_transient_hovers();
        self.menu = None;
        self.submenu = None;
        self.confirm_delete = None;
        self.selection.borrow_mut().clear_all();
        self.note_activity();
        self.unread_from = None;
        self.clear_navigation_overlays();
        if let Some(channel) = channel {
            self.remember_channel(channel);
        }
        if let Some(channel) = channel {
            // `CHANNEL_SELECT` of module 528607: "Leave group?" for a group with blocked or ignored people.
            self.warn_group_blocked(channel);
            self.open_channel_messages_reselecting(channel, same_channel);
            // `CHANNEL_SELECT` asks the gateway for the channel's call (module 470710 `A`).
            let private = self
                .stores
                .private_channels
                .iter()
                .any(|dm| dm.id == channel);
            self.stores.calls.connect_channel(channel, private, false);
            self.calls_after_dispatch_effects();
        }
        // The DM welcome shows mutual servers from the other person's profile.
        let recipient = self
            .current_dm()
            .and_then(|dm| self.stores.dm_recipient(dm))
            .map(|user| (user.id, user.bot));
        // A bot's DM reads the authorized apps for its Mute and Deauthorize buttons (module 891522 `s9`).
        if recipient.is_some_and(|(_, bot)| bot) {
            self.request_authorized_apps();
        }
        if let Some((user, _)) = recipient {
            // 917445 `E`: not again while it is in and fresh.
            let route = self.dm_profile_route(user);
            self.fetch_user_profile(user, route);
            self.prefetch_known_wishlist(user);
        }
        self.stop_lurking_elsewhere();
        self.rebuild_rows();
        self.request_images();
        if timed {
            crate::latency::nav_routed(cached);
        }
    }

    /// Opens a Home page by the same paths its own rows and links take.
    pub(super) fn open_home_page(
        &mut self,
        page: super::last_channel::HomePage,
        cx: &mut Context<Self>,
    ) {
        use super::last_channel::HomePage;
        match page {
            HomePage::Friends => self.select_home(None),
            HomePage::Dm(channel) => self.select_home(Some(channel)),
            HomePage::Nitro => self.open_nitro(cx),
            HomePage::Shop => self.open_shop(cx),
            HomePage::Quests => self.open_quests(cx),
            HomePage::MessageRequests => self.open_message_requests(cx),
            HomePage::Library => self.open_library(self.library.tab, cx),
        }
    }

    /// The Direct Messages button and the server step past the list's end: `AppViewStore.getHomeLink()` (module
    /// 619921), the Home page last shown, or Friends when that was a DM that has since been closed.
    pub(super) fn open_last_home(&mut self, cx: &mut Context<Self>) {
        let page = super::last_channel::home_target(|channel| {
            self.stores
                .private_channels
                .iter()
                .any(|dm| dm.id == channel)
        });
        self.open_home_page(page, cx);
        self.request_images();
        cx.notify();
    }

    /// Every frame: the Home page on screen becomes the home link, however it was reached.
    pub(super) fn home_link_frame(&self) {
        super::last_channel::record_route(&self.route());
    }

    pub(super) fn home_tile(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let selected = self.guild.is_none()
            && !self.discover.open
            && !self.in_favorites()
            && !self.questify_disguises_home_button();
        let requests = self.home_badge_count();
        // Hovered, the tile takes the selected colors and a 20px pill, as the rail's guild tiles do.
        let row_key = "home";
        // `nd` (module 396655): the chosen in-app icon instead of Clyde, once it is not the default one.
        let shell = super::theme_layout().map(|layout| layout.shell).unwrap_or_default();
        let glyph: AnyElement = match self.rail_app_icon() {
            Some(picture) => {
                let source = RailIconSource(picture);
                img(move |window: &mut gpui::Window, cx: &mut gpui::App| {
                    window.use_asset::<RailIcon>(&source, cx).flatten().map(Ok)
                })
                .size(px(40.))
                .rounded(px(12.))
                .flex_none()
                .into_any_element()
            }
            None if shell.home_icon == dc_themes::layout::HomeIcon::Hidden => {
                div().into_any_element()
            }
            None if shell.home_icon == dc_themes::layout::HomeIcon::Moon => {
                let tint = if selected || motion::hovered(motion::rail::hover_key(row_key)) {
                    shell.home_selected.unwrap_or_else(|| super::theme().color("--white"))
                } else {
                    shell.home_color.unwrap_or_else(|| super::theme().color("--icon-subtle"))
                };
                svg()
                    .path("icons/theme_editor_moon.svg")
                    .size(px(shell.home_size.unwrap_or(23.4)))
                    .flex_none()
                    .text_color(gpui::rgba(tint))
                    .into_any_element()
            }
            None => svg()
                .path(crate::branding::home_path())
                .size(px(24.))
                .flex_none()
                .text_color(motion::rail::tile_foreground(row_key, selected))
                .into_any_element(),
        };
        let glyph: AnyElement = if self.home_typing_active() {
            super::typing_avatar::three_dots(3.).into_any_element()
        } else {
            glyph
        };
        div()
            .relative()
            .w(px(72.))
            .h(px(40.))
            .flex_none()
            .flex()
            .justify_center()
            .child(motion::rail::pill(row_key, selected, false))
            .child(motion::hover_probe(motion::rail::hover_key(row_key)))
            .child(
                self.with_tip(
                    "home",
                    Tip::rail(Body::Heading(dc_intl::tr("Direct Messages").into())),
                    self.group_stop(
                        div().id("home"),
                        "rail",
                        super::keyboard::Nav::List,
                        "home",
                        self.guild.is_none(),
                        cx,
                    )
                    .size(px(40.))
                    .rounded(px(12.))
                    .bg(motion::rail::tile_background(
                        row_key,
                        selected,
                        "--background-mod-subtle",
                    ))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| {
                        // Module 396655 `nO`: when unacknowledged Nitro offers are the entire Home badge, open Nitro.
                        let offers = this.unacknowledged_nitro_offer_count();
                        let other = this.home_badge_count().saturating_sub(offers);
                        // Not in the pinned client: BetterFolders (`plugin_hooks/better_folders.rs`).
                        this.better_folders_home(cx);
                        if offers > 0 && other == 0 {
                            this.open_nitro(cx);
                        } else {
                            this.open_last_home(cx);
                        }
                    }))
                    .child(glyph),
                    cx,
                ),
            )
            .children(super::unread_badges::animated_rail_number(
                super::motion::key("home-request-badge"),
                requests,
                false,
                Some("home-request-badge"),
            ))
            .children(self.tutorial_friends_list_tip(cx))
    }

    /// Friends, Nitro, Shop and Quests rows.
    fn home_link(
        &self,
        id: &'static str,
        name: &str,
        label: &str,
        selected: bool,
    ) -> gpui::Stateful<gpui::Div> {
        let tint = if selected {
            "--text-strong"
        } else {
            "--text-muted"
        };
        div()
            .id(id)
            .flex_none()
            .h(px(40.))
            .pt(px(1.))
            .pl(px(9.))
            .child(
                div()
                    .id(SharedString::from(format!("home-link-inner-{id}")))
                    .h(px(38.))
                    .w(px(self.sidebar_row_width()))
                    .pl(px(8.))
                    .rounded(px(8.))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .when(selected, |this| {
                        this.parity(match id {
                            "nitro" => "nitro-link",
                            "shop" => "shop-link",
                            "quests" => "quests-link",
                            "message-requests" => "message-requests-link",
                            _ => "friends-link",
                        })
                        .bg(color("--interactive-background-selected"))
                    })
                    // `.interactive_zln_tS:hover` and `:active` (834050) override `.interactiveSelected_zln_tS`.
                    .hover(|style| style.bg(color("--interactive-background-hover")))
                    .active(|style| style.bg(color("--interactive-background-selected")))
                    .child(icon(name, 20., tint))
                    .child(
                        div()
                            .when(id == "friends" || id == "message-requests", |label| {
                                label.flex_1()
                            })
                            .text_size(px(16.))
                            .line_height(px(20.))
                            .font_weight(FontWeight(500.))
                            .text_color(color(tint))
                            .child(label.to_owned()),
                    )
                    .children(if id == "friends" {
                        super::unread_badges::animated_number(
                            super::motion::key("friends-request-badge"),
                            self.friend_request_count(),
                            "--badge-notification-background",
                            Some("friends-request-badge"),
                        )
                        .map(|badge| badge.mr(px(16.)))
                    } else {
                        None
                    })
                    // `IL`: the badge counts message requests, not spam, and only above zero.
                    // NoPendingCount hides the badge, not the row (`getRealMessageRequestCount` keeps it listed).
                    .children(if id == "message-requests" {
                        let count = if super::plugin_hooks::hide_message_request_count() {
                            0
                        } else {
                            self.stores.message_requests_count() as u64
                        };
                        super::unread_badges::animated_number(
                            super::motion::key("message-requests-badge"),
                            count,
                            "--badge-notification-background",
                            Some("message-requests-badge"),
                        )
                        .map(|badge| badge.mr(px(16.)))
                    } else {
                        None
                    }),
            )
    }

    pub(super) fn dm_row(
        &self,
        channel: &PrivateChannel,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if channel.kind == 3 {
            return Some(self.group_list_row(channel, cx));
        }
        let recipient = self.stores.dm_recipient(channel)?.clone();
        let blocked = self.is_blocked(recipient.id);
        let ignored = self.stores.is_ignored(recipient.id);
        // Blocked or ignored people carry their mark where the close button would be.
        let marked = blocked || ignored;
        let id = channel.id;
        // 181254 `eY`: `t.isSystemDM()` (the system account's DM).
        let system = self.stores.is_system_dm(channel);
        let timer = self.private_call_start(id);
        let selected = self.guild.is_none()
            && self.channel == Some(id)
            && !self.nitro_open
            && !self.shop_active()
            && !self.quests_active()
            && !self.message_requests_active()
            && !self.library_active();
        let hovered =
            self.hovered_dm == Some(id) || self.hover_popout.shown_for_dm_user(recipient.id);
        let context_menu_open = self
            .context
            .open
            .as_ref()
            .is_some_and(|open| open.target == super::context_menu::Target::Dm(id));
        let row_selected = selected || context_menu_open;
        // Module 935154: a Twitch or YouTube stream shows as the streaming status.
        let status = self.display_status(recipient.id, None);
        let look = row_look_with_menu(
            selected,
            hovered,
            context_menu_open,
            self.stores.read_states.mentions(id) > 0,
            marked
                || self
                    .stores
                    .guild_settings
                    .channel_muted(0, id, chrono::Utc::now()),
        );
        // Text takes its hover colour at layout time, which gpui's `hover` cannot reach, so the row tracks it.
        let tint = look.row;
        // Not in the pinned client: SilentTyping's `hideDmListTypingIndicators` (`plugin_hooks/silent_typing.rs`).
        let typing = !super::plugin_hooks::silent_typing_hides_dm_list()
            && self
                .stores
                .typing_users(id, std::time::Instant::now())
                .contains(&recipient.id);
        let group = SharedString::from(format!("dm-row-{id}"));
        // `Pinned` (flag 2048 of the "@me" channel override, `xl` of module 816662).
        let pinned = self.stores.guild_settings.channel(0, id).flags & 2048 != 0;
        let accessory = dm_right_accessory(hovered, blocked, ignored, pinned);
        // 181254 `eY`: `e1 = null != x && (s || b || eo)` (shown when selected, hovered, context-menu open, or AlwaysAnimate).
        let show_nameplate = recipient.nameplate.is_some()
            && (row_selected
                || hovered
                || super::plugin_hooks::always_animate(
                    super::plugin_hooks::AnimatePart::Nameplates,
                ));
        let text_width = std::rc::Rc::new(std::cell::Cell::new(0f32));
        let measured_width = text_width.clone();
        let suppress_nameplate = self.banners_everywhere_suppresses_nameplate(&recipient, None);
        let nameplate = (show_nameplate && !suppress_nameplate)
            .then(|| self.dm_nameplate(&recipient, hovered, row_selected, text_width, false))
            .flatten();
        let row_banner = self.banners_everywhere_layer(&recipient, None, hovered, row_selected, cx);
        // Not in the pinned client: MessagePeek's age of the last message (`plugin_hooks/message_peek.rs`). The row's
        // right end holds the call's time, pin icon, or blocked mark while those show.
        let (peek_time, peek_inline) = match self.message_peek_time(
            id,
            hovered,
            row_selected,
            timer.is_some() || marked || pinned,
        ) {
            Some((time, true)) => (None, Some(time)),
            Some((time, false)) => (Some(time), None),
            None => (None, None),
        };
        Some(
            div()
                .id(SharedString::from(format!("dm-{id}")))
                .on_mouse_up(
                    gpui::MouseButton::Right,
                    cx.listener(move |this, event: &gpui::MouseUpEvent, _, cx| {
                        this.open_context_menu(
                            super::context_menu::Target::Dm(id),
                            event.position,
                            cx,
                        );
                        cx.stop_propagation();
                    }),
                )
                .group(group.clone())
                .on_hover(cx.listener(move |this, inside: &bool, _, cx| {
                    if *inside {
                        this.hovered_dm = Some(id);
                    } else if this.hovered_dm == Some(id) {
                        this.hovered_dm = None;
                    }
                    this.hover_channel(Some(id), *inside, cx);
                    cx.notify();
                }))
                .on_mouse_down(
                    gpui::MouseButton::Left,
                    cx.listener(move |this, _, _, _| this.press_channel(Some(id))),
                )
                .flex_none()
                .relative()
                .h(px(44.))
                .pt(px(1.))
                .pl(px(9.))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.select_home(Some(id));
                    if this.composer_reachable() {
                        this.focus_composer(window, cx);
                    }
                    cx.notify();
                }))
                .children(look.pill.then(|| unread_pill(look.dimmed)))
                .child(
                    div()
                        .id(SharedString::from(format!("dm-inner-{id}")))
                        .relative()
                        .overflow_hidden()
                        .children(row_banner)
                        .children(nameplate)
                        .children(peek_time)
                        .h(px(42.))
                        .w(px(self.sidebar_row_width()))
                        .pl(px(8.))
                        .pr(px(8.))
                        .rounded(px(8.))
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .text_color(color(tint))
                        // `.interactive_zln_tS:hover`, `:active` and `.interactiveSelected_zln_tS` (834050; `s || eo` in
                        // 181254): hover overrides the selected fill and active restores it.
                        .when(row_selected, |this| {
                            this.bg(color("--interactive-background-selected"))
                        })
                        .when(hovered && !row_selected, |this| {
                            this.bg(color("--interactive-background-hover"))
                        })
                        .hover(|style| style.bg(color("--interactive-background-hover")))
                        .active(|style| style.bg(color("--interactive-background-selected")))
                        .child(
                            div()
                                .relative()
                                .size(px(32.))
                                // `.muted_TBNqol .avatar_TBNqol`.
                                .when(look.dimmed, |avatar| avatar.opacity(0.3))
                                .child(self.decorated_avatar_custom(
                                    &recipient,
                                    super::member_avatars::AvatarOptions {
                                        guild: None,
                                        status: if system && !typing {
                                            super::member_avatars::HIDDEN_STATUS
                                        } else {
                                            &status
                                        },
                                        size: super::member_avatars::Size::Member,
                                        probe: false,
                                        hovered: hovered || row_selected,
                                        only_animate_decoration_on_hover: true,
                                        typing,
                                        avatar_override: None,
                                        decoration_override: None,
                                        speaking_ring: None,
                                        tile_scope: "dm-row",
                                    },
                                    cx,
                                ))
                                .when(typing, |this| {
                                    this.child(super::typing_avatar::typing_pill_overlay(
                                        &status,
                                        32.,
                                        motion::key(&("dm-row-avatar", id)),
                                        super::typing_avatar::css_dots(&self.stores.experiments),
                                    ))
                                }),
                        )
                        .child(
                            div()
                                .relative()
                                .flex_1()
                                .min_w(px(0.))
                                .overflow_hidden()
                                .flex()
                                .flex_col()
                                .items_start()
                                .text_color(color(look.text))
                                .child(
                                    div()
                                        .relative()
                                        .flex()
                                        .items_center()
                                        .max_w_full()
                                        .min_w(px(0.))
                                        .child(
                                            gpui::canvas(
                                                move |bounds, _, _| {
                                                    measured_width.set(f32::from(bounds.size.width))
                                                },
                                                |_, _, _, _| {},
                                            )
                                            .absolute()
                                            .top_0()
                                            .left_0()
                                            .size_full(),
                                        )
                                        .child(
                                            // `link_zln_tS`: `white-space: nowrap; text-overflow: ellipsis`.
                                            div()
                                                .min_w(px(0.))
                                                .truncate()
                                                .text_size(px(16.))
                                                .line_height(px(20.))
                                                .font_weight(look.weight())
                                                .when_some(
                                                    super::plugin_hooks::custom_user_colors::dm_list_color_rgb(recipient.id),
                                                    |this, rgb| this.text_color(gpui::rgb(rgb)),
                                                )
                                                .child(
                                                    super::name_styles::name(
                                                        format!("dm-name-{id}"),
                                                        self.private_channel_name(channel),
                                                        // 181254 `eY`: `PLAIN` at rest (`.9` for bold faces), `ANIMATED`
                                                        // once when selected or its menu is open, looping on hover.
                                                        if channel.kind == 1 {
                                                            self.name_styles(&recipient, None)
                                                        } else {
                                                            None
                                                        }
                                                        .as_ref(),
                                                        self.smyn_dm_display_mode(
                                                            if super::plugin_hooks::always_animate(
                                                                super::plugin_hooks::AnimatePart::ChatAndMemberGradients,
                                                            ) {
                                                                super::name_styles::Display::Animated
                                                            } else {
                                                                dm_name_display(
                                                                    selected,
                                                                    hovered,
                                                                    context_menu_open,
                                                                )
                                                            },
                                                            hovered,
                                                            selected,
                                                        ),
                                                    )
                                                    .bold_opacity(DM_BOLD_FONT_OPACITY),
                                                ),
                                        )
                                        // `clanTag_zln_tS` 4px on; `clanTagMuted_zln_tS` at .3.
                                        .children(recipient.tag.as_ref().map(|tag| {
                                            self.server_tag_chip(tag)
                                                .when(look.dimmed, |chip| chip.opacity(0.3))
                                        }))
                                        // Not in the pinned client: PlatformIndicators (`plugin_hooks/platform_indicators.rs`).
                                        .children(self.platform_icons(
                                            recipient.id,
                                            super::plugin_hooks::PlatformPlace::MemberList,
                                            cx,
                                        ))
                                        // `decorators`: the `SYSTEM_DM` tag (module 709066, `verified`) in
                                        // `decorator_zln_tS` (4px on).
                                        .when(system, |this| {
                                            this.child(
                                                self.app_tag_px(
                                                    super::message_header::AppTag::Official,
                                                    format!("dm-row-official-{id}"),
                                                    cx,
                                                )
                                                .ml(px(4.)),
                                            )
                                        })
                                        // Not in the pinned client: Streaks' badge (`plugin_hooks/streaks.rs`).
                                        .children(self.streaks_dm_badge(recipient.id, cx))
                                        // Not in the pinned client: UserVoiceShow (`plugin_hooks/user_voice_show.rs`).
                                        .children(self.user_voice_indicator(
                                            recipient.id,
                                            super::plugin_hooks::VoicePlace::MemberList,
                                            cx,
                                        ))
                                        .children(self.ghosted_dm_badge(id))
                                        .children(peek_inline),
                                )
                                // `activityStatusText_zln_tS` is `color: inherit`: the line takes the row's text colour.
                                // Not in the pinned client: MessagePeek's last message in its place
                                // (`plugin_hooks/message_peek.rs`).
                                // `subText` of a system DM: `body-xs/medium` (12px / 16px, 500) in the row's colour,
                                // `subtext_zln_tS` cut with an ellipsis: "Discord Product Updates" (`FL5T01`) for the DM
                                // of the product-updates account (module 343328, `tL` of module 559868), else "Official
                                // Discord Message" (`NnY5lc`).
                                .when(system, |this| {
                                    this.child(
                                        div()
                                            .min_w(px(0.))
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .text_ellipsis()
                                            .text_size(px(12.))
                                            .line_height(px(16.))
                                            .font_weight(FontWeight(500.))
                                            .child(if recipient.id == PRODUCT_UPDATES_USER {
                                                dc_intl::t("FL5T01")
                                            } else {
                                                dc_intl::t("NnY5lc")
                                            }),
                                    )
                                })
                                .children(
                                    (!system)
                                        .then(|| {
                                            // Module 181254 draws module 342312's `ActivityStatus` here
                                            // (BetterActivities). While the recipient is actively in a DM call,
                                            // keep the live call status (`In a call` / screen share) visible even
                                            // when `MessagePeek` is enabled.
                                            let in_call = self.voice_activity(recipient.id, None)
                                                == Some(super::presence::VoiceStatus::Call);
                                            let presence = self.activity_status_line(
                                                &recipient, None, 16., look.text, "dm", cx,
                                            );
                                            if in_call && presence.is_some() {
                                                return presence;
                                            }
                                            match self.message_peek(
                                                channel,
                                                Some(&recipient),
                                                presence.is_some(),
                                                hovered,
                                                look.text,
                                                cx,
                                            ) {
                                                super::plugin_hooks::Peek::Keep => presence,
                                                super::plugin_hooks::Peek::Empty => None,
                                                super::plugin_hooks::Peek::Line(line) => Some(line),
                                            }
                                        })
                                        .flatten(),
                                ),
                        )
                        // `callDuration_zln_tS` in `iconsContainer_zln_tS` (4px before, 8px after via row `.pr(px(8.))`):
                        // the running call's time, `body-xs/normal` 12px / 16px in the code font, `--text-feedback-positive`.
                        .children(timer.filter(|_| !hovered).map(|start| {
                            div()
                                .flex_none()
                                .pl(px(4.))
                                .child(self.elapsed_timer(start, cx).parity("dm-call-timer"))
                        }))
                        .children(match accessory {
                            // `favoriteIcon_zln_tS`: blocked / ignored / pinned mark, 16px (8px right inset via row `.pr(px(8.))`).
                            DmRightAccessory::Blocked => Some(
                                div()
                                    .flex_none()
                                    .child(icon("blocked", 16., tint))
                                    .into_any_element(),
                            ),
                            DmRightAccessory::Ignored => Some(
                                div()
                                    .flex_none()
                                    .child(icon("eye_slash", 16., tint))
                                    .into_any_element(),
                            ),
                            DmRightAccessory::Pinned => Some(
                                div()
                                    .flex_none()
                                    .child(icon("pin", 16., tint))
                                    .into_any_element(),
                            ),
                            DmRightAccessory::Close => Some(
                                // `closeButton_zln_tS` "Close DM": 18px (24px plated), 8px from the right via row `.pr(px(8.))`, only visible on row hover.
                                div()
                                    .id(SharedString::from(format!("dm-close-{id}")))
                                    .size(px(if show_nameplate { 24. } else { 18. }))
                                    .flex_none()
                                    .rounded_full()
                                    .when(show_nameplate, |this| {
                                        this.bg(gpui::hsla(0., 0., 0., 0.35))
                                    })
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .opacity(if show_nameplate { 0.9 } else { 0.7 })
                                    .hover(move |style| {
                                        let style = style.opacity(1.);
                                        if show_nameplate {
                                            style.bg(gpui::hsla(0., 0., 0., 0.55))
                                        } else {
                                            style
                                        }
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.close_dm(id, cx);
                                    }))
                                    .child(icon("friend_ignore", 16., tint))
                                    .into_any_element(),
                            ),
                            DmRightAccessory::None => None,
                        }),
                )
                .into_any_element(),
        )
    }

    /// `chipletContainerInner_k8jyN7`: the server tag after a name, 4px on, a 14px badge and 12/16 semibold text.
    pub(super) fn server_tag_chip(&self, tag: &dc_state::ServerTag) -> gpui::Div {
        let badge = tag.badge_url().and_then(|url| {
            let found = self.images.get(&url).cloned();
            if found.is_none() {
                self.images.want(url.clone(), url);
            }
            found
        });
        div()
            .flex_none()
            .ml(px(7.5))
            .h(px(16.))
            .px(px(4.))
            .rounded(px(4.))
            .bg(color("--background-mod-strong"))
            .flex()
            .items_center()
            .children(badge.map(|image| img(image).size(px(14.)).mr(px(2.))))
            .child(
                div()
                    .text_size(px(12.))
                    .line_height(px(16.))
                    .font_weight(FontWeight(600.))
                    .text_color(color("--text-default"))
                    .child(tag.tag.clone()),
            )
    }

    pub(super) fn close_dm(&mut self, channel: Id, cx: &mut Context<Self>) {
        self.close_dm_with(channel, false, cx);
    }

    /// `closePrivateChannel(id, _, silent)`: the channel goes at once, then the service is told (`silent` leaves a group
    /// without a system message).
    pub(super) fn close_dm_with(&mut self, channel: Id, silent: bool, cx: &mut Context<Self>) {
        // Not in the pinned client: RelationshipNotifier keeps quiet about a group you leave.
        super::plugin_hooks::relationship_removed_by_you(None, None, Some(channel));
        if self.hovered_dm == Some(channel) {
            self.hovered_dm = None;
        }
        self.stores
            .private_channels
            .retain(|known| known.id != channel);
        super::last_channel::forget_dm(channel);
        if self.channel == Some(channel) && self.guild.is_none() {
            self.select_home(None);
        }
        let _ = self.requests.send(crate::net::Request::Rest {
            key: None,
            method: reqwest::Method::DELETE,
            route: format!("/channels/{channel}?silent={silent}"),
            body: None,
        });
        cx.notify();
    }

    pub(super) fn home_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let shop_selected = self.shop_active();
        let quests_selected = self.quests_active();
        let requests_selected = self.message_requests_active();
        let friends_selected = self.guild.is_none()
            && self.channel.is_none()
            && !self.nitro_open
            && !shop_selected
            && !quests_selected
            && !requests_selected
            && !self.library_active();
        let nitro_selected = self.guild.is_none() && self.channel.is_none() && self.nitro_open;
        // 645959: a message request or spam channel is in neither sorted list; pinned conversations (`FAVORITE`, the
        // "@me" override flag) come first, each group newest first.
        #[allow(unused_mut)]
        let mut listed = dc_state::private_channels::sorted_channels(&self.stores);
        let no_private_channels = listed.is_empty();
        // Not in the pinned client: PinDMs' categories above the plain list, whose pinned conversations leave it
        // (`plugin_hooks/pin_dms.rs`). `None` while the plugin is off.
        let pins = self.pin_dms_layout();
        let mut pin_sections: Vec<AnyElement> = Vec::new();
        let mut dm_collapsed = false;
        let mut dm_foldable = false;
        if let Some(layout) = &pins {
            listed.retain(|channel| !layout.pinned.contains(&channel.id));
            dm_foldable = layout.look.can_collapse;
            dm_collapsed = layout.look.can_collapse && layout.look.dm_collapsed;
            for (index, category, channels) in &layout.sections {
                pin_sections.push(self.pin_dms_header(*index, category, cx));
                for id in channels {
                    if super::plugin_hooks::hide_messages::is_channel_hidden(*id) {
                        continue;
                    }
                    if category.collapsed && self.channel != Some(*id) {
                        continue;
                    }
                    if let Some(channel) =
                        self.stores.private_channels.iter().find(|dm| dm.id == *id)
                        && let Some(row) = self.dm_row(channel, cx)
                    {
                        pin_sections.push(row);
                    }
                }
            }
        }
        // Only conversations that have a row (a group, or a DM whose recipient is known).
        let listed: Vec<_> = listed
            .into_iter()
            .filter(|channel| {
                !dm_collapsed
                    && !super::plugin_hooks::hide_messages::is_channel_hidden(channel.id)
                    && (channel.kind == 3 || self.stores.dm_recipient(channel).is_some())
            })
            .collect();
        let ids: Vec<Id> = listed.iter().map(|channel| channel.id).collect();
        let far = far_dm_rows(&ids);
        let rows: Vec<AnyElement> = listed
            .into_iter()
            .filter_map(|channel| match far.get(&channel.id) {
                Some(height) => Some(far_dm_row(*height)),
                None => self.dm_row(channel, cx),
            })
            .collect();
        div()
            .parity("sidebar")
            .relative()
            .w_full()
            .h_full()
            .flex()
            .flex_col()
            // A floating-panel theme draws the list's border round its panel (`crate::ui::theme_panel`).
            .when(super::theme_layout().is_none(), |sidebar| {
                sidebar.child(
                    div()
                        .absolute()
                        .inset_0()
                        .border_l_1()
                        .border_t_1()
                        .rounded_tl(px(12.))
                        .border_color(color("--background-mod-subtle")),
                )
            })
            .child(div().flex_none().h(px(1.)))
            .child(
                div()
                    .flex_none()
                    .h(px(49.))
                    .border_b_1()
                    .border_color(color("--background-mod-subtle"))
                    .pl(px(9.))
                    .pr(px(8.))
                    .pt(px(8.))
                    .child(
                        div()
                            .parity("find-button")
                            .id("find-button")
                            .relative()
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_quick_switcher(window, cx);
                            }))
                            .h(px(32.))
                            .rounded(px(8.))
                            .bg(color("--background-mod-subtle"))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(14.))
                            .line_height(px(18.))
                            .font_weight(FontWeight(500.))
                            .text_color(color("--text-strong"))
                            .child(dc_intl::tr("Find or start a conversation"))
                            .children(self.tutorial_direct_messages_tip(cx)),
                    ),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h(px(0.))
                    .child(
                        div()
                            .id("home-sidebar-scroll")
                            .size_full()
                            .flex()
                            .flex_col()
                            .overflow_y_scroll()
                            .track_scroll(&self.dm_scroll.handle)
                            // Not in the pinned client: MessagePeek fetches the previews of the rows that scroll into
                            // view (`plugin_hooks/message_peek.rs`).
                            .on_scroll(cx.listener(|this, _, _, cx| {
                                if this.message_peek_scroll_needs_refresh() {
                                    cx.notify();
                                }
                            }))
                            .child(div().flex_none().h(px(8.)))
                            .child(
                                self.home_link(
                                    "friends",
                                    "home_friends",
                                    dc_intl::tr("Friends"),
                                    friends_selected,
                                )
                                .cursor_pointer()
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.select_home(None);
                                        cx.notify();
                                    },
                                )),
                            )
                            // 596339 `Iy` sits after Friends; 309199 `SM`: it shows while the requests or the spam list is not empty.
                            .children(self.stores.message_requests_entry_visible().then(|| {
                                self.home_link(
                                    "message-requests",
                                    "message_requests_envelope",
                                    dc_intl::tr("Message Requests"),
                                    requests_selected,
                                )
                                .cursor_pointer()
                                .on_click(
                                    cx.listener(|this, _, _, cx| this.open_message_requests(cx)),
                                )
                            }))
                            .child({
                                // Modules 432458 (`_gLFXov`) + 105390 (`MA` / `Ag` / `fY`) + 99462: Nitro tab offer badge.
                                let now_secs = std::time::SystemTime::now()
                                    .duration_since(std::time::UNIX_EPOCH)
                                    .map(|d| d.as_secs() as i64)
                                    .unwrap_or(0);
                                let is_subscribed =
                                    self.premium() != dc_state::premium::PremiumType::None;
                                let fractional = self
                                    .fetched
                                    .get("user-offer")
                                    .is_some_and(|v| v["fractional_premium_active"] == true);
                                let offer_badge = self.fetched.get("user-offer").and_then(|v| {
                                    dc_state::premium::UserOfferBadge::from_user_offer(
                                        v,
                                        now_secs,
                                        is_subscribed,
                                        fractional,
                                    )
                                });
                                let row = self
                                    .home_link(
                                        "nitro",
                                        "home_nitro",
                                        // "Nitro Home" on full Nitro (`YE(user, TIER_2)`, an exact match).
                                        if self.premium() == dc_state::premium::PremiumType::Nitro {
                                            dc_intl::t("4gwVVn")
                                        } else {
                                            dc_intl::t("Ipxkog")
                                        },
                                        nitro_selected,
                                    )
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, _, cx| this.open_nitro(cx)))
                                    .relative();
                                match offer_badge {
                                    Some(dc_state::premium::UserOfferBadge::Unacknowledged {
                                        is_discount,
                                        discount_percent,
                                        ..
                                    }) => {
                                        let label = if is_discount {
                                            match discount_percent {
                                                Some(pct) => dc_intl::format(
                                                    "iiLbvu",
                                                    &[("percent", dc_intl::Arg::Num(pct as f64))],
                                                ),
                                                None => dc_intl::t("/DTtr6").to_owned(),
                                            }
                                        } else {
                                            dc_intl::t("IBYG5U").to_owned()
                                        }
                                        .to_uppercase();
                                        // `.premiumTrialBadge_gLFXov.premiumOfferUnackedBadge_gLFXov`
                                        row.child(
                                            div().absolute().right(px(12.)).top(px(11.)).child(
                                                div()
                                                    .id("nitro-offer-unacked-pill")
                                                    .py(px(1.))
                                                    .px(px(6.))
                                                    .rounded(px(8.))
                                                    .bg(gpui::linear_gradient(
                                                        90.,
                                                        gpui::linear_color_stop(
                                                            gpui::rgb(0xdb00a4),
                                                            0.,
                                                        ),
                                                        gpui::linear_color_stop(
                                                            gpui::rgb(0x5968f0),
                                                            1.,
                                                        ),
                                                    ))
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(4.))
                                                    .text_size(px(12.))
                                                    .line_height(px(16.))
                                                    .font_weight(FontWeight(600.))
                                                    .text_color(color("--white"))
                                                    .child(label),
                                            ),
                                        )
                                    }
                                    Some(dc_state::premium::UserOfferBadge::Acknowledged(cd)) => {
                                        let label = if cd.is_discount {
                                            match cd.discount_percent {
                                                Some(pct) => dc_intl::format(
                                                    "iiLbvu",
                                                    &[("percent", dc_intl::Arg::Num(pct as f64))],
                                                ),
                                                None => dc_intl::t("/DTtr6").to_owned(),
                                            }
                                        } else {
                                            dc_intl::t("IBYG5U").to_owned()
                                        }
                                        .to_uppercase();
                                        let tip = if cd.days > 0 {
                                            dc_intl::format(
                                                "qVGNkU",
                                                &[("days", dc_intl::Arg::Num(cd.days as f64))],
                                            )
                                        } else if cd.hours > 0 {
                                            dc_intl::format(
                                                "wyg9a9",
                                                &[
                                                    ("hours", dc_intl::Arg::Num(cd.hours as f64)),
                                                    (
                                                        "minutes",
                                                        dc_intl::Arg::Num(cd.minutes as f64),
                                                    ),
                                                ],
                                            )
                                        } else {
                                            dc_intl::format(
                                                "IzmIlV",
                                                &[(
                                                    "minutes",
                                                    dc_intl::Arg::Num(cd.minutes.max(1) as f64),
                                                )],
                                            )
                                        };
                                        let is_light = super::theme() == dc_tokens::Theme::Light;
                                        let pill_bg = if nitro_selected {
                                            color("--background-base-lower")
                                        } else if is_light {
                                            color("--background-base-lowest")
                                        } else {
                                            color("--background-mod-strong")
                                        };
                                        // `.premiumTrialBadge_gLFXov.premiumOfferWithTimerAcknowledgedBadge_gLFXov`
                                        row.child(
                                            div().absolute().right(px(12.)).top(px(11.)).child(
                                                self.with_tip(
                                                    "nitro-offer-countdown-tip",
                                                    super::tooltip::Tip::body(
                                                        super::tooltip::Body::Text(tip.into()),
                                                        super::tooltip::Side::Right,
                                                    ),
                                                    div()
                                                        .id("nitro-offer-countdown-pill")
                                                        .py(px(1.))
                                                        .px(px(6.))
                                                        .rounded(px(8.))
                                                        .bg(pill_bg)
                                                        .flex()
                                                        .items_center()
                                                        .gap(px(4.))
                                                        .text_size(px(12.))
                                                        .line_height(px(16.))
                                                        .font_weight(FontWeight(600.))
                                                        .text_color(color("--text-strong"))
                                                        .child(icon(
                                                            "oauth_entry_clock",
                                                            12.,
                                                            "--text-strong",
                                                        ))
                                                        .child(label),
                                                    cx,
                                                ),
                                            ),
                                        )
                                    }
                                    None => row,
                                }
                            })
                            .children(
                                (!super::plugin_hooks::declutter::hides_home_link("shop")).then(
                                    || {
                                        self.home_link(
                                            "shop",
                                            "home_shop",
                                            dc_intl::tr("Shop"),
                                            shop_selected,
                                        )
                                        .cursor_pointer()
                                        .on_click(cx.listener(|this, _, _, cx| this.open_shop(cx)))
                                        .relative()
                                        // `fN` of module 596339: the marketing's badge, until the Shop is
                                        // selected or its version is dismissed (module 352373).
                                        .when_some(
                                            self.shop_button_badge(),
                                            |row, label| {
                                                row.child(
                                                    div()
                                                        .parity("shop-new-badge")
                                                        .absolute()
                                                        // The inset row's 16px end padding, plus its 8px outer gap.
                                                        .right(px(24.))
                                                        .top(px(12.))
                                                        .h(px(16.))
                                                        .px(px(8.))
                                                        .rounded(px(8.))
                                                        .bg(color("--badge-expressive-background"))
                                                        .flex()
                                                        .items_center()
                                                        .text_size(px(12.))
                                                        .line_height(px(16.))
                                                        .font_weight(FontWeight(600.))
                                                        .text_color(color(
                                                            "--badge-expressive-text",
                                                        ))
                                                        .child(label),
                                                )
                                            },
                                        )
                                    },
                                ),
                            )
                            // `ID` of module 596339 after the Shop (`shouldShowFamilyCenterRow`); its close button opens module 371158.
                            // GAP: the row opens the Family Center panel of User Settings, not the `/family-center` page (`lU` of
                            // module 890623), which is not built.
                            .children(
                                (self.family_center_row_shown()
                                    && !super::plugin_hooks::declutter::hides_home_link(
                                        "family-center",
                                    ))
                                .then(|| {
                                    self.home_link(
                                        "family-center",
                                        "roles_group",
                                        dc_intl::t("Rkdixs"),
                                        false,
                                    )
                                    .group("family-center-row")
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.open_family_center_panel(cx)
                                    }))
                                    .child(div().absolute().right(px(8.)).top(px(11.)).child(
                                        self.family_center_close_button("family-center-row", cx),
                                    ))
                                    .relative()
                                }),
                            )
                            .children(
                                (!super::plugin_hooks::declutter::hides_home_link("quests")
                                    && !super::plugin_hooks::questify::hides_home_quests_tab())
                                .then(|| {
                                    self.home_link(
                                        "quests",
                                        "home_quests",
                                        dc_intl::tr("Quests"),
                                        quests_selected,
                                    )
                                    .on_click(cx.listener(|this, _, _, cx| this.open_quests(cx)))
                                }),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .mt(px(12.))
                                    .ml(px(9.))
                                    .w(px(self.sidebar_row_width() - 1.))
                                    .h(px(1.))
                                    .bg(color("--background-mod-subtle")),
                            )
                            .children(pin_sections)
                            .child(
                                div()
                                    .id("dm-header")
                                    .group("dm-header")
                                    .flex_none()
                                    .mt(px(12.))
                                    .h(px(24.))
                                    .pl(px(17.))
                                    // The actions end where the capture's do (the plus at x 343..359 of the 375 wide sidebar).
                                    .pr(px(12.))
                                    .flex()
                                    .items_start()
                                    .pt(px(1.))
                                    .text_size(px(14.))
                                    .line_height(px(18.))
                                    .font_weight(FontWeight(500.))
                                    .text_color(color("--channels-default"))
                                    // `.privateChannelsHeaderContainer_Bce46W:hover` (814796).
                                    .hover(|style| {
                                        style.text_color(color("--interactive-text-hover"))
                                    })
                                    // Not in the pinned client: PinDMs' `canCollapseDmSection` makes the title fold the list
                                    // (`makeSpanProps`, `plugin_hooks/pin_dms.rs`).
                                    .child(if dm_foldable {
                                        div()
                                            .id("dm-header-fold")
                                            .cursor_pointer()
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.pin_dms_fold_dm_section(cx)
                                            }))
                                            .child(dc_intl::tr("Direct Messages"))
                                            .into_any_element()
                                    } else {
                                        dc_intl::tr("Direct Messages").into_any_element()
                                    })
                                    .child(div().flex_1())
                                    // `headerActions_Bce46W` (4px apart) in the `enlarge-target-size` capture
                                    // (active-now-watch/switch-fixture): More (module 830507 `j`) and Create DM, each a 24px box with
                                    // its 16px icon 4px in, 2px above the header's own box.
                                    .child(
                                        div()
                                            .mt(px(-3.))
                                            .flex()
                                            .gap(px(4.))
                                            .child(self.dm_header_more(cx))
                                            .child(
                                                self.with_tip(
                                                    "dm-plus",
                                                    // Module 830507 gives it the "Create Message" tooltip (`bA875g`), above.
                                                    Tip::text(dc_intl::t("bA875g"), Side::Top),
                                                    // "Create DM": the same New Message picker as the Friends page's New Group DM.
                                                    div()
                                                        .id("dm-plus")
                                                        .size(px(24.))
                                                        .p(px(4.))
                                                        .cursor_pointer()
                                                        .on_click(cx.listener(
                                                            |this, _, window, cx| {
                                                                this.tip = None;
                                                                this.open_group_dm_picker(
                                                                    window, cx,
                                                                )
                                                            },
                                                        ))
                                                        .child(icon(
                                                            "dm_plus",
                                                            16.,
                                                            "--text-muted",
                                                        )),
                                                    cx,
                                                ),
                                            ),
                                    ),
                            )
                            .children(rows)
                            .when(no_private_channels, |list| {
                                list.child(no_private_channels_art())
                            })
                            // `scroller_Bce46W`: padding-bottom so the last DM row clears the floating `user_panel`.
                            .child(div().flex_none().h(px(24.))),
                    )
                    // `scroller_Bce46W::-webkit-scrollbar-track { margin-bottom: 16px }` (+4px clear above user panel).
                    .child(self.dm_scroll.bar_with_bottom(20.)),
            )
            .child(
                div()
                    .flex_none()
                    .h((self.user_panel_height.unwrap_or(px(58.)) - px(8.)).max(px(0.))),
            )
            .children(super::settings::client_theme::active().is_none().then(|| {
                div()
                    .absolute()
                    .left_0()
                    .right(px(1.))
                    .bottom_0()
                    .h(px(8.))
                    .bg(color("--background-base-lowest"))
            }))
    }

    /// `FriendsStore.isInitialized()` (module 595623): true from the session's own `CONNECTION_OPEN`. A READY replayed
    /// from the start cache is not it: the friends' presences come with the live session, so before it every friend
    /// would be listed offline.
    pub(super) fn friends_initialized(&self) -> bool {
        self.stores.current_user.is_some() && !self.hydrated_from_cache
    }

    pub(super) fn friends_panel(
        &mut self,
        window: &gpui::Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // 596339 `AQ`: until the store is initialized the whole page is `Aq`, the default spinner centred on
        // `loading_zrUwGA` (`design/dom/loading/connecting.json`: no tab bar, no "no friends online" note).
        if !self.friends_initialized() {
            return div()
                .parity("friends-loading")
                .flex_1()
                .size_full()
                .bg(color("--background-base-lower"))
                .flex()
                .items_center()
                .justify_center()
                // Hidden under the connecting screen, the cubes are not drawn: each of their frames asks for another and
                // would rebuild the whole window at the display's rate behind it (the start's busiest work before READY).
                .when(!self.splash_covers(), |page| {
                    page.child(super::login::wandering_cubes())
                })
                .into_any_element();
        }
        self.friends_fall_back_to_add(cx);
        let people = self.friends_people(window, cx);
        let wide = f32::from(window.viewport_size().width) > 1200.;
        div()
            .flex()
            .flex_col()
            .flex_1()
            .w_full()
            .min_w(px(0.))
            .h_full()
            .child(super::settings::client_theme::frame_border_row(
                super::settings::client_theme::BorderOver::Chat,
            ))
            .child(self.friends_header(cx))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .w_full()
                    .min_w(px(0.))
                    .min_h(px(0.))
                    .bg(color("--background-base-lower"))
                    // `peopleColumn_zrUwGA` is `flex: 1 1 auto`, `nowPlayingColumn_zrUwGA` `flex: 0 1 30%` between 360 and
                    // 420 wide and `display: none` at a window of 1200 or less (599618's stylesheet).
                    .child(
                        div()
                            .parity("people-column")
                            .flex_1()
                            .min_w(px(0.))
                            .overflow_hidden()
                            .flex()
                            .flex_col()
                            .child(people),
                    )
                    .when(wide, |row| row.child(self.active_now_column(cx))),
            )
            .into_any_element()
    }
}

/// The DM list with no conversations (module 830507 `Q`, the `no-private-channels` row): ten rows of a 32px circle and
/// a 144 x 20 pill, 44px apart, fading from 1 to .1, in a 184 x 428 picture with 16px of padding
/// (`empty_Bce46W`: `fill: var(--background-base-low)`). The list draws it before READY too.
fn no_private_channels_art() -> impl IntoElement {
    let fill = color("--background-base-low");
    div()
        .parity("no-private-channels")
        .flex_none()
        .relative()
        // The list's 1px border, then the picture's padding.
        .ml(px(17.))
        .mt(px(16.))
        .w(px(184.))
        .h(px(428.))
        .children((0..10).map(move |row| {
            let top = 44. * row as f32;
            let opacity = 1. - 0.1 * row as f32;
            div()
                .absolute()
                .left_0()
                .top(px(top))
                .w(px(184.))
                .h(px(32.))
                .opacity(opacity)
                .child(
                    div()
                        .absolute()
                        .left_0()
                        .top_0()
                        .size(px(32.))
                        .rounded_full()
                        .bg(fill),
                )
                .child(
                    div()
                        .absolute()
                        .left(px(40.))
                        .top(px(6.))
                        .w(px(144.))
                        .h(px(20.))
                        .rounded(px(10.))
                        .bg(fill),
                )
        }))
}

/// `tL` of module 559868: the account whose DM is "Discord Product Updates" (module 343328).
const PRODUCT_UPDATES_USER: Id = 1_232_523_165_893_132_288;

/// How a row of the DM list looks (module 181254 `eY` and its stylesheets 834050, 884848 and 121046).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct RowLook {
    /// The row's text colour: `.interactive_zln_tS` (`--text-muted`), `.interactive_nl_k3a:hover`
    /// (`--interactive-text-hover`, which outranks the selected rule) and `.interactiveSelected_zln_tS`
    /// (`--text-default`; the DOM of a selected row computes to it).
    pub row: &'static str,
    /// The name's and the activity line's colour (`layout_TBNqol`): `--text-strong` when highlighted, `--text-muted`
    /// when muted, else the row's.
    pub text: &'static str,
    /// `unreadPill_zln_tS`: the account has mentions waiting here (for a DM every message counts).
    pub pill: bool,
    /// `eZ`: muted, ignored or blocked, and neither selected nor hovered: the pill, the avatar, the clan tag and
    /// the activity icon at .3.
    pub dimmed: bool,
    /// `highlighted: e$ && !eZ`.
    pub highlighted: bool,
}

impl RowLook {
    /// `.highlighted_TBNqol .name_TBNqol` is `var(--font-weight-semibold-1x-light-theme, 500)`: 600 in the light
    /// theme, 500 in the others (the name is `body-md/medium`, 500, at rest).
    pub(super) fn weight(&self) -> FontWeight {
        if self.highlighted && super::theme() == dc_tokens::Theme::Light {
            FontWeight(600.)
        } else {
            FontWeight(500.)
        }
    }
}

/// 181254 `eY`: `boldFontOpacity: .9` on a DM row's `UserNameWithEffects`.
const DM_BOLD_FONT_OPACITY: f32 = 0.9;

/// 181254 `eY`: `effectDisplayType: b || s || eo ? ANIMATED : PLAIN, loop: b`.
fn dm_name_display(
    selected: bool,
    hovered: bool,
    context_menu_open: bool,
) -> super::name_styles::Display {
    if hovered {
        super::name_styles::Display::Animated
    } else if selected || context_menu_open {
        super::name_styles::Display::AnimatedOnce
    } else {
        super::name_styles::Display::Font
    }
}

/// Module 181254: `eZ = (muted || ignored || blocked) && !(selected || hovered)`, `e$ = mentionCount > 0`.
#[cfg(test)]
pub(super) fn row_look(selected: bool, hovered: bool, mentions: bool, quiet: bool) -> RowLook {
    row_look_with_menu(selected, hovered, false, mentions, quiet)
}

/// Module 181254 `eY`: `ew.Q2` (`interactiveSelected_zln_tS`) applies for `s || eo` (`selected || context_menu_open`),
/// while `eZ` (`dimmed`) stays `(muted || ignored || blocked) && !(selected || hovered)`.
pub(super) fn row_look_with_menu(
    selected: bool,
    hovered: bool,
    context_menu_open: bool,
    mentions: bool,
    quiet: bool,
) -> RowLook {
    let dimmed = quiet && !(selected || hovered);
    let highlighted = mentions && !dimmed;
    let row = if hovered {
        "--interactive-text-hover"
    } else if selected || context_menu_open {
        "--text-default"
    } else {
        "--text-muted"
    };
    let text = if highlighted {
        "--text-strong"
    } else if dimmed {
        "--text-muted"
    } else {
        row
    };
    RowLook {
        row,
        text,
        pill: mentions,
        dimmed,
        highlighted,
    }
}

/// `unreadPill_zln_tS`: 4 x 8 in `--interactive-text-active`, `--radius-xs` on its right corners, 8px left of the
/// row (the list's edge), centred on the 44px item; at .3 for a muted row.
pub(super) fn unread_pill(dimmed: bool) -> AnyElement {
    div()
        .absolute()
        .left(px(1.))
        .top(px(18.))
        .w(px(4.))
        .h(px(8.))
        .rounded_r(px(4.))
        .bg(color("--interactive-text-active"))
        .when(dimmed, |pill| pill.opacity(0.3))
        .into_any_element()
}

/// Trailing icon of a DM row in the sidebar (`iconsContainer_zln_tS`, module 181254).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DmRightAccessory {
    None,
    Close,
    Blocked,
    Ignored,
    Pinned,
}

/// Resolves the trailing icon of a DM row (`181254` `eK ? eH() : eQ ? eF() : eY ? ez() : null`, with `.closeButton_zln_tS`
/// replacing it on hover).
pub(super) fn dm_right_accessory(
    hovered: bool,
    blocked: bool,
    ignored: bool,
    pinned: bool,
) -> DmRightAccessory {
    if hovered {
        DmRightAccessory::Close
    } else if blocked {
        DmRightAccessory::Blocked
    } else if ignored {
        DmRightAccessory::Ignored
    } else if pinned {
        DmRightAccessory::Pinned
    } else {
        DmRightAccessory::None
    }
}

#[cfg(test)]
mod tests {
    use super::super::name_styles::Display;
    use super::{
        DM_BOLD_FONT_OPACITY, DmRightAccessory, dm_name_display, dm_right_accessory,
        rail_icon_crop, row_look, row_look_with_menu,
    };

    /// `count` rows of 44px from y 0.
    fn column(count: u64) -> (Vec<dc_state::Id>, Vec<gpui::Bounds<gpui::Pixels>>) {
        let ids = (0..count).collect();
        let slots = (0..count)
            .map(|index| {
                gpui::Bounds::new(
                    gpui::point(gpui::px(0.), gpui::px(index as f32 * 44.)),
                    gpui::size(gpui::px(300.), gpui::px(44.)),
                )
            })
            .collect();
        (ids, slots)
    }

    #[test]
    fn only_rows_a_viewport_away_from_view_are_left_out() {
        let (ids, slots) = column(100);
        // Scrolled to 2200 (row 50, showing 2200..2640): rows touching 1760..3080, a view above and below, stay.
        let far = super::far_rows(&ids, &slots, &ids, gpui::px(2200.), gpui::px(440.));
        assert!(!far.contains_key(&50));
        assert!(!far.contains_key(&40), "a view above is kept");
        assert!(!far.contains_key(&70), "a view below is kept");
        assert!(far.contains_key(&38));
        assert!(far.contains_key(&71));
        assert_eq!(far.get(&0), Some(&gpui::px(44.)));
        assert_eq!(far.len(), 100 - (70 - 39 + 1));
    }

    #[test]
    fn a_row_that_moves_into_view_is_built() {
        let (previous, slots) = column(100);
        // Row 99 got a message and moved to the top while the list shows its top: it is built where it now is,
        // and a row never measured before is built too.
        let mut ids: Vec<dc_state::Id> = vec![99];
        ids.extend(0..99);
        ids.insert(1, 500);
        let far = super::far_rows(&previous, &slots, &ids, gpui::px(0.), gpui::px(440.));
        assert!(!far.contains_key(&99));
        assert!(!far.contains_key(&500));
        assert!(far.contains_key(&60));
    }

    #[test]
    fn dm_right_accessory_matches_hover_blocked_ignored_pinned_precedence() {
        assert_eq!(
            dm_right_accessory(false, false, false, false),
            DmRightAccessory::None
        );
        assert_eq!(
            dm_right_accessory(true, false, false, false),
            DmRightAccessory::Close
        );
        assert_eq!(
            dm_right_accessory(false, false, false, true),
            DmRightAccessory::Pinned
        );
        assert_eq!(
            dm_right_accessory(true, false, false, true),
            DmRightAccessory::Close
        );
        assert_eq!(
            dm_right_accessory(false, true, false, true),
            DmRightAccessory::Blocked
        );
        assert_eq!(
            dm_right_accessory(false, false, true, true),
            DmRightAccessory::Ignored
        );
        assert_eq!(
            dm_right_accessory(false, true, true, false),
            DmRightAccessory::Blocked
        );
        assert_eq!(
            dm_right_accessory(true, true, true, true),
            DmRightAccessory::Close
        );
    }

    #[test]
    fn dm_row_name_display_matches_official_states() {
        assert!((DM_BOLD_FONT_OPACITY - 0.9).abs() < f32::EPSILON);
        // Idle and unread at rest: `PLAIN` (`Display::Font`), no colour/stroke/glow effect.
        assert_eq!(dm_name_display(false, false, false), Display::Font);
        // Selected or DM context menu open (not hovered): `ANIMATED` with `loop: false` (`Display::AnimatedOnce`).
        assert_eq!(dm_name_display(true, false, false), Display::AnimatedOnce);
        assert_eq!(dm_name_display(false, false, true), Display::AnimatedOnce);
        assert_eq!(dm_name_display(true, false, true), Display::AnimatedOnce);
        // Hovered (alone or while selected / menu open): `ANIMATED` with `loop: true` (`Display::Animated`).
        assert_eq!(dm_name_display(false, true, false), Display::Animated);
        assert_eq!(dm_name_display(true, true, false), Display::Animated);
        assert_eq!(dm_name_display(false, true, true), Display::Animated);

        // `ew.Q2` on context-menu-open DM row (`s || eo`), while `dimmed` (`eZ`) only clears on `s || b`.
        let menu_look = row_look_with_menu(false, false, true, false, false);
        assert_eq!(
            (menu_look.row, menu_look.text),
            ("--text-default", "--text-default")
        );
        let muted_menu_look = row_look_with_menu(false, false, true, false, true);
        assert!(muted_menu_look.dimmed);
        assert_eq!(
            (muted_menu_look.row, muted_menu_look.text),
            ("--text-default", "--text-muted")
        );
    }

    #[test]
    fn an_unread_dm_row_is_highlighted_unless_muted_and_at_rest() {
        // Unread at rest: the pill and the strong name (a reported fault: the row only moved up).
        let look = row_look(false, false, true, false);
        assert!(look.pill && look.highlighted && !look.dimmed);
        assert_eq!((look.row, look.text), ("--text-muted", "--text-strong"));
        // Read at rest: muted text, no pill.
        let look = row_look(false, false, false, false);
        assert!(!look.pill && !look.highlighted);
        assert_eq!(look.text, "--text-muted");
        // Selected: `--text-default`; hovered: `--interactive-text-hover`, even when selected.
        assert_eq!(row_look(true, false, false, false).text, "--text-default");
        assert_eq!(
            row_look(true, true, false, false).text,
            "--interactive-text-hover"
        );
        assert_eq!(
            row_look(false, true, false, false).text,
            "--interactive-text-hover"
        );
        // Muted with mentions at rest: dimmed pill, no highlight; hovered it is a plain highlighted row again.
        let look = row_look(false, false, true, true);
        assert!(look.pill && look.dimmed && !look.highlighted);
        assert_eq!(look.text, "--text-muted");
        let look = row_look(false, true, true, true);
        assert!(!look.dimmed && look.highlighted);
        assert_eq!(look.text, "--text-strong");
    }

    #[test]
    fn the_home_button_shows_the_middle_of_a_48px_icon() {
        // A 96px asset drawn 48px wide: the 40px tile shows its middle 80px.
        assert_eq!(rail_icon_crop(96, 96), (8, 8, 80, 80));
        assert_eq!(rail_icon_crop(48, 48), (4, 4, 40, 40));
        assert_eq!(rail_icon_crop(1, 1), (0, 0, 1, 1));
    }

    #[test]
    fn active_now_derives_voice_and_presence_cards_or_empty_when_quiet() {
        let mut stores = dc_state::Stores::default();
        stores.dispatch(
            "READY",
            &serde_json::json!({
                "user": {"id": "1", "username": "me"},
                "users": [
                    {"id": "2", "username": "alice", "global_name": "Alice"},
                    {"id": "3", "username": "bob", "global_name": "Bob"},
                    {"id": "4", "username": "carol", "global_name": "Carol"}
                ],
                "relationships": [
                    {"id": "2", "type": 1},
                    {"id": "3", "type": 1},
                    {"id": "4", "type": 1}
                ],
                "guilds": [{
                    "id": "10",
                    "name": "Raid Squad",
                    "owner_id": "1",
                    "channels": [{"id": "100", "type": 2, "name": "Lounge"}],
                    "voice_states": []
                }]
            }),
        );
        // Online friends with no activity or voice fall back to empty Active Now state.
        assert!(
            dc_state::now_playing::feed(&stores, &[], dc_state::now_playing::Sort::Default, |_| {
                None
            })
            .parties
            .is_empty()
        );

        stores.dispatch(
            "PRESENCE_UPDATE",
            &serde_json::json!({
                "user": {"id": "2"},
                "status": "online",
                "activities": [{
                    "type": 2,
                    "name": "Spotify",
                    "details": "Clair de Lune",
                    "party": {"id": "spotify:session"},
                    "state": "Debussy; Jean"
                }]
            }),
        );
        stores.dispatch(
            "VOICE_STATE_UPDATE",
            &serde_json::json!({
                "guild_id": "10",
                "channel_id": "100",
                "user_id": "3",
                "session_id": "s3"
            }),
        );
        let cards =
            dc_state::now_playing::feed(&stores, &[], dc_state::now_playing::Sort::Default, |_| {
                None
            })
            .parties;
        assert_eq!(cards.len(), 2);
        // Voice friend first, then activity friend.
        assert_eq!(cards[0].priority, vec![3]);
        assert_eq!(cards[0].voice[0].guild, 10);
        assert_eq!(cards[0].voice[0].channel, 100);
        assert_eq!(cards[1].priority, vec![2]);
        let act = &cards[1].activities[0];
        assert_eq!(act.application.name, "Spotify");
        assert_eq!(act.value["details"], "Clair de Lune");
        assert_eq!(act.value["state"], "Debussy; Jean");
    }
}
