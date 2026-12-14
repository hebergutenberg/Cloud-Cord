//! The profile styles panel (`panel_BfN7RR`, 242 wide): the header with the profile select, the groups of tiles
//! (`group_Z5MObs`, `tile_HhFoZE`) that open the pickers, and the locked Nitro block with "Preview Nitro". In the
//! Nitro preview the same panel holds the try-it-out groups (module 927071 and the `premiumTryItOut` components).

use super::{Kind, Mode, Open, label, picker, servers, styles, text};
use crate::parity::Parity;
use crate::ui::settings::client_theme::solid;
use crate::ui::{Root, color, icon, name_styles};
use dc_state::User;
use gpui::{
    AnyElement, Context, Div, FontWeight, IntoElement, SharedString, Window, div, img,
    linear_color_stop, linear_gradient, prelude::*, px, rgba, svg,
};

/// Module 930349 (`ProfileCustomizationTile` `Y`/`A`): tile state flags (`disabled`, `hasError`, `showOverlayOnHover`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[allow(dead_code)]
pub(super) struct TileState {
    pub disabled: bool,
    pub has_error: bool,
    pub show_overlay_on_hover: bool,
}

/// Module 930349 (`kzUdSh`): `"Currently set to: {value}"` screen-reader label for a customization tile.
#[allow(dead_code)]
pub(super) fn customization_tile_a11y_label(current_value: &str) -> String {
    dc_intl::format("kzUdSh", &[("value", current_value.into())])
}

/// `tile_HhFoZE` (module 930349): a 12% grey rounded tile with inset 1px `--border-muted` ring.
pub(super) fn tile(id: impl Into<SharedString>, width: f32, height: f32) -> gpui::Stateful<Div> {
    customization_tile(id, width, height, None, TileState::default())
}

/// Module 930349 (`ProfileCustomizationTile` `A`): interactive customization tile supporting
/// `square` (100x100), `bar` (208x42), `full-height-bar` (208x100), error ring (`--input-border-error-default`),
/// disabled opacity (`0.5`), `kzUdSh` accessible label, and optional `--opacity-black-40` hover scrim.
pub(super) fn customization_tile(
    id: impl Into<SharedString>,
    width: f32,
    height: f32,
    current_value: Option<&str>,
    state: TileState,
) -> gpui::Stateful<Div> {
    let mut el = div()
        .id(id.into())
        .relative()
        .w(px(width))
        .h(px(height))
        .flex_none()
        .rounded(px(8.))
        .overflow_hidden()
        .border_1()
        .border_color(if state.has_error {
            color("--input-border-error-default")
        } else {
            color("--border-muted")
        })
        .bg(if state.has_error {
            color("--input-background-error-default")
        } else {
            color("--background-mod-subtle")
        })
        .when(state.disabled, |d| d.opacity(0.5))
        .when(!state.disabled, |d| {
            d.cursor_pointer()
                .hover(|style| style.bg(color("--background-mod-normal")))
        });
    if let Some(val) = current_value.filter(|s| !s.is_empty()) {
        el = el.aria_label(SharedString::from(customization_tile_a11y_label(val)));
    }
    if state.show_overlay_on_hover && !state.disabled {
        el = el.child(
            div()
                .absolute()
                .inset_0()
                .bg(rgba(0x00000000))
                .hover(|s| s.bg(color("--opacity-black-40"))),
        );
    }
    el
}

/// `overlayIcon_HhFoZE`: the white 24px plus that marks an empty tile.
pub(super) fn plus_badge() -> Div {
    // `overlayIcon_HhFoZE`: a white disc with the plus cut out of it.
    div().size(px(24.)).child(
        svg()
            .path("icons/plus_overlay.svg")
            .size(px(24.))
            .text_color(rgba(0xffffffff)),
    )
}

/// The "new" badge (`TextBadge` type new, primary) in `newBadgeHost_cuaHiV`.
fn new_pill() -> Div {
    div()
        .h(px(16.))
        .px(px(8.))
        .ml(px(4.))
        .rounded(px(8.))
        .bg(color("--brand-500"))
        .flex()
        .items_center()
        .text_size(px(12.))
        .line_height(px(16.))
        .font_weight(FontWeight(600.))
        .text_color(color("--white"))
        .child(dc_intl::tr("NEW"))
}

/// `profileSkeletonImage_ywx4Ps` of the capture: the skeleton profile behind an equipped effect or frame.
const SKELETON_PROFILE: &str = "https://cdn.discordapp.com/assets/content/6ccc97f30d0e11f23e116bb2534831ca573533a9dd726f5859ae527e82cdf37a.png";

fn group(title: &'static str) -> Div {
    div().flex().flex_col().gap(px(8.)).child(label(title))
}

impl Root {
    pub(super) fn profile_editor_panel(
        &mut self,
        user: &User,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(open) = self.profile_editor.as_ref() else {
            return div().into_any_element();
        };
        let mode = open.mode;
        let geometry = open.geometry;
        let body = match mode {
            Mode::Main => self.profile_editor_main_panel(user, cx),
            Mode::Nitro => self.profile_editor_nitro_panel(user, cx),
        };
        // `editingPanel_s3DB6Y`: the 240px inner panel between its borders (the start one from 1169px), padded under
        // the title bar below 785px. Explicit `.rounded_l(radius)` keeps the left outer corners curved in GPUI.
        let radius = if geometry.panel_over {
            0.
        } else {
            geometry.radius
        };
        let start_border = if geometry.panel_width > 241. { 1. } else { 0. };
        let edge_border = if geometry.tall && !geometry.panel_over {
            1.
        } else {
            0.
        };
        div()
            // Measured over the borders this element draws itself.
            .probe(
                "profile-editor-panel",
                [edge_border, 0., edge_border, start_border],
            )
            .w(px(geometry.panel_width))
            .h_full()
            .flex_none()
            .rounded_l(px(radius))
            .bg(solid("--background-surface-high"))
            .pt(px(geometry.system_bar))
            .relative()
            .when(geometry.panel_width > 241., |this| this.border_l_1())
            .when(geometry.tall && !geometry.panel_over, |this| {
                this.border_t_1().border_b_1()
            })
            .border_color(color("--border-normal"))
            .flex()
            .flex_col()
            .child(
                div()
                    .flex_1()
                    .min_h(px(0.))
                    .w_full()
                    .border_r_1()
                    .border_color(color("--border-subtle"))
                    .flex()
                    .flex_col()
                    .child(body),
            )
            .into_any_element()
    }

    /// `header_cuaHiV`: the profile select and the collapse button.
    fn profile_editor_header(&self, cx: &mut Context<Self>) -> AnyElement {
        let name = match self.profile_editor.as_ref().and_then(|open| open.guild) {
            None => dc_intl::tr("Main Profile").to_owned(),
            Some(guild) => self
                .stores
                .guilds
                .iter()
                .find(|known| known.id == guild)
                .map(|known| known.name.clone())
                .unwrap_or_default(),
        };
        let guild = self.profile_editor.as_ref().and_then(|open| open.guild);
        let leading = guild.map(|id| {
            let image = self.images.get(&format!("guild:{id}")).cloned();
            let tile = div()
                .size(px(24.))
                .flex_none()
                .rounded(px(4.))
                .overflow_hidden()
                .bg(color("--background-surface-highest"));
            match image {
                Some(image) => tile.child(img(image).size(px(24.))),
                None => tile,
            }
        });
        div()
            .h(px(49.))
            .flex_none()
            .px(px(8.))
            .pt(px(4.))
            .flex()
            .items_start()
            .child(
                // `container_VrghH6`: `flex: 1; min-width: 0`.
                div().flex_1().min_w(px(0.)).flex().child(
                    div()
                        .id("profile-editor-select")
                        .mt(px(4.))
                        .h(px(32.))
                        .pl(px(8.))
                        .pr(px(4.))
                        .rounded(px(8.))
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .cursor_pointer()
                        .hover(|style| style.bg(color("--background-mod-subtle")))
                        // `selectButton_VrghH6`: `max-width: 100%` inside the `flex: 1; min-width: 0` container, with
                        // the label clamped to one line (`lineClamp: 1`).
                        .max_w_full()
                        .min_w(px(80.))
                        .children(leading)
                        .child(div().flex_1().min_w(px(0.)).truncate().child(text(
                            name,
                            16.,
                            20.,
                            500.,
                            "--text-strong",
                        )))
                        .child(
                            div()
                                .flex_none()
                                .child(icon("chevron_down", 18., "--text-strong")),
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(open) = this.profile_editor.as_mut() {
                                open.select_open = !open.select_open;
                            }
                            cx.notify();
                        })),
                ),
            )
            .child(
                div()
                    .id("profile-editor-collapse")
                    .size(px(32.))
                    .mt(px(4.))
                    .when(
                        self.profile_editor
                            .as_ref()
                            .is_some_and(|open| open.geometry.panel_over),
                        |this| this.mr(px(36.)),
                    )
                    .rounded(px(8.))
                    .hover(|style| style.bg(color("--background-mod-subtle")))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_center()
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(open) = this.profile_editor.as_mut() {
                            open.panel_collapsed = !open.panel_collapsed;
                        }
                        cx.notify();
                    }))
                    .child(icon("profile_editor_collapse", 16., "--icon-subtle")),
            )
            .into_any_element()
    }

    fn profile_editor_main_panel(&mut self, user: &User, cx: &mut Context<Self>) -> AnyElement {
        let open = self.profile_editor.as_ref().expect("editor is open");
        let open_guild = open.guild;
        let avatar_image = self.profile_editor_avatar_image(user);
        let custom_avatar = (open.avatar_image.is_some()
            || matches!(open.pending.avatar, Some(None)))
        .then(|| avatar_image.clone())
        .flatten();
        let banner = self.profile_editor_banner_color(open, user);
        let effect = open
            .pending
            .profile_effect
            .unwrap_or(open.saved.equipped.profile_effect);
        let frame = open
            .pending
            .profile_frame
            .unwrap_or(open.saved.equipped.profile_frame);
        let premium = self.profile_editor_premium();
        let guild_mode = open.guild.is_some();
        let theme_pending = open
            .pending
            .theme_colors
            .flatten()
            .or(open.saved.theme_colors);
        let banner_image = open
            .banner_image
            .clone()
            .or_else(|| self.profile_editor_saved_banner());

        let nameplate =
            tile("profile-editor-tile-nameplate", 208., 42.)
                .child(self.nameplate_preview(user, 208., true))
                .child(div().absolute().right(px(8.)).top(px(9.)).child(
                    if user.nameplate.is_some() {
                        div()
                    } else {
                        plus_badge()
                    },
                ))
                .on_click(
                    cx.listener(|this, _, _, cx| this.profile_editor_pick(Kind::Nameplate, cx)),
                );
        let plain_avatar = div().relative().size(px(72.)).rounded_full().child(
            div()
                .size(px(72.))
                .rounded_full()
                .overflow_hidden()
                .children(
                    avatar_image
                        .clone()
                        .map(|image| img(image).size(px(72.)).rounded_full()),
                ),
        );
        // Module 487233's affordance on the tile of module 930349: `deleteButtonWrapper_HhFoZE` 4px from the top and
        // the end, shown on hover (`resetButton_HhFoZE`: always), an `sm` `overlay-secondary` icon button with the
        // trash (Remove) or retry (Reset to Default) icon and that tooltip.
        let affordance = self.profile_editor_avatar_affordance().map(|reset| {
            let (glyph, tip, label) = if reset {
                ("clips_retry", dc_intl::t("wgIPss"), dc_intl::t("Y0mxy1"))
            } else {
                ("clips_trash", dc_intl::t("N86XcP"), dc_intl::t("twB3fz"))
            };
            self.with_tip(
                "profile-editor-avatar-delete",
                crate::ui::tooltip::Tip::text(tip, crate::ui::tooltip::Side::Top),
                div()
                    .id("profile-editor-avatar-delete-button")
                    .aria_label(label)
                    .size(px(28.))
                    .rounded_full()
                    .bg(color("--control-overlay-secondary-background-default"))
                    .hover(|style| style.bg(color("--control-overlay-secondary-background-hover")))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon(glyph, 16., "--control-overlay-secondary-text-default"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        this.profile_editor_drop_avatar(cx);
                    })),
                cx,
            )
            .absolute()
            .top(px(4.))
            .right(px(4.))
            .when(!reset, |button| {
                button
                    .opacity(0.)
                    .group_hover("profile-editor-tile-avatar-group", |style| {
                        style.opacity(1.)
                    })
            })
        });
        let avatar_tile = tile("profile-editor-tile-avatar", 100., 100.)
            .group("profile-editor-tile-avatar-group")
            .flex()
            .items_center()
            .justify_center()
            .child(plain_avatar)
            .children(affordance)
            .on_click(cx.listener(|this, _, _, cx| {
                this.profile_editor_pick_image(super::upload::Target::Avatar, cx);
            }));
        // Module 999618 on tile 930349: avatar decoration reset/remove affordance (`pJsnPf`,
        // `2U4Bga`, `7v0T9P`, `HykynS`, `3Xph0/`, `SZPJG4`, `K77yQe`, `wgIPss`, `N86XcP`).
        let deco_affordance = self.profile_editor_decoration_affordance().map(|reset| {
            let (glyph, tip, label) = if reset {
                ("clips_retry", dc_intl::t("wgIPss"), dc_intl::t("pJsnPf"))
            } else {
                ("clips_trash", dc_intl::t("N86XcP"), dc_intl::t("2U4Bga"))
            };
            self.with_tip(
                "profile-editor-decoration-delete",
                crate::ui::tooltip::Tip::text(tip, crate::ui::tooltip::Side::Top),
                div()
                    .id("profile-editor-decoration-delete-button")
                    .aria_label(label)
                    .size(px(28.))
                    .rounded_full()
                    .bg(color("--control-overlay-secondary-background-default"))
                    .hover(|style| style.bg(color("--control-overlay-secondary-background-hover")))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon(glyph, 16., "--control-overlay-secondary-text-default"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        this.profile_editor_drop_decoration(cx);
                    })),
                cx,
            )
            .absolute()
            .top(px(4.))
            .right(px(4.))
            .when(!reset, |button| {
                button
                    .opacity(0.)
                    .group_hover("profile-editor-tile-decoration-group", |style| {
                        style.opacity(1.)
                    })
            })
        });
        let deco_a11y = if user.avatar_decoration.is_some() {
            dc_intl::t("HykynS")
        } else {
            dc_intl::t("3Xph0/")
        };
        let decoration_tile = tile("profile-editor-tile-decoration", 100., 100.)
            .group("profile-editor-tile-decoration-group")
            .aria_label(deco_a11y)
            .on_hover(self.avatar_hover("profile-editor-tile-decoration".to_owned(), cx))
            .flex()
            .items_center()
            .justify_center()
            .child(if user.avatar_decoration.is_some() {
                self.decorated_avatar_custom(
                    user,
                    crate::ui::member_avatars::AvatarOptions {
                        guild: open_guild,
                        status: crate::ui::member_avatars::HIDDEN_STATUS,
                        size: crate::ui::member_avatars::Size::PanelTile,
                        probe: false,
                        hovered: self.avatar_hovered("profile-editor-tile-decoration"),
                        only_animate_decoration_on_hover: true,
                        typing: false,
                        avatar_override: custom_avatar,
                        decoration_override: Some(user.avatar_decoration.as_deref()),
                        speaking_ring: None,
                        tile_scope: "pedit-panel",
                    },
                    cx,
                )
                .into_any_element()
            } else {
                // `emptyPreview_-9W-th`: the avatar dimmed to gray inside a dotted ring 8px outside it.
                div()
                    .relative()
                    .size(px(72.))
                    .rounded_full()
                    .bg(rgba(0x46494fff))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        svg()
                            .path("icons/sb_discord.svg")
                            .size(px(44.))
                            .text_color(rgba(0x6f7073ff)),
                    )
                    .child(
                        div()
                            .absolute()
                            .top(px(-8.))
                            .left(px(-8.))
                            .size(px(88.))
                            .rounded_full()
                            .border_2()
                            .border_dashed()
                            .border_color(rgba(0x97979f33)),
                    )
                    .into_any_element()
            })
            .children(user.avatar_decoration.is_none().then(|| {
                div()
                    .absolute()
                    .top(px(38.))
                    .left(px(38.))
                    .child(plus_badge())
            }))
            .children(deco_affordance)
            .on_click(cx.listener(|this, _, _, cx| this.profile_editor_pick(Kind::Decoration, cx)));
        let banner_tile = tile("profile-editor-tile-banner", 208., 42.)
            .bg(rgba((banner << 8) | 0xff))
            .child(self.anchor_probe("profile-editor-tile-banner"))
            .on_click(cx.listener(|this, _, _, cx| {
                this.profile_editor_open_banner_color(cx);
            }));
        // `profilePreviewContainer_ywx4Ps` / `_3nEv4C`: the skeleton profile picture, 60x88 pinned to the tile's bottom
        // for an effect and 60x60 with a dotted outline for a frame.
        let skeleton = self.shop_img(SKELETON_PROFILE);
        let effect_tile = tile("profile-editor-tile-effect", 100., 100.)
            .child(
                div()
                    .absolute()
                    .left(px(20.))
                    .top(px(12.))
                    .w(px(60.))
                    .h(px(88.))
                    .rounded(px(4.))
                    .bg(solid("--background-base-low"))
                    .overflow_hidden()
                    .children(
                        skeleton
                            .clone()
                            .map(|image| img(image).size_full().object_fit(gpui::ObjectFit::Cover)),
                    )
                    .children(self.profile_editor_art(effect, Kind::Effect, 60., 88.)),
            )
            .children(effect.is_none().then(|| {
                div()
                    .absolute()
                    .top(px(38.))
                    .left(px(38.))
                    .child(plus_badge())
            }))
            .on_click(cx.listener(|this, _, _, cx| this.profile_editor_pick(Kind::Effect, cx)));
        let frame_tile = tile("profile-editor-tile-frame", 100., 100.)
            .child(
                div()
                    .absolute()
                    .left(px(20.))
                    .top(px(20.))
                    .size(px(60.))
                    .rounded(px(4.))
                    .bg(solid("--background-base-low"))
                    .overflow_hidden()
                    .children(
                        skeleton
                            .map(|image| img(image).size_full().object_fit(gpui::ObjectFit::Cover)),
                    )
                    .children(self.profile_editor_art(frame, Kind::Frame, 60., 60.)),
            )
            .children(frame.is_none().then(|| {
                div()
                    .absolute()
                    .left(px(20.))
                    .top(px(20.))
                    .size(px(60.))
                    .rounded(px(4.))
                    .border_2()
                    .border_dashed()
                    .border_color(rgba(0x97979f33))
            }))
            .children(frame.is_none().then(|| {
                div()
                    .absolute()
                    .top(px(38.))
                    .left(px(38.))
                    .child(plus_badge())
            }))
            .on_click(cx.listener(|this, _, _, cx| this.profile_editor_pick(Kind::Frame, cx)));

        // `h = m && !p` of module 927071: a server profile without Nitro shows its groups locked.
        let locked = guild_mode && !premium;
        let nitro_groups = premium || guild_mode;
        let display_styles = user.display_name_styles.as_deref().cloned();
        // `nH` of module 927071: the styled name in `heading-xl/semibold`, or the plain name muted
        // (`previewTextUnstyled_ewY9mf`); `nY`'s affordance is the add badge while no style is set.
        let unstyled = display_styles.is_none();
        let name_bar = tile("profile-editor-tile-name-style", 208., 42.)
            .flex()
            .items_center()
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .px(px(8.))
                    .flex()
                    .justify_center()
                    .overflow_hidden()
                    .text_size(px(20.))
                    .line_height(px(24.))
                    .font_weight(FontWeight(600.))
                    .text_color(color(if unstyled {
                        "--text-muted"
                    } else {
                        "--text-default"
                    }))
                    .child(name_styles::name(
                        "profile-editor-tile-name-style",
                        user.display_name().to_owned(),
                        display_styles.as_ref(),
                        name_styles::Display::Animated,
                    )),
            )
            .children(unstyled.then(|| div().flex_none().mr(px(8.)).child(plus_badge())))
            .on_click(cx.listener(|this, _, _, cx| this.profile_editor_open_styles(cx)));
        // `iC` / `iy` of module 927071: the theme's two colours as a top-to-bottom gradient with a swatch at each end
        // (`gradient_Z2TFt5`, `swatchOuter_Z2TFt5` 32px, `swatchInner_Z2TFt5` 16px with a 2px white border and 2px
        // padding).
        let theme_colors = theme_pending.unwrap_or([banner, banner]);
        let swatch = |value: u32| {
            div()
                .size(px(32.))
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .size(px(24.))
                        .rounded(px(8.))
                        .border_2()
                        .border_color(color("--white"))
                        .bg(rgba((value << 8) | 0xff)),
                )
        };
        let theme_tile = tile("profile-editor-tile-theme", 100., 100.)
            .bg(linear_gradient(
                180.,
                linear_color_stop(rgba((theme_colors[0] << 8) | 0xff), 0.),
                linear_color_stop(rgba((theme_colors[1] << 8) | 0xff), 1.),
            ))
            .flex()
            .flex_col()
            .items_center()
            .justify_between()
            .child(swatch(theme_colors[0]))
            .child(swatch(theme_colors[1]))
            .when(
                super::super::plugin_hooks::fake_profile_themes::enabled_nitro_first().is_some(),
                |this| {
                    this.child(
                        div()
                            .id("fake-profile-themes-copy-tile")
                            .px(px(6.))
                            .py(px(2.))
                            .rounded(px(4.))
                            .bg(rgba(0x0000_00aa))
                            .text_size(px(10.))
                            .font_weight(FontWeight(700.))
                            .text_color(color("--white"))
                            .child("Copy 3y3")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.fake_profile_themes_copy_from_editor(theme_colors, cx);
                            })),
                    )
                },
            );

        // `nG`: the banner over the profile's colour; the add badge while there is no picture.
        let banner_picture = tile("profile-editor-tile-banner-image", 100., 100.)
            .bg(rgba((banner << 8) | 0xff))
            .flex()
            .items_center()
            .justify_center()
            .children(banner_image.clone().map(|image| {
                img(image)
                    .w(px(100.))
                    .h(px(100.))
                    .object_fit(gpui::ObjectFit::Cover)
            }))
            .children(banner_image.is_none().then(plus_badge))
            .on_click(cx.listener(|this, _, _, cx| {
                this.profile_editor_pick_image(super::upload::Target::Banner, cx);
            }));
        // `ly`: the NEW badge until `DISPLAY_NAME_STYLES_FLYWHEEL_NEW_BADGE_PROFILE_PAGE` is dismissed (opening the
        // styles takes that action); not on a disabled group.
        let new_styles = !locked
            && !self
                .stores
                .content_dismissed(super::NAME_STYLES_NEW_CONTENT);
        let section = |heading: Div, content: Div, locked: bool| {
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(heading)
                .child(servers::locked(content, locked))
        };
        let mut groups = div().flex().flex_col().gap(px(24.));
        if guild_mode {
            let intro = self.profile_editor_server_intro(premium, cx);
            groups = groups.child(div().when(!premium, |this| this.mb(px(-12.))).child(intro));
        }
        groups = groups
            .child(section(
                servers::group_label(dc_intl::tr("Nameplate"), locked),
                div().child(nameplate),
                locked,
            ))
            .child(section(
                servers::group_label(dc_intl::tr("Avatar & Decoration"), locked),
                div()
                    .flex()
                    .gap(px(8.))
                    .child(avatar_tile)
                    .child(decoration_tile),
                locked,
            ))
            // Not in the pinned client: Decor's tile (`plugin_hooks/decor.rs`).
            .children(self.decor_profile_section(guild_mode, cx));
        if nitro_groups {
            groups = groups
                .child(section(
                    servers::nitro_label(dc_intl::tr("Display Name Style"), locked)
                        .children(new_styles.then(new_pill)),
                    div().child(name_bar),
                    locked,
                ))
                .child(section(
                    servers::nitro_label(dc_intl::tr("Theme & Banner"), locked),
                    div()
                        .flex()
                        .gap(px(8.))
                        .child(theme_tile)
                        .child(banner_picture),
                    locked,
                ));
        } else {
            groups = groups.child(group("Banner Color").child(banner_tile));
        }
        groups = groups
            .child(section(
                servers::group_label(dc_intl::tr("Profile Effect & Frame"), locked),
                div()
                    .flex()
                    .gap(px(8.))
                    .child(effect_tile)
                    .child(frame_tile),
                locked,
            ))
            .children(self.profile_sets_panel_section(open_guild, cx));

        let scroller = div()
            .id("profile-editor-panel-scroll")
            .flex_1()
            .min_h(px(0.))
            .overflow_y_scroll()
            .p(px(16.))
            .child(groups);
        let nitro_block = (!premium && !guild_mode).then(|| self.profile_editor_nitro_block(cx));
        div()
            .flex_1()
            .min_h(px(0.))
            .flex()
            .flex_col()
            .child(self.profile_editor_header(cx))
            .child(scroller)
            .children(nitro_block)
            .into_any_element()
    }

    /// `premiumTryItOutSection_cuaHiV`: the lock, the pitch and the Preview Nitro button.
    fn profile_editor_nitro_block(&self, cx: &mut Context<Self>) -> AnyElement {
        let bl = self.profile_editor.as_ref().map_or(0., |open| {
            if open.geometry.panel_over {
                0.
            } else {
                (open.geometry.radius - 1.).max(0.)
            }
        });
        div()
            .relative()
            .flex_none()
            .rounded_bl(px(bl))
            .px(px(16.))
            .pt(px(22.))
            .pb(px(20.))
            .bg(linear_gradient(
                90.,
                linear_color_stop(rgba(0x402448ff), 0.),
                linear_color_stop(rgba(0x282151ff), 1.),
            ))
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .absolute()
                    .top(px(-14.))
                    .left(px(106.))
                    .size(px(28.))
                    .rounded_full()
                    .bg(color("--background-surface-highest"))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon("channel_lock", 16., "--icon-subtle")),
            )
            .child(
                div()
                    .text_size(px(16.))
                    .line_height(px(20.))
                    .text_color(color("--text-default"))
                    .child("Level up your look, only with ")
                    .child(
                        div()
                            .id("profile-editor-nitro-link")
                            .cursor_pointer()
                            .text_color(color("--text-link"))
                            .child(dc_intl::tr("Nitro"))
                            .on_click(cx.listener(|this, _, _, cx| this.open_nitro(cx))),
                    ),
            )
            .child(
                div()
                    .id("profile-editor-preview-nitro")
                    .h(px(32.))
                    .rounded(px(8.))
                    .bg(color("--control-primary-background-default"))
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(4.))
                    .cursor_pointer()
                    .child(icon(
                        "settings_nitro",
                        16.,
                        "--control-primary-text-default",
                    ))
                    .child(text(
                        dc_intl::tr("Preview Nitro"),
                        14.,
                        18.,
                        500.,
                        "--control-primary-text-default",
                    ))
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(open) = this.profile_editor.as_mut() {
                            open.mode = Mode::Nitro;
                            open.tab = super::Tab::Activity;
                            open.trying.start();
                        }
                        cx.notify();
                    })),
            )
            .into_any_element()
    }

    /// The Nitro preview panel: back arrow, the pitch, Surprise Me! and the four try-it-out groups.
    fn profile_editor_nitro_panel(&mut self, user: &User, cx: &mut Context<Self>) -> AnyElement {
        let open = self.profile_editor.as_ref().expect("editor is open");
        let trying = &open.trying;
        let shown = trying.styles.clone();
        let theme = trying.theme_colors();
        let header = div()
            .h(px(49.))
            .flex_none()
            .px(px(8.))
            .pt(px(4.))
            .flex()
            .items_center()
            .gap(px(8.))
            .child(
                // `backButtonWrapper_F5GIU2`: a 32px icon button with a 16px arrow, 8px left of the 16px gutter.
                div()
                    .id("profile-editor-nitro-back")
                    .size(px(32.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .child(icon("shop_arrow_left", 16., "--icon-default"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(open) = this.profile_editor.as_mut() {
                            open.mode = Mode::Main;
                            open.tab = super::Tab::Board;
                        }
                        cx.notify();
                    })),
            )
            .child(text(
                dc_intl::tr("Preview Nitro"),
                16.,
                20.,
                500.,
                "--text-default",
            ));
        let name_preview = tile("profile-editor-try-name", 208., 42.)
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .text_size(px(24.))
                    .line_height(px(32.))
                    .font_weight(FontWeight(600.))
                    .text_color(color("--text-default"))
                    .child(name_styles::name(
                        "profile-editor-try-name",
                        user.display_name().to_owned(),
                        shown.as_ref(),
                        name_styles::Display::Animated,
                    )),
            )
            .on_click(cx.listener(|this, _, _, cx| this.profile_editor_open_styles(cx)));
        let swatch = |value: u32, top: bool| {
            div()
                .absolute()
                .left(px(88.))
                .top(px(if top { 0. } else { 68. }))
                .size(px(32.))
                .rounded(px(8.))
                .border_2()
                .border_color(rgba(0xffffffff))
                .child(
                    div()
                        .size_full()
                        .rounded(px(6.))
                        .bg(rgba((value << 8) | 0xff)),
                )
        };
        let theme_tile = div()
            .id("profile-editor-try-theme")
            .relative()
            .w(px(208.))
            .h(px(100.))
            .rounded(px(8.))
            .overflow_hidden()
            .bg(linear_gradient(
                180.,
                linear_color_stop(rgba((theme[0] << 8) | 0xff), 0.),
                linear_color_stop(rgba((theme[1] << 8) | 0xff), 1.),
            ))
            .child(swatch(theme[0], true))
            .child(swatch(theme[1], false));
        let banner_tile = tile("profile-editor-try-banner", 208., 100.)
            .children(self.profile_editor_preset_banner().map(|image| {
                img(image)
                    .w(px(208.))
                    .h(px(100.))
                    .object_fit(gpui::ObjectFit::Cover)
            }))
            .child(div().absolute().inset_0().bg(rgba(0x00000066)));
        let avatar = self.profile_editor_avatar_image(user);
        let animated = tile("profile-editor-try-avatar", 208., 100.)
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .size(px(72.))
                    .rounded_full()
                    .overflow_hidden()
                    .children(avatar.map(|image| img(image).size(px(72.)).rounded_full())),
            );
        let surprise = div()
            .id("profile-editor-surprise")
            .h(px(32.))
            .rounded(px(8.))
            .bg(color("--control-secondary-background-default"))
            .flex()
            .items_center()
            .justify_center()
            .gap(px(4.))
            .cursor_pointer()
            .hover(|style| style.bg(color("--control-secondary-background-hover")))
            .child(
                gpui::svg()
                    .path("icons/profile_editor_dice.svg")
                    .size(px(16.))
                    .text_color(color("--control-secondary-text-default")),
            )
            .child(text(
                dc_intl::tr("Surprise Me!"),
                14.,
                18.,
                500.,
                "--control-secondary-text-default",
            ))
            .on_click(cx.listener(|this, _, _, cx| this.profile_editor_surprise(cx)));
        let body = div()
            .id("profile-editor-nitro-scroll")
            .flex_1()
            .min_h(px(0.))
            .overflow_y_scroll()
            .p(px(16.))
            .pt(px(8.))
            .flex()
            .flex_col()
            .gap(px(24.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        div()
                            .w(px(208.))
                            .text_size(px(14.))
                            .line_height(px(18.))
                            .text_color(color("--text-default"))
                            .child(dc_intl::tr(
                                "You're previewing what your profile could look like with Nitro",
                            )),
                    )
                    .child(surprise),
            )
            .child(group("Display Name Style").child(name_preview))
            .child(group("Profile Theme").child(theme_tile))
            .child(group("Profile Banner").child(banner_tile))
            .child(group("Animated Avatar").child(animated));
        div()
            .flex_1()
            .min_h(px(0.))
            .flex()
            .flex_col()
            .child(header)
            .child(body)
            .into_any_element()
    }

    pub(super) fn profile_editor_pick(&mut self, kind: Kind, cx: &mut Context<Self>) {
        let current = self.profile_editor.as_ref().map(|open| match kind {
            Kind::Nameplate => open.pending.nameplate.unwrap_or(
                self.stores
                    .current_user
                    .as_ref()
                    .and_then(|user| user.nameplate.as_ref().map(|plate| plate.sku_id)),
            ),
            Kind::Decoration => open.pending.avatar_decoration.unwrap_or_else(|| {
                let me = self.stores.current_user.as_ref()?;
                let member_deco = open.guild.and_then(|guild_id| {
                    self.stores
                        .members
                        .get(guild_id, me.id)
                        .and_then(|member| member.avatar_decoration.as_ref())
                });
                member_deco
                    .or(me.avatar_decoration.as_deref())
                    .map(|d| d.sku_id)
            }),
            Kind::Effect => open
                .pending
                .profile_effect
                .unwrap_or(open.saved.equipped.profile_effect),
            Kind::Frame => open
                .pending
                .profile_frame
                .unwrap_or(open.saved.equipped.profile_frame),
        });
        if let Some(open) = self.profile_editor.as_mut() {
            open.picker = Some(picker::State::new(kind, current.flatten()));
        }
        cx.notify();
    }

    pub(super) fn profile_editor_open_banner_color(&mut self, cx: &mut Context<Self>) {
        let initial = self
            .profile_editor
            .as_ref()
            .zip(self.stores.current_user.as_ref())
            .map(|(open, user)| self.profile_editor_banner_color(open, user))
            .unwrap_or(0x5c64f4);
        if let Some(open) = self.profile_editor.as_mut() {
            open.banner_color = Some(super::colour::State::new(
                super::colour::Target::Banner,
                initial,
                cx,
            ));
        }
        cx.notify();
    }

    pub(super) fn profile_editor_open_styles(&mut self, cx: &mut Context<Self>) {
        // `ly`'s `onOpen`: the NEW badge's content is dismissed with `TAKE_ACTION`.
        if self
            .profile_editor
            .as_ref()
            .is_some_and(|open| open.mode == Mode::Main)
        {
            self.dismiss_profile_content(super::NAME_STYLES_NEW_CONTENT);
        }
        let user = self.stores.current_user.clone().unwrap_or_default();
        if let Some(open) = self.profile_editor.as_mut() {
            let start = open
                .trying
                .styles
                .clone()
                .or_else(|| user.display_name_styles.as_deref().cloned());
            open.styles = Some(styles::State::new(start));
        }
        cx.notify();
    }

    fn profile_editor_surprise(&mut self, cx: &mut Context<Self>) {
        if let Some(open) = self.profile_editor.as_mut() {
            open.trying.surprise();
        }
        cx.notify();
    }
    /// The banner colour the profile shows: the pending choice, the saved accent/theme colour,
    /// or the avatar's extracted dominant colour (matching `dm_profile::profile_banner_fill`).
    pub(super) fn profile_editor_banner_color(&self, open: &Open, user: &User) -> u32 {
        banner_color_with_fallback(open, self.avatar_palette_pair(user).map(|[first, _]| first))
    }
}

/// The banner colour the profile shows: the pending choice, the saved accent/theme colour, or `fallback`
/// (module 927071 suggests a colour from the avatar when none is set).
pub(super) fn banner_color_with_fallback(open: &Open, fallback: Option<u32>) -> u32 {
    open.pending
        .accent_color
        .flatten()
        .or(open.saved.accent_color)
        .or_else(|| {
            open.pending
                .theme_colors
                .flatten()
                .or(open.saved.theme_colors)
                .map(|pair| pair[0])
        })
        .or(fallback)
        .unwrap_or(0x5c64f4)
}

#[cfg(test)]
mod tests {
    use super::{TileState, customization_tile_a11y_label};

    #[test]
    fn profile_customization_tile_930349_copy_and_state() {
        for k in ["N86XcP", "wgIPss", "kzUdSh"] {
            assert!(dc_intl::has_key(k), "missing 930349 key {k}");
        }
        let label = customization_tile_a11y_label("Sakura");
        assert!(label.contains("Sakura"), "got {label}");
        assert_eq!(
            TileState::default(),
            TileState {
                disabled: false,
                has_error: false,
                show_overlay_on_hover: false,
            }
        );
    }
}
