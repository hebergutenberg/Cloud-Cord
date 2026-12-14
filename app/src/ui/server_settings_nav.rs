//! The Server Settings sidebar: module 989433's `generateSections` (`bl`) with each section's `predicate` from its
//! `getSectionDefinition` (`bt`), drawn as module 761508's side `TabBar` (`side_6zZYhF`, styles in
//! `790853.*.css`). Headers and dividers are emitted exactly as `bl` pushes them; module 83257 renders every one of
//! them and filters only the items, so a group can end in a divider with nothing under it.

use super::server_settings::Page;
use super::{Root, color, icon};
use crate::parity::Parity;
use dc_state::{Id, permissions};
use gpui::{Context, FontWeight, SharedString, div, prelude::*, px};

/// What `bl` and the sections' predicates read: `getGuildPermissionProps` (module 576705) and the guild's state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct NavFacts {
    pub manage_guild: bool,
    pub manage_roles: bool,
    pub manage_bans: bool,
    /// `canAccessMemberSafetyPage`: any of module 402655's `M`.
    pub access_members: bool,
    pub view_audit_log: bool,
    pub view_analytics: bool,
    pub manage_webhooks: bool,
    /// `canUnlinkChannels`: a linked-lobby channel the user may manage (module 887501).
    pub unlink_channels: bool,
    pub admin: bool,
    /// `isOwnerWithRequiredMfaLevel` (module 260509 `ok`).
    pub owner_with_mfa: bool,
    /// `canManageGuildExpressions`: Manage or Create Expressions.
    pub manage_expressions: bool,
    pub community: bool,
    /// Onboarding's predicate (`i_.rs`).
    pub onboarding: bool,
    /// COMMUNITY_WELCOME's predicate.
    pub welcome: bool,
    /// DISCOVERY_LANDING_PAGE's predicate.
    pub landing: bool,
    /// GUILD_THEME: `2026-05-server-theme-user` and the guild's `2026-04_server_theme`.
    pub guild_theme: bool,
    /// OFFICIAL_MESSAGES (`f.GP`): VERIFIED and `2026-03_guild_official_messages`.
    pub official_messages: bool,
    /// `isLinkedGameOrganizationEnabled`: `2026-09-linked-guilds`.
    pub linked_game_organization: bool,
    /// `monetizationPredicate` (module 555325 `V9`).
    pub monetization: bool,
    /// Module 567305 `hA`: ROLE_SUBSCRIPTIONS_ENABLED, CREATOR_MONETIZABLE or CREATOR_MONETIZABLE_PROVISIONAL.
    pub creator_features: bool,
    /// Module 440293 `$`: COMMUNITY or GUILD_PRODUCTS.
    pub products_eligible: bool,
    /// Neither CREATOR_MONETIZABLE nor CREATOR_MONETIZABLE_PROVISIONAL: Server Subscriptions reads Enable Monetization.
    pub not_monetizable: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum NavEntry {
    Header(String),
    Divider,
    Item(Page),
    /// DELETE: an `onClick` item, not a page.
    Delete,
}

/// Module 989433 `bl`, with the items whose predicate fails left out.
pub(super) fn nav_entries(facts: &NavFacts, guild_name: &str) -> Vec<NavEntry> {
    let f = facts;
    let mut out = Vec::new();
    let push = |out: &mut Vec<NavEntry>, page: Page, shown: bool| {
        if shown {
            out.push(NavEntry::Item(page));
        }
    };
    out.push(NavEntry::Header(if guild_name.is_empty() {
        dc_intl::t("154/bL").to_owned()
    } else {
        guild_name.to_owned()
    }));
    push(&mut out, Page::Profile, true);
    push(&mut out, Page::Tag, f.manage_guild);
    push(&mut out, Page::GuildTheme, f.manage_guild && f.guild_theme);
    push(&mut out, Page::Engagement, true);
    push(&mut out, Page::BoostPerks, true);
    let official_messages = f.manage_guild && f.official_messages;
    if f.manage_expressions || official_messages {
        out.push(NavEntry::Divider);
        out.push(NavEntry::Header(dc_intl::t("m6lkGy").to_owned()));
        push(&mut out, Page::Emoji, f.manage_expressions);
        push(&mut out, Page::Stickers, f.manage_expressions);
        push(&mut out, Page::Soundboard, f.manage_expressions);
        push(&mut out, Page::OfficialMessages, official_messages);
    }
    if f.manage_guild || f.manage_roles || f.access_members || f.admin {
        out.push(NavEntry::Divider);
        out.push(NavEntry::Header(dc_intl::t("bMAKMK").to_owned()));
        push(&mut out, Page::Members, f.access_members);
        push(&mut out, Page::Roles, f.manage_roles);
        push(&mut out, Page::Invites, f.manage_guild);
        push(&mut out, Page::Access, f.manage_guild);
    }
    out.push(NavEntry::Divider);
    out.push(NavEntry::Header(dc_intl::t("wF3KJy").to_owned()));
    push(
        &mut out,
        Page::Integrations,
        f.manage_guild || f.manage_webhooks || f.unlink_channels,
    );
    push(&mut out, Page::AppDirectory, true);
    if f.linked_game_organization {
        push(&mut out, Page::LinkedGameOrganization, f.manage_guild);
    }
    // GUILD_AUTOMOD's predicate (`E.hX`/`E.i_`: Manage Server) on a server without Community.
    let automod = !f.community && f.manage_guild;
    if f.manage_guild || f.view_audit_log || f.manage_bans || automod {
        out.push(NavEntry::Divider);
        out.push(NavEntry::Header(dc_intl::t("5tbTdV").to_owned()));
        // SAFETY (Community) and MODERATION (without) are one page here, both labelled Safety Setup.
        push(&mut out, Page::SafetySetup, f.manage_guild);
        push(&mut out, Page::AuditLog, f.view_audit_log);
        push(&mut out, Page::Bans, f.manage_bans || f.view_audit_log);
        push(&mut out, Page::AutoMod, automod);
    }
    let analytics = f.community && f.view_analytics;
    if f.manage_guild || analytics || f.monetization {
        out.push(NavEntry::Divider);
        push(&mut out, Page::Community, true);
        push(&mut out, Page::Onboarding, f.onboarding);
        push(&mut out, Page::Insights, analytics);
        push(&mut out, Page::Welcome, f.welcome);
        push(&mut out, Page::Landing, f.landing);
        push(
            &mut out,
            Page::RoleSubscriptions,
            f.monetization && f.creator_features,
        );
        push(
            &mut out,
            Page::GuildProducts,
            f.monetization && f.products_eligible && f.creator_features,
        );
        push(&mut out, Page::Promo, f.monetization && f.creator_features);
    }
    out.push(NavEntry::Divider);
    push(&mut out, Page::Template, f.manage_guild);
    if f.owner_with_mfa {
        out.push(NavEntry::Delete);
    }
    out
}

/// A section's `label` (or its `ariaLabel` where the label is an element).
pub(super) fn page_label(page: Page, facts: &NavFacts) -> &'static str {
    match page {
        Page::Profile => dc_intl::t("txdaxf"),
        Page::Tag => dc_intl::t("2QmKZ2"),
        Page::GuildTheme => dc_intl::tr("Server Theme"),
        Page::Engagement => dc_intl::t("6TAHbx"),
        Page::BoostPerks => dc_intl::t("UKgg5N"),
        Page::Emoji => dc_intl::t("sMOuuS"),
        Page::Stickers => dc_intl::t("R5nQkS"),
        Page::Soundboard => dc_intl::t("OWQNYr"),
        Page::OfficialMessages => dc_intl::t("xHEzFh"),
        Page::Members => dc_intl::t("9Oq93m"),
        Page::Roles => dc_intl::t("LPJmL/"),
        Page::Invites => dc_intl::t("YOt3Om"),
        Page::Access => dc_intl::t("YJlvBM"),
        Page::Integrations => dc_intl::t("CIsNZw"),
        Page::AppDirectory => dc_intl::t("AKcFUj"),
        // `SwOlOR` is in a lazy catalog (module 591361) this client does not load: its en-US text.
        Page::LinkedGameOrganization => "Linked Guild",
        Page::SafetySetup => dc_intl::t("suhY+Y"),
        Page::AuditLog => dc_intl::t("SPWLyT"),
        Page::Bans => dc_intl::t("ZbeITS"),
        Page::AutoMod => dc_intl::t("uRelgx"),
        Page::Community if facts.community => dc_intl::t("8nY2LE"),
        Page::Community => dc_intl::t("ElKTeb"),
        Page::Onboarding => dc_intl::t("LdxCK/"),
        Page::Insights => dc_intl::t("0wWfUG"),
        Page::Welcome => dc_intl::t("2rkmDr"),
        Page::Landing => dc_intl::t("kGlQGF"),
        Page::RoleSubscriptions if facts.products_eligible && facts.not_monetizable => {
            dc_intl::t("Tn7Koo")
        }
        Page::RoleSubscriptions => dc_intl::t("KzCF/6"),
        Page::GuildProducts => dc_intl::t("X6h2gz"),
        Page::Promo => dc_intl::t("ipTYsk"),
        Page::Template => dc_intl::t("KUw7Ss"),
    }
}

/// The pages `getSelectedSection` may land on: the items that have an `element` (App Directory has only an `onClick`).
pub(super) fn nav_pages(entries: &[NavEntry]) -> impl Iterator<Item = Page> + '_ {
    entries.iter().filter_map(|entry| match entry {
        NavEntry::Item(page) if *page != Page::AppDirectory => Some(*page),
        _ => None,
    })
}

/// The guild menu's Server Settings submenu (module 871638): the items without headers, dividers or Delete, and
/// COMMUNITY as Community Settings.
pub(super) fn submenu_items(entries: &[NavEntry], facts: &NavFacts) -> Vec<(Page, &'static str)> {
    entries
        .iter()
        .filter_map(|entry| match entry {
            NavEntry::Item(Page::Community) => Some((Page::Community, dc_intl::t("nRtNqn"))),
            NavEntry::Item(page) => Some((*page, page_label(*page, facts))),
            _ => None,
        })
        .collect()
}

/// Module 260509 `ok`: the owner, and 2FA on when the server requires it (`mfaLevel` ELEVATED).
fn owner_with_required_mfa(guild: &dc_state::Guild, me: permissions::Me) -> bool {
    guild.owner_id == Some(me.id) && (me.mfa_enabled || guild.mfa_level != 1)
}

/// Module 469993 `Z1`: the store country, else the IP's, is the US.
fn monetization_country(country: Option<&str>) -> bool {
    country == Some("US")
}

impl Root {
    pub(super) fn server_settings_nav_facts(&self, guild: Id) -> NavFacts {
        let Some((known, me)) = self.stores.guild(guild).zip(self.stores.me()) else {
            return NavFacts::default();
        };
        let perms = permissions::guild_permissions(known, me);
        let can = |bit: u64| perms & bit == bit;
        let has = |name: &str| known.features.iter().any(|feature| feature == name);
        let owner = known.owner_id == Some(me.id);
        let admin = can(permissions::ADMINISTRATOR);
        let monetizable = has("CREATOR_MONETIZABLE") || has("CREATOR_MONETIZABLE_PROVISIONAL");
        // Module 836039 `mk` before the restrictions are fetched: the guild's CREATOR_MONETIZABLE_RESTRICTED.
        let restricted = has("CREATOR_MONETIZABLE_RESTRICTED");
        let monetization = !has("CREATOR_MONETIZABLE_DISABLED")
            && admin
            && (!restricted || owner)
            && (monetizable
                || has("COMMUNITY")
                    && owner
                    && monetization_country(self.stores.location_metadata.get_country_code()));
        let now = super::elapsed::now_ms();
        let theme_bucket = self
            .stores
            .guild_experiment_bucket("2026-04_server_theme", guild, now);
        NavFacts {
            manage_guild: can(permissions::MANAGE_GUILD),
            manage_roles: can(permissions::MANAGE_ROLES),
            manage_bans: can(permissions::BAN_MEMBERS),
            access_members: perms
                & (permissions::ADMINISTRATOR
                    | permissions::MANAGE_GUILD
                    | permissions::BAN_MEMBERS
                    | permissions::KICK_MEMBERS
                    | permissions::MODERATE_MEMBERS
                    | permissions::MANAGE_ROLES
                    | permissions::MANAGE_NICKNAMES)
                != 0,
            view_audit_log: can(permissions::VIEW_AUDIT_LOG),
            view_analytics: can(permissions::VIEW_GUILD_ANALYTICS),
            manage_webhooks: can(permissions::MANAGE_WEBHOOKS),
            unlink_channels: known.channels.iter().any(|channel| {
                channel.linked_lobby_application_id.is_some() && {
                    let held = permissions::channel_permissions(known, channel, me);
                    let need = permissions::MANAGE_CHANNELS
                        | permissions::VIEW_CHANNEL
                        | permissions::SEND_MESSAGES;
                    held & need == need
                }
            }),
            admin,
            owner_with_mfa: owner_with_required_mfa(known, me),
            manage_expressions: perms
                & (permissions::MANAGE_GUILD_EXPRESSIONS | permissions::CREATE_GUILD_EXPRESSIONS)
                != 0,
            community: has("COMMUNITY"),
            onboarding: self.onboarding_allowed(guild),
            welcome: self.welcome_listed(guild),
            landing: self.landing_listed(guild),
            guild_theme: self.stores.experiments.variant("2026-05-server-theme-user") == Some(1)
                && matches!(theme_bucket, Some(1 | 2)),
            official_messages: has("VERIFIED")
                && self.stores.guild_experiment_bucket(
                    "2026-03_guild_official_messages",
                    guild,
                    now,
                ) == Some(1),
            linked_game_organization: self
                .stores
                .experiments
                .guild_apex_variant("2026-09-linked-guilds", guild)
                == Some(1),
            monetization,
            creator_features: has("ROLE_SUBSCRIPTIONS_ENABLED") || monetizable,
            products_eligible: has("COMMUNITY") || has("GUILD_PRODUCTS"),
            not_monetizable: !monetizable,
        }
    }

    pub(super) fn server_settings_nav_entries(&self, guild: Id) -> (NavFacts, Vec<NavEntry>) {
        let facts = self.server_settings_nav_facts(guild);
        let name = self
            .stores
            .guild(guild)
            .map(|known| known.name.as_str())
            .unwrap_or_default();
        let entries = nav_entries(&facts, name);
        (facts, entries)
    }

    /// `nav.sidebar_jnk11m` and its `side_6zZYhF` tab bar.
    pub(super) fn server_settings_nav(
        &self,
        guild: Id,
        page: Page,
        narrow: bool,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let (facts, entries) = self.server_settings_nav_entries(guild);
        // `.side_6zZYhF .header_6zZYhF:first-child{padding-top:0}`.
        let mut first = true;
        let mut side = div().parity("server-settings-side").flex().flex_col();
        for entry in entries {
            let is_first = std::mem::replace(&mut first, false);
            side = side.child(match entry {
                NavEntry::Header(text) => div()
                    .flex_none()
                    .px(px(10.))
                    .pt(px(if is_first { 0. } else { 6. }))
                    .pb(px(6.))
                    .text_color(color("--channels-default"))
                    .text_size(px(14.))
                    .line_height(px(18.))
                    .font_weight(FontWeight(500.))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(text)
                    .into_any_element(),
                NavEntry::Divider => div()
                    .flex_none()
                    .mx(px(10.))
                    .my(px(8.))
                    .h(px(1.))
                    .bg(color("--border-subtle"))
                    .into_any_element(),
                NavEntry::Item(target) => self
                    .server_settings_nav_item(guild, target, page, &facts, cx)
                    .into_any_element(),
                NavEntry::Delete => Self::server_settings_nav_row("server-settings-delete")
                    .text_color(color("--text-feedback-critical"))
                    .hover(|style| style.bg(color("--background-feedback-mod-critical")))
                    .active(|style| {
                        style
                            .bg(color("--background-feedback-mod-critical"))
                            .text_color(color("--white"))
                    })
                    .child(div().flex_1().child(dc_intl::t("l3hWP6")))
                    // TrashIcon xs in `currentColor`.
                    .child(icon(
                        "channel_settings_trash",
                        16.,
                        "--text-feedback-critical",
                    ))
                    .on_click(
                        cx.listener(|this, _, window, cx| this.open_delete_server(window, cx)),
                    )
                    .into_any_element(),
            });
        }
        div()
            .parity("server-settings-nav")
            .when(narrow, |this| this.w_full())
            .when(!narrow, |this| {
                this.w(px(super::server_settings::SIDEBAR_TOTAL_WIDTH))
            })
            .pt(px(60.))
            .pl(px(20.))
            .pr(px(6.))
            .pb(px(60.))
            .flex()
            .flex_col()
            .child(side)
    }

    /// `.side_6zZYhF .item_6zZYhF`: 6px 10px, 4px corners, 2px below, `body-md/medium` at a 20px line.
    fn server_settings_nav_row(id: impl Into<SharedString>) -> gpui::Stateful<gpui::Div> {
        div()
            .id(id.into())
            .flex_none()
            .px(px(10.))
            .py(px(6.))
            .mb(px(2.))
            .rounded(px(4.))
            .cursor_pointer()
            .flex()
            .items_center()
            .justify_between()
            .overflow_hidden()
            .whitespace_nowrap()
            .text_size(px(16.))
            .line_height(px(20.))
            .font_weight(FontWeight(500.))
    }

    fn server_settings_nav_item(
        &self,
        guild: Id,
        target: Page,
        page: Page,
        facts: &NavFacts,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let label = page_label(target, facts);
        let selected = target == page;
        // `po`: Members leaves settings for the server's member view on a Community or manual-approval server.
        let member_view = target == Page::Members
            && self.stores.guild(guild).is_some_and(|known| {
                known.features.iter().any(|feature| {
                    feature == "COMMUNITY" || feature == "MEMBER_VERIFICATION_MANUAL_APPROVAL"
                })
            });
        let launch = target == Page::AppDirectory || member_view;
        // `decoration`: body-md/normal in `text-muted`.
        let decoration = (target == Page::Onboarding)
            .then(|| self.onboarding_decoration(guild))
            .flatten();
        Self::server_settings_nav_row(SharedString::from(format!("server-settings-{target:?}")))
            .text_color(color(if selected {
                "--text-strong"
            } else {
                "--text-subtle"
            }))
            .when(selected, |this| {
                this.cursor_default().bg(color("--background-mod-strong"))
            })
            .when(!selected, |this| {
                this.hover(|style| {
                    style
                        .bg(color("--background-mod-subtle"))
                        .text_color(color("--text-strong"))
                })
                .active(|style| {
                    style
                        .bg(color("--background-mod-strong"))
                        .text_color(color("--text-strong"))
                })
            })
            .child(div().flex_1().truncate().child(label))
            .when(launch, |this| {
                // `linkIcon_90L87x` / `linkIcon__aJirP`: WindowLaunchIcon xs in `--interactive-text-default`.
                this.child(icon("open_external", 16., "--interactive-text-default"))
            })
            .children((target == Page::Landing).then(super::server_landing::beta_badge))
            .children(decoration.map(|decoration| {
                div()
                    .font_weight(FontWeight(400.))
                    .text_color(color("--text-muted"))
                    .child(decoration)
            }))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.server_settings_nav_click(target, member_view, cx);
            }))
    }

    /// An item's `onClick` runs without the unsaved-changes check (module 761508 `handleClick`); a page goes through
    /// `handleSetSection`, which shakes the notice while it shows.
    fn server_settings_nav_click(
        &mut self,
        target: Page,
        member_view: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(guild) = self.server_settings.as_ref().map(|open| open.guild) else {
            return;
        };
        if target == Page::AppDirectory {
            // `transitionToGlobalDiscovery({tab: APPS})`, then the settings layer pops.
            self.server_settings = None;
            self.open_discover(super::discover::Place::Apps, cx);
            return;
        }
        if member_view {
            self.server_settings = None;
            self.guild = Some(guild);
            self.open_member_view(guild, cx);
            return;
        }
        let current = self.server_settings.as_ref().map(|open| open.page);
        if current.is_some_and(|current| current != target) && self.server_settings_dirty(cx) {
            self.shake_server_settings_notice(cx);
            return;
        }
        if current == Some(Page::Onboarding) && target != Page::Onboarding {
            self.onboarding_leave(cx);
        }
        let Some(open) = self.server_settings.as_mut() else {
            return;
        };
        open.page = target;
        // `t6` sets the section back to the overview when the page unmounts.
        open.app_open = None;
        open.followed_open = false;
        self.request_server_page(guild, target, cx);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn owner() -> NavFacts {
        NavFacts {
            manage_guild: true,
            manage_roles: true,
            manage_bans: true,
            access_members: true,
            view_audit_log: true,
            view_analytics: true,
            manage_webhooks: true,
            admin: true,
            owner_with_mfa: true,
            manage_expressions: true,
            ..NavFacts::default()
        }
    }

    /// The entries as `H:<text>`, `-`, the page's name, or `Delete`.
    fn outline(facts: &NavFacts) -> Vec<String> {
        nav_entries(facts, "Fixture")
            .into_iter()
            .map(|entry| match entry {
                NavEntry::Header(text) => format!("H:{text}"),
                NavEntry::Divider => "-".to_owned(),
                NavEntry::Item(page) => format!("{page:?}"),
                NavEntry::Delete => "Delete".to_owned(),
            })
            .collect()
    }

    #[test]
    fn owner_sees_the_captured_sidebar() {
        // `design/dom/settings/guild-soundboard-darker-cozy.json`, the fixture server's owner, Community off. Server
        // Tag is on in the capture too (`canManageGuild`).
        assert_eq!(
            outline(&owner()),
            [
                "H:Fixture",
                "Profile",
                "Tag",
                "Engagement",
                "BoostPerks",
                "-",
                "H:Expression",
                "Emoji",
                "Stickers",
                "Soundboard",
                "-",
                "H:People",
                "Members",
                "Roles",
                "Invites",
                "Access",
                "-",
                "H:Apps",
                "Integrations",
                "AppDirectory",
                "-",
                "H:Moderation",
                "SafetySetup",
                "AuditLog",
                "Bans",
                "AutoMod",
                "-",
                "Community",
                "-",
                "Template",
                "Delete",
            ]
        );
    }

    #[test]
    fn expressions_only_keeps_the_profile_group_and_apps() {
        // Create Expressions alone (an `@everyone` default): Profile, Engagement and Boost Perks have no predicate,
        // App Directory none either; the divider before Server Template is pushed regardless.
        let facts = NavFacts {
            manage_expressions: true,
            ..NavFacts::default()
        };
        assert_eq!(
            outline(&facts),
            [
                "H:Fixture",
                "Profile",
                "Engagement",
                "BoostPerks",
                "-",
                "H:Expression",
                "Emoji",
                "Stickers",
                "Soundboard",
                "-",
                "H:Apps",
                "AppDirectory",
                "-",
            ]
        );
    }

    #[test]
    fn ban_only_gets_people_less_moderation() {
        let facts = NavFacts {
            manage_bans: true,
            access_members: true,
            ..NavFacts::default()
        };
        assert_eq!(
            outline(&facts),
            [
                "H:Fixture",
                "Profile",
                "Engagement",
                "BoostPerks",
                "-",
                "H:People",
                "Members",
                "-",
                "H:Apps",
                "AppDirectory",
                "-",
                "H:Moderation",
                "Bans",
                "-",
            ]
        );
    }

    #[test]
    fn analytics_only_on_community_opens_the_community_group() {
        let facts = NavFacts {
            view_analytics: true,
            community: true,
            ..NavFacts::default()
        };
        assert_eq!(
            outline(&facts),
            [
                "H:Fixture",
                "Profile",
                "Engagement",
                "BoostPerks",
                "-",
                "H:Apps",
                "AppDirectory",
                "-",
                "Community",
                "Insights",
                "-",
            ]
        );
        // Without Community the analytics group stays shut.
        let off = NavFacts {
            community: false,
            ..facts
        };
        assert!(!outline(&off).iter().any(|entry| entry == "Community"));
    }

    #[test]
    fn community_moves_automod_and_relabels() {
        let facts = NavFacts {
            community: true,
            onboarding: true,
            welcome: true,
            ..owner()
        };
        let entries = outline(&facts);
        assert!(!entries.iter().any(|entry| entry == "AutoMod"));
        let at = entries
            .iter()
            .position(|entry| entry == "Community")
            .unwrap();
        assert_eq!(
            entries[at..at + 4],
            ["Community", "Onboarding", "Insights", "Welcome"]
        );
        assert_eq!(page_label(Page::Community, &facts), "Community Overview");
        assert_eq!(page_label(Page::Community, &owner()), "Enable Community");
    }

    #[test]
    fn admin_without_ownership_has_no_delete() {
        let facts = NavFacts {
            owner_with_mfa: false,
            ..owner()
        };
        let entries = outline(&facts);
        assert_eq!(entries.last().map(String::as_str), Some("Template"));
    }

    #[test]
    fn owner_needs_2fa_on_an_elevated_server() {
        let mut guild = dc_state::Guild {
            owner_id: Some(7),
            mfa_level: 1,
            ..Default::default()
        };
        let me = |mfa_enabled| permissions::Me { id: 7, mfa_enabled };
        assert!(!owner_with_required_mfa(&guild, me(false)));
        assert!(owner_with_required_mfa(&guild, me(true)));
        guild.mfa_level = 0;
        assert!(owner_with_required_mfa(&guild, me(false)));
        assert!(!owner_with_required_mfa(
            &guild,
            permissions::Me {
                id: 8,
                mfa_enabled: true
            }
        ));
    }

    #[test]
    fn monetization_items_follow_the_creator_features() {
        let facts = NavFacts {
            monetization: true,
            creator_features: true,
            products_eligible: true,
            not_monetizable: false,
            ..NavFacts::default()
        };
        let entries = outline(&facts);
        let at = entries
            .iter()
            .position(|entry| entry == "Community")
            .unwrap();
        assert_eq!(
            entries[at..at + 4],
            ["Community", "RoleSubscriptions", "GuildProducts", "Promo"]
        );
        assert_eq!(
            page_label(Page::RoleSubscriptions, &facts),
            "Server Subscriptions"
        );
        let enabling = NavFacts {
            not_monetizable: true,
            ..facts
        };
        assert_eq!(
            page_label(Page::RoleSubscriptions, &enabling),
            "Enable Monetization"
        );
        assert!(monetization_country(Some("US")) && !monetization_country(Some("TR")));
    }

    #[test]
    fn an_unnamed_server_reads_server_settings_and_the_submenu_drops_delete() {
        let entries = nav_entries(&owner(), "");
        assert_eq!(entries[0], NavEntry::Header("Server Settings".to_owned()));
        let submenu = submenu_items(&entries, &owner());
        assert!(
            submenu
                .iter()
                .any(|(page, label)| *page == Page::Community && *label == "Community Settings")
        );
        assert_eq!(
            submenu.len(),
            nav_pages(&entries).count() + 1,
            "App Directory is in the submenu"
        );
        assert!(!nav_pages(&entries).any(|page| page == Page::AppDirectory));
    }
}
