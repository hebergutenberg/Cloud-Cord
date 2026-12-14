//! The user profile popout: `outer_P1YEjQ`, header `header_NOlkhE`, body `body_NOlkhE`, footer `footer_NOlkhE`.
//! Measured in `design/dom/channel/profile-popout-darker-cozy.json` (this client's own popout). The banner falls back
//! to the avatar palette (`crate::palette`), as module 515718 does.

use super::motion::{PopKind, PopSide, Popout as _};
use super::{Root, avatar_source, color, icon};
use crate::net::Request;
use dc_state::{Id, User};
use gpui::{
    AnyElement, BoxShadow, Context, Focusable, FontWeight, Hsla, IntoElement, Pixels, Point, Rgba,
    SharedString, anchored, canvas, deferred, div, hsla, img, linear_color_stop, linear_gradient,
    point, prelude::*, px, svg,
};

pub(crate) struct Popout {
    pub user: Id,
    /// The clicked avatar or name, in window coordinates.
    pub anchor: gpui::Bounds<Pixels>,
    /// Members in the member list open their popout to the left; messages open it to the right.
    pub left: bool,
    /// "Message @name" on someone else's popout.
    pub message: Option<super::profile_other::PopoutMessage>,
    /// The space between the trigger and a popout opened to its right: `Popout`'s default 8, or the 14 a row of a
    /// role mention's member list asks for (module 593284 `P`).
    pub gap: f32,
    /// The prompt of the status bubble, drawn once per open (module 645507, `useMemo`).
    pub prompt: &'static str,
    pub scroll: gpui::ScrollHandle,
}

pub(super) fn profile_key(user: Id) -> String {
    format!("profile:{user}")
}

/// `getBadges` of the display profile (module 527212): the account's badges, then the server profile's
/// (`guild_badges`, which module 851767 keeps with the guild member profile) when that server is the one in view.
pub(super) fn display_badges(
    body: &serde_json::Value,
    guild: Option<Id>,
) -> Vec<&serde_json::Value> {
    let server = guild.is_some_and(|guild| {
        body["guild_member_profile"]["guild_id"].as_str() == Some(guild.to_string().as_str())
    });
    let own = body["badges"].as_array().into_iter().flatten();
    let scoped = body["guild_badges"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(move |_| server);
    own.chain(scoped)
        .filter(|badge| {
            badge["id"]
                .as_str()
                .is_none_or(|id| !super::plugin_hooks::questify::hides_profile_badge(id))
        })
        .collect()
}

impl Root {
    /// A clickable avatar or name that opens the popout beside itself.
    pub(super) fn profile_trigger(
        &self,
        key: String,
        user: Id,
        target: impl IntoElement,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.profile_trigger_side(key, user, target, false, cx)
    }

    pub(super) fn profile_trigger_side(
        &self,
        key: String,
        user: Id,
        target: impl IntoElement,
        left: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let anchors = self.tip_anchors.clone();
        let stored = SharedString::from(key.clone());
        let lookup = stored.clone();
        let trigger = div()
            .id(SharedString::from(format!("profile-trigger-{key}")))
            .relative()
            .cursor_pointer();
        // The member list is one tab stop whose rows the arrows, Home and End move between (`useListNavigator`,
        // 36544): its first row takes the tab stop.
        let trigger = if left {
            let handle = self.stop(&format!("member-row-{key}"), cx);
            let first = self.join("members", super::keyboard::Nav::List, &handle);
            let ringed = self.keyboard_mode() && self.keys.stops.has_focus(&handle);
            // Where Shift+F10 puts the member's menu (`keyboard/context_key.rs`).
            let trigger = trigger.child(self.anchor_probe(format!("stop-{key}")));
            let trigger =
                super::keyboard::tab_stop(trigger, &handle, first && self.modal_open() == 0);
            if ringed {
                trigger.child(super::keyboard::hollow_ring(4.))
            } else {
                trigger
            }
        } else {
            trigger
        };
        trigger
            .on_mouse_up(
                gpui::MouseButton::Right,
                cx.listener(move |this, event: &gpui::MouseUpEvent, _, cx| {
                    let guild = this.guild;
                    this.open_context_menu(
                        super::context_menu::Target::User { user, guild },
                        event.position,
                        cx,
                    );
                    cx.stop_propagation();
                }),
            )
            .child(target)
            .child(
                canvas(
                    move |bounds, _, _| {
                        anchors.borrow_mut().insert(stored.clone(), bounds);
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                let anchor = this.tip_anchors.borrow().get(&lookup).copied();
                if let Some(anchor) = anchor {
                    this.open_profile(user, anchor, left, cx);
                    // `disableAutoFocus: false`: someone else's popout puts the caret in "Message @name".
                    if let Some(message) = this
                        .profile
                        .as_ref()
                        .and_then(|popout| popout.message.as_ref())
                    {
                        let handle = message.editor.read(cx).focus_handle(cx);
                        window.focus(&handle, cx);
                    }
                }
            }))
            .into_any_element()
    }

    pub(super) fn open_profile(
        &mut self,
        user: Id,
        anchor: gpui::Bounds<Pixels>,
        left: bool,
        cx: &mut Context<Self>,
    ) {
        // Not in the pinned client: AlwaysExpandProfiles (Equicord `src/equicordplugins/alwaysExpandProfiles`) opens
        // the full profile in place of the popout (the popout's `openUserProfileModal` is called at once).
        if crate::plugin_on!("AlwaysExpandProfiles") {
            self.open_full_profile_modal(user, cx);
            return;
        }
        let me = self.stores.current_user.as_ref().map(|current| current.id);
        let other = Some(user) != me;
        self.clear_profile_popout();
        self.close_competing_popouts(super::keyboard::Layer::Profile);
        let mut route = format!(
            "/users/{user}/profile?type=popout&with_mutual_guilds={other}&with_mutual_friends={other}&with_mutual_friends_count=false"
        );
        if let Some(guild) = self.guild {
            route.push_str(&format!("&guild_id={guild}"));
        }
        let _ = self.requests.send(Request::Fetch {
            key: profile_key(user),
            route,
        });
        let message = other.then(|| self.popout_message(user, cx));
        self.profile = Some(Popout {
            user,
            anchor,
            left,
            message,
            gap: 8.,
            prompt: super::profile_editor::random_prompt(),
            scroll: gpui::ScrollHandle::new(),
        });
        self.link_popout(super::keyboard::Layer::Profile);
        if self.popout_parent(super::keyboard::Layer::Profile)
            == Some(super::keyboard::Layer::RolePopout)
            && let Some(popout) = self.profile.as_mut()
        {
            popout.gap = 14.;
        }
        self.request_profile_images(user);
        self.prefetch_known_wishlist(user);
        cx.notify();
    }

    fn profile_user(&self, user: Id) -> User {
        self.stores
            .users
            .get(&user)
            .cloned()
            .or_else(|| {
                self.stores
                    .current_user
                    .clone()
                    .filter(|current| current.id == user)
            })
            .unwrap_or_default()
    }

    /// The banner's fill (module 915614), as `dm_profile::profile_banner_fill` reads it.
    pub(super) fn banner_color(&self, user: &User) -> Rgba {
        self.profile_banner_fill(user, self.guild)
    }

    /// One line per fetched profile badge: whether its picture was asked for, arrived, or failed (harness `badge state`).
    #[cfg(feature = "capture")]
    pub(crate) fn badge_state_line(&self) -> String {
        let errors = crate::net::IMAGE_ERRORS.lock().ok();
        let mut out = Vec::new();
        for (key, body) in &self.fetched {
            if !key.starts_with("profile:") {
                continue;
            }
            for badge in display_badges(body, self.guild) {
                let Some(icon) = badge["icon"].as_str() else {
                    continue;
                };
                let image = format!("badge:{icon}");
                out.push(format!(
                    "{key} {} {icon} requested={} bytes={} retries={} error={:?}",
                    badge["id"].as_str().unwrap_or("?"),
                    self.requested.contains(&image),
                    self.images
                        .get(&image)
                        .map_or(0, |image| image.bytes().len()),
                    self.image_failures(&image),
                    errors.as_ref().and_then(|errors| errors.get(&image)),
                ));
            }
        }
        let failed = errors.as_ref().map_or(0, |errors| errors.len());
        let sample: Vec<String> = errors
            .iter()
            .flat_map(|errors| errors.iter())
            .take(6)
            .map(|(key, error)| format!("{key}: {error}"))
            .collect();
        out.push(format!(
            "failed_total={failed} fetch_permits_free={} sample={sample:?}",
            crate::net::image_permits_free()
        ));
        out.join(" | ")
    }

    /// Badge icons a fetched profile names, plus immediate user/guild avatars.
    pub(super) fn request_profile_images(&mut self, user: Id) {
        let known = self.profile_user(user);
        if known.id != 0 {
            let (avatar_key, avatar_url) = avatar_source(&known);
            self.request_image(avatar_key, avatar_url);
            let (guild_key, guild_url) = self.guild_avatar_source(&known);
            self.request_image(guild_key, guild_url);
            if let Some(url) = known.tag.as_ref().and_then(|tag| tag.badge_url()) {
                self.request_image(url.clone(), url);
            }
            let decorations: Vec<(String, String)> = [self.guild, None]
                .into_iter()
                .filter_map(|guild| self.equipped_decoration_in(&known, guild))
                .flat_map(|deco| {
                    [
                        (
                            super::member_avatars::decoration_static_key(deco),
                            deco.static_url(),
                        ),
                        (
                            super::member_avatars::decoration_animated_key(deco),
                            deco.animated_url(),
                        ),
                    ]
                })
                .collect();
            for (key, url) in decorations {
                self.request_image(key, url);
            }
        }
        let Some(body) = self.fetched.get(&profile_key(user)) else {
            return;
        };
        let badges = display_badges(body, self.guild);
        let has_badges = !badges.is_empty();
        let wanted: Vec<(String, String)> = badges
            .into_iter()
            .filter_map(|badge| badge["icon"].as_str())
            .map(|icon_hash| {
                (
                    format!("badge:{icon_hash}"),
                    super::cdn::badge_icon(icon_hash),
                )
            })
            .collect();
        let mutuals: Vec<(String, String)> = body["mutual_friends"]
            .as_array()
            .into_iter()
            .flatten()
            .take(3)
            .filter_map(super::dm_profile::mutual_user)
            .map(|user| super::avatar_source(&user))
            .collect();
        let mutual_guilds: Vec<(String, String)> = body["mutual_guilds"]
            .as_array()
            .into_iter()
            .flatten()
            .take(3)
            .filter_map(|guild| guild["id"].as_str()?.parse::<Id>().ok())
            .filter_map(|gid| {
                let guild = self.stores.guild(gid)?;
                let hash = guild.icon.as_deref()?;
                Some((format!("guild:{gid}"), super::guild_icon_url(gid, hash)))
            })
            .collect();
        let animate_emojis = self.pref_on("animate_emojis", true);
        let mut bio_emoji: Vec<(String, String)> = Vec::new();
        for bio_text in [
            body["user_profile"]["bio"].as_str(),
            body["guild_member_profile"]["bio"].as_str(),
        ]
        .into_iter()
        .flatten()
        {
            for block in dc_markdown::parse(bio_text) {
                for span in super::block_spans(&block) {
                    match &span.kind {
                        dc_markdown::Kind::Unicode => {
                            if let Some(file) = dc_tokens::emoji_file(&span.text) {
                                bio_emoji.push((
                                    format!("emoji:{}", span.text),
                                    format!("{}/assets/{file}", dc_proto::pin::WEBAPP_ORIGIN),
                                ));
                            }
                        }
                        dc_markdown::Kind::Emoji { id, animated, .. }
                            if *animated && animate_emojis =>
                        {
                            bio_emoji.push((
                                format!("custom-animated:{id}"),
                                format!(
                                    "https://cdn.discordapp.com/emojis/{id}.webp?size=96&animated=true"
                                ),
                            ));
                        }
                        dc_markdown::Kind::Emoji { id, .. } => {
                            bio_emoji.push((
                                format!("custom:{id}"),
                                format!("https://cdn.discordapp.com/emojis/{id}.webp?size=96"),
                            ));
                        }
                        _ => {}
                    }
                }
            }
        }
        let banner = super::profile_art::banner_source(user, self.guild, body);
        let global_banner = super::profile_art::banner_source(user, None, body);
        for (key, url) in wanted
            .into_iter()
            .chain(mutuals)
            .chain(mutual_guilds)
            .chain(bio_emoji)
            .chain(banner)
            .chain(global_banner)
        {
            self.request_image(key, url);
        }
        if has_badges {
            self.request_badge_catalog(user);
        }
        self.request_profile_frame(user);
        self.request_profile_cards(user);
    }

    pub(super) fn profile_layer(
        &self,
        window: &gpui::Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let popout = self.profile.as_ref()?;
        let user = self.profile_user(popout.user);
        let own = self
            .stores
            .current_user
            .as_ref()
            .is_some_and(|current| current.id == user.id);
        if !own {
            return self.other_popout(popout, window, cx);
        }
        let (avatar_key, avatar_url) = avatar_source(&user);
        if !self.images.contains_key(&avatar_key) && user.id != 0 {
            self.want_image(avatar_key, avatar_url, cx);
        }
        let body_json = self.fetched.get(&profile_key(user.id));
        if let Some(body) = body_json
            && let Some((banner_key, banner_url)) =
                super::profile_art::banner_source(user.id, self.guild, body)
            && !self.images.contains_key(&banner_key)
        {
            self.want_image(banner_key, banner_url, cx);
        }
        if let Some(url) = user.tag.as_ref().and_then(|tag| tag.badge_url())
            && !self.images.contains_key(&url)
        {
            self.want_image(url.clone(), url, cx);
        }
        let palette = self.profile_palette(user.id, self.guild, false);
        let themed = palette.theme.is_some();
        let light = palette.theme.as_ref().map_or(
            super::theme() == dc_tokens::Theme::Light,
            super::profile_theme::ProfileTheme::light,
        );
        let strong: Hsla = palette.text;
        let default: Hsla = palette.token("--text-default").into();
        let subtle: Hsla = palette.subtle;
        let banner = if palette.themed {
            palette.top
        } else {
            self.banner_color(&user)
        };
        let banner_img = self.profile_banner_image(user.id);
        let live_banner = self.live_banner(user.id, 300., 105., cx);
        let for_guild = self.guild.is_some_and(|guild| {
            body_json.is_some_and(|body| {
                body["guild_member_profile"].is_object()
                    && body["guild_member_profile"]["guild_id"]
                        .as_str()
                        .is_none_or(|id| id == guild.to_string().as_str())
            })
        });
        let pronouns = body_json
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
        let bio = body_json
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
        let bio = super::dm_profile::shown_bio(user.id, bio);
        let header = div()
            .relative()
            .flex_none()
            .h(px(152.5))
            .child(
                div()
                    .h(px(105.))
                    .rounded_t(px(6.))
                    .overflow_hidden()
                    .relative()
                    .bg(banner)
                    .children(banner_img.map(|image| {
                        img(image)
                            .size_full()
                            .rounded_t(px(6.))
                            .object_fit(gpui::ObjectFit::Cover)
                    }))
                    .children(live_banner),
            )
            // `avatar_WRLIGC`: 80px, ringed by 6px of the card, its status dot at the lower right.
            .child(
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
                            .child(self.with_tip(
                                "self-popout-avatar-tip",
                                super::tooltip::Tip::text(
                                    dc_intl::t!("+Xp3hq"),
                                    super::tooltip::Side::Top,
                                ),
                                div()
                                    .id("self-popout-avatar")
                                    .group("self-popout-avatar")
                                    .relative()
                                    .size(px(80.))
                                    .rounded_full()
                                    .cursor_pointer()
                                    .child(self.profile_avatar_hoverable(
                                        &user,
                                        self.guild,
                                        &self.stores.status,
                                        "self-popout-avatar",
                                        cx,
                                    ))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.profile = None;
                                        this.open_full_profile(user.id, window, cx);
                                    })),
                                cx,
                            )),
                    ),
            )
            .child({
                let prompt = popout.prompt;
                self.status_bubble(self.resolve_custom_status(user.id), prompt, &palette, cx)
            });
        // The button on the banner is on the top layer, above the profile effect, so it is drawn after it.
        let more = div()
            .absolute()
            .top(px(8.))
            .right(px(12.))
            .size(px(32.))
            .rounded_full()
            .border_1()
            .border_color(color("--opacity-white-8"))
            .bg(color("--control-overlay-secondary-background-default"))
            .flex()
            .items_center()
            .justify_center()
            .child(icon("more_horizontal", 16., "--white"));
        let effect = self.profile_effect_sku(user.id).and_then(|sku| {
            let hovering = self.profile_effect_hovered("popout");
            self.profile_effect_layer(
                "popout",
                sku,
                super::profile_effects::Surface::profile(300., hovering),
                window,
                cx,
            )
        });
        let has_pronouns = pronouns.is_some();
        let has_tag = user.tag.is_some();
        let names = div()
            .flex()
            .flex_col()
            .child(
                div()
                    .h(px(24.))
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .child(
                        div()
                            .id("self-popout-display-name")
                            .cursor_pointer()
                            .hover(|style| style.underline())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.profile = None;
                                this.open_full_profile(user.id, window, cx);
                            }))
                            .text_size(px(20.))
                            .line_height(px(24.))
                            .font_weight(FontWeight(600.))
                            .text_color(strong)
                            .child(super::name_styles::probed(
                                super::name_styles::name(
                                    format!("popout-name-{}", user.id),
                                    self.guild_display_name(&user),
                                    self.name_styles(&user, self.guild).as_ref(),
                                    super::name_styles::Display::Animated,
                                ),
                                "profile-name-styled",
                            )),
                    )
                    // Not in the pinned client: MoreUserTags (`plugin_hooks/more_user_tags.rs`).
                    .children(self.more_user_tags_profile_tag(&user, self.guild))
                    // Not in the pinned client: UserVoiceShow (`plugin_hooks/user_voice_show.rs`).
                    .children(self.user_voice_indicator(
                        user.id,
                        super::plugin_hooks::VoicePlace::Profile,
                        cx,
                    )),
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
                            .id("self-popout-username")
                            .cursor_pointer()
                            .hover(|style| style.underline())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.profile = None;
                                this.open_full_profile(user.id, window, cx);
                            }))
                            .child(shown);
                        // Module 297413: a concealed name carries "Streamer Mode Enabled".
                        if concealed {
                            self.with_tip(
                                "self-popout-username-streamer",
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
                            .id(SharedString::from(format!("self-popout-pronouns-{}", user.id)))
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
                            format!("self-popout-pronouns-tip-{}", user.id),
                            tip,
                            target,
                            cx,
                        ))
                    })
                    .when_some(user.tag.as_ref(), |this, tag| {
                        this.child(self.profile_server_tag_button(
                            tag,
                            &palette,
                            format!("self-popout-tag-{}", user.id),
                            cx,
                        ))
                    })
                    .children(self.badge_pill("popout", user.id, &palette, cx)),
            );
        let body = div()
            .pl(px(16.))
            .pt(px(4.))
            // `body_NOlkhE`: 8px end padding beside the `thin` scroller's stable 8px gutter.
            .pr(px(16.))
            .pb(px(8.))
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(names)
            .when(self.profile_upsell_shown(), |this| {
                this.child(upsell(self.premium().is_subscriber(), false, cx))
            })
            .when_some(bio, |this, bio| {
                this.children(self.clamped_bio_with_opts(
                    user.id,
                    &bio,
                    strong,
                    &palette,
                    super::profile_other::ClampedBioOpts {
                        hide_personal_info: self.streamer_hides_personal(),
                        view_full_bio_disabled: false,
                        close_popout: true,
                    },
                    cx,
                ))
            })
            // Module 646986: the live activity cards (the Spotify track among them) come before the voice card.
            .children(self.game_collection(
                "popout",
                super::dm_profile::BreadcrumbSurface::Popout,
                user.id,
                &palette,
                cx,
            ))
            .children(self.live_activity_cards(
                user.id,
                super::live_activity::Surface::Popout,
                strong,
                subtle,
                cx,
            ))
            .children(self.profile_voice_card(user.id, &palette, false, cx))
            .children(
                self.guild
                    .and_then(|guild| self.popout_roles(guild, user.id, cx)),
            )
            .children(self.song_spotlight_profile_section(user.id, false, cx));
        let primary_fg = palette.token("--control-primary-text-default");
        let primary_bg = palette.token("--control-primary-background-default");
        let primary_border = if themed {
            palette.token("--user-profile-border").into()
        } else {
            hsla(0., 0., 1., 0.08)
        };
        let footer = div().flex_none().px(px(16.)).pb(px(12.)).child(
            div()
                .id("profile-edit-profile")
                .relative()
                .cursor_pointer()
                // Module 822775: in a server the button anchors the Profile Actions popout (`AXIHpV`,
                // `PKQB/H`/`VYHWKJ`, `HmFaFB`/`+EERMk`) to the button bounds.
                .child(self.anchor_probe("profile-edit-profile"))
                .on_click(cx.listener(|this, event: &gpui::ClickEvent, _, cx| {
                    if let Some(guild) = this.guild {
                        let at = this
                            .tip_anchors
                            .borrow()
                            .get("profile-edit-profile")
                            .copied()
                            .map(|bounds| gpui::point(bounds.left(), bounds.bottom() + px(8.)))
                            .unwrap_or_else(|| event.position());
                        this.open_context_menu(
                            super::context_menu::Target::EditProfileMenu(guild),
                            at,
                            cx,
                        );
                        return;
                    }
                    this.profile = None;
                    this.open_profile_editor(cx);
                }))
                .h(px(32.))
                .rounded(px(8.))
                .border_1()
                .border_color(primary_border)
                .bg(primary_bg)
                .flex()
                .items_center()
                .justify_center()
                .gap(px(4.))
                .text_size(px(14.))
                .line_height(px(18.))
                .font_weight(FontWeight(500.))
                .text_color(primary_fg)
                .child(
                    svg()
                        .path("icons/msg_edit.svg")
                        .size(px(16.))
                        .flex_none()
                        .text_color(primary_fg),
                )
                .child(dc_intl::t("s5vZlQ")),
        );
        let window_height = f32::from(window.viewport_size().height);
        let (frame_back, frame_front) = self.profile_frame_layers(
            user.id,
            304.,
            None,
            super::profile_frames::FrameSurface::Popout,
            window_height,
        );
        let framed = self
            .profile_frame_margins(
                user.id,
                super::profile_frames::FrameSurface::Popout,
                themed,
                window_height,
            )
            .zip(self.profile_frame(user.id));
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
            .id("profile-popout")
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
                    .overflow_hidden()
                    .max_h(window.viewport_size().height - px(24. + height_cut))
                    .bg(palette.overlay)
                    .pb(px(4.))
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(header)
                    .child(
                        div()
                            .relative()
                            .min_h(px(0.))
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .id("self-popout-body-scroll")
                                    .min_h(px(0.))
                                    .overflow_y_scroll()
                                    .track_scroll(&popout.scroll)
                                    .child(body),
                            )
                            // `body_NOlkhE` (`95362.Ip` with `fade: true`, `thin_tqapBM fade_tqapBM`).
                            .child(super::scrollbar::thin_vertical_fade(popout.scroll.clone())),
                    )
                    .child(footer)
                    .children(effect)
                    .child(more),
            )
            .children(frame_front);
        let at: Point<Pixels> = if popout.left {
            // The 304px card ends 16px before the row (matching `other_popout`).
            point(popout.anchor.left() - px(320.), popout.anchor.top())
        } else {
            point(
                popout.anchor.right() + px(popout.gap),
                popout.anchor.top() - px(1.),
            )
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
                    // 12px kept below the card (`other_popout`).
                    .snap_to_window_with_margin(gpui::Edges {
                        top: px(8.),
                        right: px(8.),
                        bottom: px(12.),
                        left: px(8.),
                    })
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
}

/// `upsellContainer_vJa-rc`: "Amp up your profile" with Get Nitro and Shop, inside a two-color gradient edge.
/// The card for a subscriber differs: module 560296 `$` swaps the Get Nitro button for "View Perks" (string `0Q61kF`,
/// `NitroWheelIcon`) when `isPremiumUser`.
pub(super) fn upsell_card_for(premium: bool, cx: &mut Context<Root>) -> impl IntoElement {
    upsell(premium, false, cx)
}

/// The same card in the full profile: `.user-profile-modal-v2 .upsellButtonWrapper_vJa-rc{flex:unset}` keeps each
/// button as wide as its content.
pub(super) fn upsell_card_in_modal(premium: bool, cx: &mut Context<Root>) -> impl IntoElement {
    upsell(premium, true, cx)
}

/// `newUserCooldownMs` (module 68656 `P3`): a dismissible content counts as dismissed while the account is younger
/// than a day (the default; the `2026-08-dcf-new-user-cooldown` experiment can lengthen it).
const NEW_USER_COOLDOWN_MS: i64 = 24 * 60 * 60 * 1000;
/// Discord's epoch: a snowflake's top bits are milliseconds since it.
const DISCORD_EPOCH_MS: i64 = 1_420_070_400_000;

/// Whether an account made at snowflake `id` is still inside the new-user cooldown at `now_ms`.
pub(super) fn new_account(id: Id, now_ms: i64) -> bool {
    let made = (id >> 22) as i64 + DISCORD_EPOCH_MS;
    now_ms - made < NEW_USER_COOLDOWN_MS
}

impl Root {
    /// `HX(USER_PROFILE_PREMIUM_AND_SHOP_ENTRY_POINTS)` (module 560296): the card shows on your own profile until its
    /// content is dismissed in the account's settings (Nitro or not, only the first button differs), and not for an
    /// account younger than the new-user cooldown.
    pub(super) fn profile_upsell_shown(&self) -> bool {
        let now = chrono::Utc::now().timestamp_millis();
        !self
            .stores
            .content_dismissed(super::profile_editor::UPSELL_CONTENT)
            && self
                .stores
                .current_user
                .as_ref()
                .is_some_and(|user| !new_account(user.id, now))
    }
}

/// The first button's icon and label: Get Nitro, or View Perks for a subscriber (module 560296 `$`).
fn upsell_first_button(premium: bool) -> (&'static str, &'static str) {
    if premium {
        ("nitro_wheel", dc_intl::tr("View Perks"))
    } else {
        ("nitro_mark", dc_intl::tr("Get Nitro"))
    }
}

/// What the card's buttons do (module 560296 `$`): View Perks opens the Shop (`APPLICATION_STORE`), Get Nitro opens the
/// premium purchase modal for Nitro (`GET_PREMIUM`, `TIER_2`), Shop opens the Shop; each closes the popout
/// (`onInteraction`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum UpsellAction {
    OpenShop,
    GetNitro,
    /// View Perks (module 38145): `APPLICATION_STORE`, the Nitro home at `/store`, closing the profile.
    OpenNitro,
}

fn upsell_action(premium: bool, shop_button: bool) -> UpsellAction {
    if shop_button {
        UpsellAction::OpenShop
    } else if premium {
        UpsellAction::OpenNitro
    } else {
        UpsellAction::GetNitro
    }
}

fn upsell(premium: bool, modal: bool, cx: &mut Context<Root>) -> impl IntoElement {
    let button =
        |id: &'static str, icon_name: &'static str, label: &'static str, action: UpsellAction| {
            div()
                .id(id)
                .cursor_pointer()
                .when(!modal, |button| button.flex_1())
                .when(modal, |button| button.flex_none().px(px(11.)))
                .h(px(32.))
                .rounded(px(8.))
                .border_1()
                .border_color(color("--control-secondary-border-default"))
                .bg(color("--control-secondary-background-default"))
                .flex()
                .items_center()
                .justify_center()
                .gap(px(4.))
                .text_size(px(14.))
                .line_height(px(18.))
                .font_weight(FontWeight(500.))
                .text_color(color("--control-secondary-text-default"))
                .child(icon(icon_name, 20., "--control-secondary-text-default"))
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.status_popout = None;
                    this.profile = None;
                    match action {
                        UpsellAction::OpenShop => this.open_shop(cx),
                        UpsellAction::GetNitro => this.open_purchase(false, cx),
                        UpsellAction::OpenNitro => {
                            this.full_profile = None;
                            this.open_nitro(cx);
                        }
                    }
                    cx.notify();
                }))
        };
    // The edge is two 2px gradient borders (#b377f3 to #3e70dd); gpui draws one color, so it takes the first.
    div()
        .rounded(px(8.))
        .border_2()
        .border_color(gpui::rgb(0xb377f3))
        .bg(color("--background-surface-highest"))
        .p(px(10.))
        .flex()
        .flex_col()
        .child(
            div()
                .mb(px(12.))
                .h(px(18.))
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_size(px(14.))
                        .line_height(px(18.))
                        .text_color(color("--text-strong"))
                        .child(dc_intl::t("EIYbj6")),
                )
                // The close (`Dr(..., {dismissAction: USER_DISMISS})`): the content's bit in the account's
                // `dismissed_contents`, saved to the server, so the card stays closed everywhere.
                .child(
                    div()
                        .id("profile-upsell-close")
                        .cursor_pointer()
                        .child(icon("upsell_close", 16., "--interactive-text-default"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.dismiss_profile_content(super::profile_editor::UPSELL_CONTENT);
                            cx.notify();
                        })),
                ),
        )
        .child(
            div()
                .flex()
                .gap(px(8.))
                .child({
                    let (icon_name, label) = upsell_first_button(premium);
                    button(
                        "upsell-first",
                        icon_name,
                        label,
                        upsell_action(premium, false),
                    )
                })
                .child(button(
                    "upsell-shop",
                    "shop",
                    dc_intl::tr("Shop"),
                    upsell_action(premium, true),
                )),
        )
}

/// The bubble's text: an inline add icon, then the placeholder in italic, wrapping at 155px.
pub(super) fn status_text(prompt: &str, muted: Rgba) -> impl IntoElement {
    let hex = format!(
        "#{:02x}{:02x}{:02x}",
        (muted.r * 255.).round() as u8,
        (muted.g * 255.).round() as u8,
        (muted.b * 255.).round() as u8
    );
    let source = include_str!("../../assets/icons/status_add.svg");
    let inner = source
        .split_once('>')
        .map(|(_, rest)| rest.trim_end().trim_end_matches("</svg>"))
        .unwrap_or_default()
        .replace("#000", &hex);
    // A 20px cell: the 16px icon centred on the line, then the 4px margin.
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20" viewBox="0 0 20 20"><svg x="0" y="3" width="16" height="16" viewBox="0 0 24 24">{inner}</svg></svg>"#
    );
    let picture = std::sync::Arc::new(gpui::Image::from_bytes(
        gpui::ImageFormat::Svg,
        svg.into_bytes(),
    ));
    let mut italic = gpui::font(super::SANS);
    italic.style = gpui::FontStyle::Italic;
    italic.features = super::kerning();
    let piece =
        |text: &str, image: Option<(std::sync::Arc<gpui::Image>, Pixels)>| crate::inline::Piece {
            text: text.to_owned(),
            font: italic.clone(),
            size: px(14.),
            color: muted.into(),
            underline: false,
            strike: false,
            boxed: None,
            image,
            hover: None,
            hover_underline: false,
            gradient: None,
            wiggle: None,
            highlight: None,
        };
    div().w(px(155.)).child(
        crate::inline::inline(
            vec![
                piece("\u{fffc}", Some((picture, px(20.)))),
                piece(dc_intl::tr(prompt), None),
            ],
            px(18.),
        )
        .direction(crate::inline::Direction::AutoStart),
    )
}

#[cfg(test)]
mod upsell_tests {
    use super::{UpsellAction, upsell_action, upsell_first_button};

    #[test]
    fn the_upsell_buttons_go_by_tier() {
        // Non-subscriber: Get Nitro buys, Shop opens the Shop. Subscriber: View Perks opens the Nitro home.
        assert_eq!(upsell_action(false, false), UpsellAction::GetNitro);
        assert_eq!(upsell_action(false, true), UpsellAction::OpenShop);
        assert_eq!(upsell_action(true, false), UpsellAction::OpenNitro);
        assert_eq!(upsell_action(true, true), UpsellAction::OpenShop);
    }

    #[test]
    fn a_new_account_does_not_see_dismissible_cards_for_a_day() {
        // A snowflake made at `ms` after the Discord epoch.
        let made = |ms: i64| ((ms as u64) << 22) as super::Id;
        let start = 1_000_000_000_i64;
        let now = super::DISCORD_EPOCH_MS + start;
        assert!(super::new_account(made(start - 1000), now));
        assert!(super::new_account(made(start - 23 * 3_600_000), now));
        assert!(!super::new_account(made(start - 25 * 3_600_000), now));
    }

    #[test]
    fn a_subscriber_reads_view_perks_instead_of_get_nitro() {
        assert_eq!(upsell_first_button(false), ("nitro_mark", "Get Nitro"));
        assert_eq!(upsell_first_button(true), ("nitro_wheel", "View Perks"));
    }
}

#[cfg(test)]
mod tests {
    use super::display_badges;
    use serde_json::json;

    #[test]
    fn server_badges_follow_the_account_badges_only_for_the_server_in_view() {
        let body = json!({
            "badges": [{"id": "a"}],
            "guild_badges": [{"id": "g"}],
            "guild_member_profile": {"guild_id": "7"}
        });
        let ids = |guild: Option<dc_state::Id>| -> Vec<&str> {
            display_badges(&body, guild)
                .into_iter()
                .filter_map(|badge| badge["id"].as_str())
                .collect()
        };
        assert_eq!(ids(Some(7)), ["a", "g"]);
        assert_eq!(ids(Some(8)), ["a"]);
        assert_eq!(ids(None), ["a"]);
        let no_server_profile =
            json!({"badges": [], "guild_badges": [{"id": "g"}], "guild_member_profile": null});
        assert!(display_badges(&no_server_profile, Some(7)).is_empty());
    }
}
