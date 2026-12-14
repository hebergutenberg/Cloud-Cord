//! Server settings (the guild menu's Server Settings) on the `standardSidebarView_jnk11m` shell: the server's name
//! over Server Profile, Server Tag, Engagement, Boost Perks; Expression; People; Apps; Moderation; Enable Community,
//! Server Template and Delete Server. Measured in `design/dom/settings/guild-*-darker-cozy.json`.
//!
//! Server Profile (module 989433 `I7`, fields in module 9994): Name, Icon, Banner (the server icon's color or one of
//! module 282435's presets, drawn as module 649640's `n6` gradient), Traits, Description, Private Profile, beside the
//! invite card preview. Edits stay local until Save, which sends the whole profile as module 9994 `ow` does in one
//! `PATCH /guilds/{id}/profile` (module 250527 `_C`).

use super::motion;
use super::{Root, color, icon, window_controls};
use crate::editor::{Editor, EditorEvent};
use crate::net::Request;
use crate::parity::Parity;
use dc_state::{Id, permissions};
use gpui::{
    AnyElement, Context, Entity, FontWeight, IntoElement, SharedString, Subscription, Window,
    deferred, div, img, prelude::*, px,
};
use std::cell::RefCell;
use std::time::{Duration, Instant};

/// Save Changes bar enter/leave spring (`871682`: `Animated.spring` `{tension: 60, friction: 7}`,
/// entering from `translateY(150%)`, leaving with an anticipation bounce before sliding out).
const NOTICE_TENSION: f64 = 60.;
const NOTICE_FRICTION: f64 = 7.;
const NOTICE_SLIDE_PX: f32 = 84.;
const NOTICE_ANTICIPATION_MS: f64 = 110.;
const NOTICE_REDUCED_FADE_MS: f64 = 160.;
const NOTICE_SHAKE_MS: u64 = 500;

struct NoticeMotion {
    visible: bool,
    leaving_since: Option<f64>,
    spring: motion::RnSpring,
    message: String,
    save_label: String,
    save_hidden: bool,
    save_disabled: bool,
}

impl Default for NoticeMotion {
    fn default() -> Self {
        Self {
            visible: false,
            leaving_since: None,
            spring: motion::RnSpring::new(NOTICE_TENSION, NOTICE_FRICTION, 0., 0.),
            message: String::new(),
            save_label: String::new(),
            save_hidden: false,
            save_disabled: false,
        }
    }
}

thread_local! {
    static NOTICE_MOTION: RefCell<NoticeMotion> = RefCell::new(NoticeMotion::default());
}

struct NoticePose {
    message: String,
    save_label: String,
    save_hidden: bool,
    save_disabled: bool,
    opacity: f32,
    offset_y: f32,
    shake_x: f32,
    shake_y: f32,
    shaking: bool,
    interactive: bool,
}

fn notice_frame(
    dirty: bool,
    message: &str,
    save_label: &str,
    save_hidden: bool,
    save_disabled: bool,
    shake_until: Option<Instant>,
    shake_count: u8,
) -> Option<NoticePose> {
    let now = motion::now();
    let reduced = motion::reduced();
    NOTICE_MOTION.with(|cell| {
        let mut st = cell.borrow_mut();
        if dirty {
            st.message.clear();
            st.message.push_str(message);
            st.save_label.clear();
            st.save_label.push_str(save_label);
            st.save_hidden = save_hidden;
            st.save_disabled = save_disabled;
            if !st.visible {
                if st.leaving_since.is_none() || st.spring.position() <= 0.01 {
                    st.spring = motion::RnSpring::new(NOTICE_TENSION, NOTICE_FRICTION, 0., now);
                }
                st.visible = true;
                st.leaving_since = None;
                if reduced {
                    st.spring = motion::RnSpring::new(NOTICE_TENSION, NOTICE_FRICTION, 1., now);
                } else {
                    st.spring.retarget(1., now);
                }
            }
        } else if st.visible {
            st.visible = false;
            st.leaving_since = Some(now);
            if reduced {
                st.spring = motion::RnSpring::new(NOTICE_TENSION, NOTICE_FRICTION, 0., now);
            } else {
                // Phoenix `871682`: brief anticipation bounce upward before sliding out.
                st.spring.retarget(1.22, now);
            }
        }

        if !st.visible && st.leaving_since.is_none() {
            return None;
        }

        let (opacity, offset_y) = if reduced {
            if let Some(since) = st.leaving_since {
                let t = ((now - since) / NOTICE_REDUCED_FADE_MS).clamp(0., 1.) as f32;
                if t >= 1. {
                    st.leaving_since = None;
                    return None;
                }
                motion::keep_animating();
                (1. - t, 0.)
            } else {
                (1., 0.)
            }
        } else {
            if let Some(since) = st.leaving_since
                && now - since >= NOTICE_ANTICIPATION_MS
                && st.spring.target() != 0.
            {
                st.spring.retarget(0., now);
            }
            st.spring.step_to(now);
            let p = st.spring.position() as f32;
            let leaving_done = st.leaving_since.is_some_and(|since| {
                now - since >= NOTICE_ANTICIPATION_MS && st.spring.is_done() && p <= 0.01
            });
            if leaving_done {
                st.leaving_since = None;
                return None;
            }
            if !st.spring.is_done() || st.leaving_since.is_some() {
                motion::keep_animating();
            }
            (p.clamp(0., 1.), (1. - p) * NOTICE_SLIDE_PX)
        };

        // Phoenix `568602` (`Shakeable`): every-other-frame shake with escalating intensity on repeated attempts.
        let mut shake_x = 0.0_f32;
        let mut shake_y = 0.0_f32;
        let mut shaking = false;
        if dirty
            && let Some(until) = shake_until
            && let Some(rem) = until.checked_duration_since(Instant::now())
        {
            shaking = true;
            motion::keep_animating();
            if !reduced {
                let decay = (rem.as_secs_f32() / (NOTICE_SHAKE_MS as f32 / 1000.)).clamp(0., 1.);
                let amp = (shake_count.clamp(1, 5) as f32 * 2.5) * decay;
                let step = (now / 32.) as u64;
                const PATTERN: [(f32, f32); 8] = [
                    (1.0, -0.4),
                    (-1.0, 0.5),
                    (0.85, 0.4),
                    (-0.9, -0.5),
                    (0.7, -0.3),
                    (-0.75, 0.35),
                    (0.5, 0.25),
                    (-0.5, -0.25),
                ];
                let (px_dir, py_dir) = PATTERN[(step as usize) % PATTERN.len()];
                shake_x = px_dir * amp;
                shake_y = py_dir * amp * 0.45;
            }
        }

        Some(NoticePose {
            message: st.message.clone(),
            save_label: st.save_label.clone(),
            save_hidden: st.save_hidden,
            save_disabled: st.save_disabled,
            opacity,
            offset_y,
            shake_x,
            shake_y,
            shaking,
            interactive: dirty,
        })
    })
}

pub(super) const PROFILE_KEY: &str = "guild-profile:";
/// The save's reply comes back under this key, then is read like a fetch.
const SAVE_KEY: &str = "guild-profile:save:";
/// Module 280513 `n`: guild profile visibility; `i.VISIBLE` is PUBLIC and PUBLIC_WITH_RECRUITMENT.
const VISIBILITY_PUBLIC: u64 = 1;
const VISIBILITY_RESTRICTED: u64 = 2;
const VISIBILITY_PUBLIC_WITH_RECRUITMENT: u64 = 3;
/// Module 282435 `aA`: the banner presets after "Server Icon Color".
pub(super) const BANNER_PRESETS: [(&str, &str); 9] = [
    ("Soul", "#ff1c90"),
    ("Volcano", "#e81d1e"),
    ("Marsh", "#e86e1d"),
    ("Thunder", "#e8c02f"),
    ("Rising", "#71368a"),
    ("Zephyr", "#029FFC"),
    ("Cascade", "#4fe2ca"),
    ("Earth", "#406601"),
    ("Boulder", "#272727"),
];
/// Module 989433 `I0`: a trait label is at most 24 characters.
const TRAIT_MAX: usize = 24;

/// `#rrggbb` as bytes.
pub(super) fn hex_rgb(hex: &str) -> Option<[u8; 3]> {
    let hex = hex.strip_prefix('#')?;
    if hex.len() != 6 {
        return None;
    }
    let byte = |at: usize| u8::from_str_radix(&hex[at..at + 2], 16).ok();
    Some([byte(0)?, byte(2)?, byte(4)?])
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Page {
    Profile,
    Tag,
    /// GUILD_THEME: no page here yet.
    GuildTheme,
    Engagement,
    BoostPerks,
    Emoji,
    Stickers,
    Soundboard,
    /// OFFICIAL_MESSAGES: no page here yet.
    OfficialMessages,
    Members,
    Roles,
    Invites,
    Access,
    Integrations,
    AppDirectory,
    /// LINKED_GAME_ORGANIZATION: no page here yet.
    LinkedGameOrganization,
    SafetySetup,
    AuditLog,
    Bans,
    AutoMod,
    Community,
    Onboarding,
    Insights,
    Welcome,
    Landing,
    /// ROLE_SUBSCRIPTIONS, GUILD_PRODUCTS and ROLE_SUBSCRIPTIONS_STORE_PAGE: no pages here yet.
    RoleSubscriptions,
    GuildProducts,
    Promo,
    Template,
}

/// A trait's emoji as the API stores it (`emoji_id`, `emoji_name`, `emoji_animated`); a unicode emoji goes by its
/// first name (`uniqueName` in module 7584).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct TraitEmoji {
    pub id: Option<String>,
    pub name: Option<String>,
    pub animated: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Values {
    name: String,
    description: String,
    /// The icon's hash, a picked image's data URI, or none.
    icon: Option<String>,
    custom_banner: Option<String>,
    color: Option<String>,
    traits: [(String, Option<TraitEmoji>); 5],
    visibility: u64,
    games: Vec<String>,
}

impl Values {
    /// Module 9994 `wr`: the profile body as the settings hold it.
    fn from_profile(body: &serde_json::Value) -> Self {
        let text = |key: &str| {
            body[key]
                .as_str()
                .filter(|value| !value.is_empty())
                .map(str::to_owned)
        };
        let mut traits: [(String, Option<TraitEmoji>); 5] = Default::default();
        for entry in body["traits"].as_array().into_iter().flatten() {
            let Some(position) = entry["position"].as_u64().filter(|position| *position < 5) else {
                continue;
            };
            let emoji = TraitEmoji {
                id: entry["emoji_id"].as_str().map(str::to_owned),
                name: entry["emoji_name"].as_str().map(str::to_owned),
                animated: entry["emoji_animated"].as_bool().unwrap_or(false),
            };
            let has_emoji = emoji.id.is_some() || emoji.name.is_some();
            traits[position as usize] = (
                entry["label"].as_str().unwrap_or_default().to_owned(),
                has_emoji.then_some(emoji),
            );
        }
        Values {
            name: body["name"].as_str().unwrap_or_default().to_owned(),
            description: body["description"].as_str().unwrap_or_default().to_owned(),
            icon: text("icon_hash"),
            custom_banner: text("custom_banner_hash"),
            color: text("brand_color_primary"),
            traits,
            visibility: body["visibility"].as_u64().unwrap_or(0),
            games: body["game_application_ids"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|id| id.as_str().map(str::to_owned))
                .collect(),
        }
    }

    /// Module 9994 `ow`: what Save sends.
    fn body(&self) -> serde_json::Value {
        let traits: Vec<serde_json::Value> = self
            .traits
            .iter()
            .enumerate()
            .filter(|(_, (label, _))| !label.is_empty())
            .map(|(position, (label, emoji))| {
                let mut entry = serde_json::json!({"label": label, "position": position});
                if let Some(emoji) = emoji {
                    entry["emoji_id"] = serde_json::json!(emoji.id);
                    entry["emoji_name"] = serde_json::json!(emoji.name);
                    entry["emoji_animated"] = serde_json::json!(emoji.animated);
                }
                entry
            })
            .collect();
        serde_json::json!({
            "name": self.name,
            "description": self.description,
            "icon": self.icon,
            "custom_banner": self.custom_banner,
            "visibility": self.visibility,
            "brand_color_primary": self.color,
            "traits": traits,
            "game_application_ids": self.games,
        })
    }
}

/// Module 989433 `I4`: Private Profile is on unless the visibility is one of the visible ones (module 280513 `i`).
fn is_private(visibility: u64) -> bool {
    !matches!(
        visibility,
        VISIBILITY_PUBLIC | VISIBILITY_PUBLIC_WITH_RECRUITMENT
    )
}

pub(crate) struct ServerSettings {
    pub guild: Id,
    pub page: Page,
    pub(super) name: Entity<Editor>,
    pub(super) description: Entity<Editor>,
    pub(super) traits: [Entity<Editor>; 5],
    pub(super) trait_emoji: [Option<TraitEmoji>; 5],
    icon: Option<String>,
    custom_banner: Option<String>,
    color: Option<String>,
    visibility: u64,
    pub(super) games: Vec<String>,
    /// The Games search field, whether its list is open, and the last query whose results arrived.
    pub(super) games_query: Entity<Editor>,
    pub(super) games_open: bool,
    pub(super) games_shown_query: Option<String>,
    /// The profile as fetched (or last saved): Reset goes back to it, and the notice shows while the page differs.
    saved: Values,
    /// The profile has arrived; until then the page shows `I7`'s spinner (module 989433).
    loaded: bool,
    /// The profile could not be fetched: the page is `IJ`'s Something went wrong with Retry.
    profile_failed: bool,
    /// Delete Server's name field while it is open, and whether the typed name was wrong.
    pub(super) delete_name: Option<(Entity<Editor>, Subscription)>,
    delete_wrong: bool,
    /// The Bans page's search and open ban, made when the page first opens.
    pub(super) bans: Option<super::server_settings_pages::BansState>,
    /// The Emoji page's name fields.
    pub(super) emoji: Option<super::server_emoji::EmojiState>,
    /// The role open in the Roles editor (@everyone's id is the server's).
    pub(super) role: Option<Id>,
    /// The Roles pages' fields and unsaved edits.
    pub(super) roles: Option<super::server_role_editor::RolesState>,
    /// The Server Template page's fields.
    pub(super) template: Option<super::server_template::TemplateState>,
    /// Integrations' webhook sub-page.
    pub(super) webhooks: super::server_webhooks::WebhooksState,
    pub(super) sticker_dialog: Option<super::server_stickers::StickerDialog>,
    pub(super) access: Option<super::server_access::AccessState>,
    pub(super) discovery: super::server_discovery::Discovery,
    pub(super) automod: Option<super::server_automod::AutoModState>,
    pub(super) onboarding: Option<super::server_onboarding::OnboardingState>,
    pub(super) audit: super::server_audit::AuditState,
    pub(super) safety: super::server_safety::SafetyState,
    pub(super) insights: super::server_insights::InsightsState,
    pub(super) welcome: super::server_welcome::WelcomeState,
    pub(super) landing: super::server_landing::LandingState,
    pub(super) scroll: gpui::ScrollHandle,
    pub(super) sidebar_scroll: gpui::ScrollHandle,
    /// Members' `settingsHorizontalScroller_mg3aTC`.
    pub(super) members_hscroll: gpui::ScrollHandle,
    /// Bots and Apps' search box and what it holds.
    pub(super) apps_search: Option<(Entity<Editor>, gpui::Subscription)>,
    pub(super) apps_query: String,
    /// The app whose page Manage opened.
    pub(super) app_open: Option<String>,
    /// Channels Followed's own page is open (`CHANNEL_FOLLOWING`).
    pub(super) followed_open: bool,
    /// Remove App's confirmation, for this integration and app name.
    pub(super) app_remove: Option<(String, String)>,
    /// The followed channel card that is open, and the one Unfollow asks about.
    pub(super) followed_expanded: Option<String>,
    pub(super) followed_unfollow: Option<(String, String)>,
    pub(super) community: Option<super::server_community::Wizard>,
    pub(super) overview: Option<super::server_community::Overview>,
    pub(super) boost: super::server_boost::BoostState,
    pub(super) tag: super::server_tag::TagState,
    /// The sticker being removed, dimmed until the list comes back, and why a removal failed.
    pub(super) sticker_removing: Option<String>,
    pub(super) sticker_error: Option<(String, String)>,
    /// The Engagement page's values.
    pub(super) engagement: super::server_engagement::EngagementState,
    /// The Members page's search and features.
    pub(super) members: Option<super::server_members::MembersState>,
    /// Unsaved-changes shake state (`568602` / `871682`).
    pub(super) notice_shake_until: Option<Instant>,
    pub(super) notice_shake_count: u8,
    _events: Vec<Subscription>,
}

impl ServerSettings {
    fn values(&self, cx: &Context<Root>) -> Values {
        let traits = std::array::from_fn(|index| {
            (
                self.traits[index].read(cx).text().to_owned(),
                self.trait_emoji[index].clone(),
            )
        });
        Values {
            name: self.name.read(cx).text().to_owned(),
            description: self.description.read(cx).text().to_owned(),
            icon: self.icon.clone(),
            custom_banner: self.custom_banner.clone(),
            color: self.color.clone(),
            traits,
            visibility: self.visibility,
            games: self.games.clone(),
        }
    }

    /// Puts `values` on the page.
    fn show(&mut self, values: &Values, cx: &mut Context<Root>) {
        self.name
            .update(cx, |editor, _| editor.set_text(&values.name));
        self.description
            .update(cx, |editor, _| editor.set_text(&values.description));
        for (editor, (label, _)) in self.traits.iter().zip(values.traits.iter()) {
            editor.update(cx, |editor, _| editor.set_text(label));
        }
        self.trait_emoji = std::array::from_fn(|index| values.traits[index].1.clone());
        self.icon = values.icon.clone();
        self.custom_banner = values.custom_banner.clone();
        self.color = values.color.clone();
        self.visibility = values.visibility;
        self.games = values.games.clone();
    }
}

/// An image file as the data URI the API takes for icons.
pub(super) fn data_uri(path: &std::path::Path) -> Option<String> {
    data_uri_with_bytes(path).map(|(uri, _)| uri)
}

/// Keep the exact file which was encoded, even if the user edits it mid-upload.
pub(super) fn data_uri_with_bytes(path: &std::path::Path) -> Option<(String, Vec<u8>)> {
    use base64::Engine;
    let bytes = std::fs::read(path).ok()?;
    let mime = match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        _ => return None,
    };
    let encoded = base64::engine::general_purpose::STANDARD.encode(&bytes);
    Some((format!("data:{mime};base64,{encoded}"), bytes))
}

impl ServerSettings {
    /// The profile's visibility as the Server Profile page knows it.
    pub(super) fn visibility_now(&self) -> u64 {
        self.saved.visibility
    }

    /// A visibility saved from another page, so Server Profile does not count it as an edit.
    pub(super) fn set_saved_visibility(&mut self, visibility: u64) {
        self.saved.visibility = visibility;
        self.visibility = visibility;
    }
}

impl Root {
    /// The page shows in the sidebar for this person and server (module 422559 `getSelectedSection`).
    pub(super) fn server_settings_page_allowed(&self, guild: Id, page: Page) -> bool {
        let (_, entries) = self.server_settings_nav_entries(guild);
        super::server_settings_nav::nav_pages(&entries).any(|shown| shown == page)
    }

    /// Manage Server, which the pages every viewer reaches (Server Profile, Engagement) need to edit anything.
    pub(super) fn server_settings_can_manage(&self, guild: Id) -> bool {
        self.stores.guild(guild).zip(self.stores.me()).is_some_and(|(known, me)| {
            permissions::can_in_guild(known, me, permissions::MANAGE_GUILD)
        })
    }

    /// Visible Server Settings sections for the guild context menu's "Server Settings" submenu (module `871638`).
    pub(super) fn server_settings_submenu_pages(&self, guild: Id) -> Vec<(Page, &'static str)> {
        let (facts, entries) = self.server_settings_nav_entries(guild);
        super::server_settings_nav::submenu_items(&entries, &facts)
    }

    pub(super) fn shake_server_settings_notice(&mut self, cx: &mut Context<Self>) {
        if let Some(open) = self.server_settings.as_mut() {
            let now = Instant::now();
            let active = open
                .notice_shake_until
                .is_some_and(|until| until > now);
            open.notice_shake_count = if active {
                open.notice_shake_count.saturating_add(1).min(5)
            } else {
                1
            };
            open.notice_shake_until = Some(now + Duration::from_millis(NOTICE_SHAKE_MS));
        }
        cx.notify();
    }

    pub(super) fn server_settings_dirty(&self, cx: &Context<Self>) -> bool {
        let Some(open) = self.server_settings.as_ref() else {
            return false;
        };
        // Without Manage Server the official fields are disabled (`canManageGuild` on each of `I7`'s and `As`'s
        // fields), so nothing there can become an unsaved change.
        let manage = self.server_settings_can_manage(open.guild);
        match open.page {
            Page::Profile => manage && open.values(cx) != open.saved,
            Page::Roles => self.roles_dirty(),
            Page::Template => self.template_dirty(open.guild, cx),
            Page::Engagement => manage && self.engagement_dirty(),
            Page::Integrations => self.webhook_dirty(open.guild, cx),
            Page::Access => self.access_dirty(open.guild, cx),
            Page::Community => self.overview_dirty(),
            Page::BoostPerks => self.boost_dirty(),
            Page::Tag => self.tag_dirty(),
            Page::Onboarding => self.onboarding_dirty(),
            Page::Welcome => self.welcome_dirty(),
            Page::Landing => self.landing_dirty(),
            _ => false,
        }
    }

    /// Server Settings opened on one of its pages, as the picker's Add Emoji button lands on Emoji.
    pub(super) fn open_server_settings_at(
        &mut self,
        guild: Id,
        page: Page,
        cx: &mut Context<Self>,
    ) {
        self.open_server_settings(guild, cx);
        if !self.server_settings_page_allowed(guild, page) {
            return;
        }
        if let Some(open) = self.server_settings.as_mut()
            && open.page != page
        {
            open.page = page;
            self.request_server_page(guild, page, cx);
        }
    }

    pub(super) fn open_server_settings(&mut self, guild: Id, cx: &mut Context<Self>) {
        if !self.stores.guilds.iter().any(|known| known.id == guild) {
            return;
        }
        // Module 595818: Server Profile, which every view of the sidebar holds.
        let initial_page = Page::Profile;
        let plain = |cx: &mut Context<Self>| cx.new(|cx| Editor::new(super::editor_style(), cx));
        let name = plain(cx);
        let description = cx.new(|cx| {
            // `.textArea_uI0xjn` keeps `line-height: normal`: a 21px pitch (module 989433, `rows` 3).
            let mut style = super::editor_style();
            style.line_height = 21.;
            let mut editor = Editor::new(style, cx);
            editor.set_placeholder("Tell the world a bit about this server.".to_owned());
            editor
        });
        let traits: [Entity<Editor>; 5] = std::array::from_fn(|_| plain(cx));
        let mut events = Vec::new();
        for editor in std::iter::once(&name)
            .chain(std::iter::once(&description))
            .chain(traits.iter())
        {
            events.push(
                cx.subscribe(editor, |this, editor, event: &EditorEvent, cx| {
                    match event {
                        EditorEvent::Submit(text) => {
                            let text = text.clone();
                            editor.update(cx, |editor, _| editor.set_text(&text));
                        }
                        EditorEvent::Cancel => {
                            if this.server_settings_dirty(cx) {
                                this.shake_server_settings_notice(cx);
                            } else {
                                this.server_settings = None;
                            }
                        }
                        EditorEvent::Edited => {}
                    }
                    // Traits stop at 24 characters (`maxLength` on module 989433 `I0`'s field).
                    if let Some(open) = this.server_settings.as_ref()
                        && open.traits.contains(&editor)
                    {
                        let text = editor.read(cx).text().to_owned();
                        if text.chars().count() > TRAIT_MAX {
                            let cut: String = text.chars().take(TRAIT_MAX).collect();
                            editor.update(cx, |editor, _| editor.set_text(&cut));
                        }
                    }
                    cx.notify();
                }),
            );
        }
        let (games_query, games_events) = Self::new_games_query(cx);
        events.push(games_events);
        NOTICE_MOTION.with(|cell| *cell.borrow_mut() = NoticeMotion::default());
        self.server_settings = Some(ServerSettings {
            guild,
            page: initial_page,
            name,
            description,
            traits,
            trait_emoji: Default::default(),
            icon: None,
            custom_banner: None,
            color: None,
            visibility: 0,
            games: Vec::new(),
            games_query,
            games_open: false,
            games_shown_query: None,
            saved: Values::default(),
            loaded: false,
            profile_failed: false,
            delete_name: None,
            delete_wrong: false,
            bans: None,
            emoji: None,
            role: None,
            roles: None,
            template: None,
            webhooks: Default::default(),
            sticker_dialog: None,
            access: None,
            discovery: Default::default(),
            automod: None,
            onboarding: None,
            audit: Default::default(),
            safety: Default::default(),
            insights: Default::default(),
            welcome: Default::default(),
            landing: Default::default(),
            scroll: Default::default(),
            sidebar_scroll: Default::default(),
            members_hscroll: Default::default(),
            apps_search: None,
            apps_query: String::new(),
            app_open: None,
            followed_open: false,
            app_remove: None,
            followed_expanded: None,
            followed_unfollow: None,
            community: None,
            overview: None,
            boost: Default::default(),
            tag: Default::default(),
            sticker_removing: None,
            sticker_error: None,
            engagement: Default::default(),
            members: None,
            notice_shake_until: None,
            notice_shake_count: 0,
            _events: events,
        });
        let _ = self.requests.send(Request::Fetch {
            key: format!("{PROFILE_KEY}{guild}"),
            route: format!("/guilds/{guild}/profile"),
        });
        self.request_profile_games(guild);
        if self.server_settings_can_manage(guild)
            && self
                .stores
                .guild(guild)
                .is_some_and(|known| known.features.iter().any(|feature| feature == "COMMUNITY"))
        {
            self.request_welcome(guild);
            self.request_discovery(guild);
        }
        cx.notify();
    }

    /// The guild profile arrived (or Save's reply did): it becomes the saved values and fills the page.
    pub(super) fn server_profile_fetched(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(open) = self.server_settings.as_mut() else {
            return;
        };
        let body = if key == format!("{SAVE_KEY}{}", open.guild) {
            let report = &self.fetched[key];
            if report["ok"] != true {
                return;
            }
            report["body"].clone()
        } else if key == format!("{PROFILE_KEY}{}", open.guild) {
            // `I7`: a fetch that ended without a profile shows `IJ` instead of the page.
            if crate::net::is_fetch_failure(&self.fetched[key]) {
                open.profile_failed = !open.loaded;
                cx.notify();
                return;
            }
            self.fetched[key].clone()
        } else {
            return;
        };
        let values = Values::from_profile(&body);
        open.show(&values, cx);
        open.saved = values;
        open.loaded = true;
        let wanted: Vec<String> = open
            .saved
            .traits
            .iter()
            .filter_map(|(_, emoji)| match emoji {
                Some(TraitEmoji {
                    id: None,
                    name: Some(name),
                    ..
                }) => dc_tokens::emoji_by_name(name).map(|found| found.surrogates.to_owned()),
                _ => None,
            })
            .collect();
        for surrogates in wanted {
            self.request_emoji_image(&surrogates);
        }
        let picked = self
            .server_settings
            .as_ref()
            .map(|open| open.saved.games.clone())
            .unwrap_or_default();
        self.request_games(&picked);
        self.request_game_images();
        cx.notify();
    }

    /// `IJ` of module 989433 (`container_uLs_pG`: a centred column 16px apart, 80px 40px in): "Something went wrong"
    /// (`heading-xl/semibold`) over "We couldn't load the profile for this server." (`body-md/normal`), then Retry,
    /// which fetches the profile again (`forceFetchGuildProfile`).
    fn server_profile_error(cx: &mut Context<Self>) -> AnyElement {
        div()
            .w_full()
            .py(px(80.))
            .px(px(40.))
            .flex()
            .flex_col()
            .items_center()
            .gap(px(16.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .child(
                        div()
                            .text_size(px(24.))
                            .line_height(px(32.))
                            .font_weight(FontWeight(600.))
                            .text_color(color("--text-strong"))
                            .child(dc_intl::t("/n9BoR")),
                    )
                    .child(
                        div()
                            .text_size(px(16.))
                            .line_height(px(20.))
                            .text_color(color("--text-default"))
                            .child(dc_intl::t("DwKFKd")),
                    ),
            )
            .child(
                Self::primary_button("server-profile-retry", dc_intl::t("w3ND8L")).on_click(
                    cx.listener(|this, _, _, cx| {
                        if let Some(open) = this.server_settings.as_mut() {
                            open.profile_failed = false;
                            let guild = open.guild;
                            let _ = this.requests.send(Request::Fetch {
                                key: format!("{PROFILE_KEY}{guild}"),
                                route: format!("/guilds/{guild}/profile"),
                            });
                        }
                        cx.notify();
                    }),
                ),
            )
            .into_any_element()
    }

    /// The icon's file input, then the cropper with `GUILD_ICON` (module 989433, module 142630).
    fn pick_server_icon(&mut self, cx: &mut Context<Self>) {
        self.pick_crop_file(super::image_crop::Purpose::ServerIcon, cx);
    }

    /// `onCrop` of the server icon: the cropped picture is the pending icon.
    pub(super) fn server_icon_cropped(&mut self, uri: String, cx: &mut Context<Self>) {
        if let Some(open) = self.server_settings.as_mut() {
            open.icon = Some(uri);
        }
        cx.notify();
    }

    pub(super) fn open_delete_server(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Not in the pinned client: AlwaysTrust's `noDeleteSafety` without its question deletes at once
        // (`plugin_hooks.rs`).
        if super::plugin_hooks::server_delete_safety() == super::plugin_hooks::DeleteSafety::Skip
            && let Some(guild) = self.server_settings.as_ref().map(|open| open.guild)
        {
            let _ = self.requests.send(delete_guild_request(guild));
            self.server_settings = None;
            self.select_home(None);
            cx.notify();
            return;
        }
        let field = cx.new(|cx| Editor::new(super::editor_style(), cx));
        let events = cx.subscribe(&field, |this, _, event: &EditorEvent, cx| {
            if let Some(open) = this.server_settings.as_mut() {
                match event {
                    EditorEvent::Cancel => open.delete_name = None,
                    EditorEvent::Edited => open.delete_wrong = false,
                    EditorEvent::Submit(_) => {}
                }
            }
            cx.notify();
        });
        let handle = gpui::Focusable::focus_handle(field.read(cx), cx);
        window.focus(&handle, cx);
        if let Some(open) = self.server_settings.as_mut() {
            open.delete_name = Some((field, events));
            open.delete_wrong = false;
        }
        cx.notify();
    }

    fn reset_server_settings(&mut self, cx: &mut Context<Self>) {
        let Some(open) = self.server_settings.as_mut() else {
            return;
        };
        let saved = open.saved.clone();
        open.show(&saved, cx);
        cx.notify();
    }

    fn save_server_settings(&mut self, cx: &mut Context<Self>) {
        let Some(open) = self.server_settings.as_ref() else {
            return;
        };
        let guild = open.guild;
        if !self.server_settings_can_manage(guild) {
            return;
        }
        let body = open.values(cx).body();
        let _ = self.requests.send(Request::Rest {
            key: Some(format!("{SAVE_KEY}{guild}")),
            method: reqwest::Method::PATCH,
            route: format!("/guilds/{guild}/profile"),
            body: Some(body),
        });
        cx.notify();
    }

    /// The trait emoji's picture: a unicode emoji's twemoji, a custom one's image.
    pub(super) fn trait_emoji_image(
        &self,
        emoji: &TraitEmoji,
    ) -> Option<std::sync::Arc<gpui::Image>> {
        match (&emoji.id, &emoji.name) {
            (Some(id), _) => self.images.get(&format!("custom:{id}")).cloned(),
            (None, Some(name)) => {
                let found = dc_tokens::emoji_by_name(name)?;
                self.images
                    .get(&format!("emoji:{}", found.surrogates))
                    .cloned()
            }
            _ => None,
        }
    }

    pub(super) fn set_trait_emoji(
        &mut self,
        index: usize,
        emoji: TraitEmoji,
        cx: &mut Context<Self>,
    ) {
        if let Some(TraitEmoji {
            id: None,
            name: Some(name),
            ..
        }) = Some(&emoji)
            && let Some(found) = dc_tokens::emoji_by_name(name)
        {
            let surrogates = found.surrogates.to_owned();
            self.request_emoji_image(&surrogates);
        }
        if let Some(open) = self.server_settings.as_mut()
            && index < 5
        {
            open.trait_emoji[index] = Some(emoji);
        }
        cx.notify();
    }

    fn server_profile_page(&self, open: &ServerSettings, cx: &mut Context<Self>) -> AnyElement {
        if open.profile_failed {
            return Self::server_profile_error(cx);
        }
        if !open.loaded {
            // `spinner_mL61Cw`: the spinner centred in a 400px band across the page.
            return div()
                .w_full()
                .h(px(400.))
                .flex()
                .items_center()
                .justify_center()
                .child(super::login::wandering_cubes())
                .into_any_element();
        }
        // `divider_mL61Cw`: 40px either side, `--border-normal`'s 0.44 alpha.
        let divider = || {
            div()
                .flex_none()
                .my(px(40.))
                .h(px(1.))
                .bg(gpui::rgba(0x97979f70))
        };
        let field = |editor: Entity<Editor>, height: f32| {
            div()
                .h(px(height))
                .rounded(px(8.))
                .border_1()
                .border_color(color("--input-border-default"))
                .bg(color("--input-background-default"))
                // A text area is `.textArea_uI0xjn`: `padding: var(--space-12) 10px` inside the 1px
                // border, so 3 rows of 21px make 3 * 21 + 24 + 2 = 89.
                .px(px(if height > 40. { 10. } else { 12. }))
                .when(height <= 40., |this| this.flex().items_center())
                .when(height > 40., |this| this.pt(px(12.)))
                .child(div().w_full().child(editor))
        };
        let label = |text: &'static str| {
            div()
                .text_size(px(16.))
                .line_height(px(20.))
                .font_weight(FontWeight(500.))
                .text_color(color("--text-strong"))
                .child(text)
        };
        let hint = |text: &'static str| {
            div()
                .mt(px(4.))
                .text_size(px(14.))
                .line_height(px(18.))
                .text_color(color("--text-subtle"))
                .child(text)
        };
        let private = is_private(open.visibility);
        let guild = open.guild;

        // Icon: Change Server Icon, and Remove Icon while there is one (module 989433 `IW`).
        let icon_buttons = div()
            .flex()
            .gap(px(8.))
            .child(
                div()
                    .id("server-settings-icon")
                    .h(px(32.))
                    .px(px(11.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(color("--control-primary-border-default"))
                    .bg(color("--control-primary-background-default"))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .text_size(px(14.))
                    .line_height(px(18.))
                    .font_weight(FontWeight(500.))
                    .text_color(color("--white"))
                    .child("Change Server Icon")
                    .on_click(cx.listener(|this, _, _, cx| this.pick_server_icon(cx))),
            )
            .when(open.icon.is_some(), |this| {
                this.child(
                    div()
                        .id("server-settings-remove-icon")
                        .h(px(32.))
                        .px(px(11.))
                        .rounded(px(8.))
                        .border_1()
                        .border_color(color("--control-critical-secondary-border-default"))
                        .bg(color("--control-critical-secondary-background-default"))
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .text_size(px(14.))
                        .line_height(px(18.))
                        .font_weight(FontWeight(500.))
                        .text_color(color("--control-critical-secondary-text-default"))
                        .child("Remove Icon")
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(open) = this.server_settings.as_mut() {
                                open.icon = None;
                            }
                            cx.notify();
                        })),
                )
            });

        // Banner: "Server Icon Color" then the presets, 3 to a row (module 989433 `Ib`, `grid_EAKysR`).
        let icon_base = self.guild_banner_base(guild);
        let mut tiles: Vec<AnyElement> = Vec::new();
        let presets = std::iter::once(("Server Icon Color", None))
            .chain(BANNER_PRESETS.iter().map(|(name, hex)| (*name, Some(*hex))));
        for (name, hex) in presets {
            let base = hex.and_then(hex_rgb).unwrap_or(icon_base);
            let selected = match hex {
                None => open.custom_banner.is_none() && open.color.is_none(),
                Some(hex) => open.custom_banner.is_none() && open.color.as_deref() == Some(hex),
            };
            let picture = self.banner_image(base, 131, 62);
            tiles.push(
                div()
                    .id(SharedString::from(format!("server-banner-{name}")))
                    .relative()
                    .w(px(133.))
                    .h(px(64.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(color("--border-subtle"))
                    .cursor_pointer()
                    .child(img(picture).w(px(131.)).h(px(62.)).rounded(px(7.)))
                    .when(selected, |this| {
                        this.child(
                            div()
                                .absolute()
                                .top(px(-4.))
                                .left(px(-4.))
                                .w(px(139.))
                                .h(px(70.))
                                .rounded(px(10.))
                                .border_1()
                                .border_color(color("--brand-400")),
                        )
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(open) = this.server_settings.as_mut() {
                            open.color = hex.map(str::to_owned);
                            open.custom_banner = None;
                        }
                        cx.notify();
                    }))
                    .into_any_element(),
            );
        }
        let mut grid = div().flex().flex_col().gap(px(8.));
        let mut tiles = tiles.into_iter().peekable();
        while tiles.peek().is_some() {
            grid = grid.child(div().flex().gap(px(8.)).children(tiles.by_ref().take(3)));
        }

        // Traits: five fields, two to a row, each with its emoji button (module 989433 `I2`, `I0`).
        let emoji_button = self.images.get("emoji_button").cloned();
        let mut trait_rows = div().flex().flex_col().gap(px(8.));
        for row in 0..3 {
            let mut line = div().flex().gap(px(8.));
            for index in (row * 2)..(row * 2 + 2).min(5) {
                let editor = open.traits[index].clone();
                let emoji = open.trait_emoji[index]
                    .as_ref()
                    .and_then(|emoji| self.trait_emoji_image(emoji));
                let filled =
                    !editor.read(cx).text().is_empty() || open.trait_emoji[index].is_some();
                let probe = SharedString::from(format!("server-trait-emoji-{index}"));
                line = line.child(
                    div()
                        .w(px(204.))
                        .h(px(40.))
                        .rounded(px(8.))
                        .border_1()
                        .border_color(color("--input-border-default"))
                        .bg(color("--input-background-default"))
                        .pl(px(4.))
                        .pr(px(12.))
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .child(
                            div()
                                .id(probe.clone())
                                .relative()
                                .child(self.anchor_probe(probe.clone()))
                                .size(px(30.))
                                .rounded(px(4.))
                                .cursor_pointer()
                                .flex()
                                .items_center()
                                .justify_center()
                                .when_some(emoji.or(emoji_button.clone()), |this, picture| {
                                    this.child(img(picture).size(px(18.)))
                                })
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    let key = format!("server-trait-emoji-{index}");
                                    let anchor =
                                        this.tip_anchors.borrow().get(key.as_str()).copied();
                                    if let Some(bounds) = anchor {
                                        this.open_picker(
                                            super::picker::Target::Trait(index as u8),
                                            // The 18px button sits 6px into its 30px box.
                                            gpui::point(bounds.left() + px(6.), bounds.top()),
                                            window,
                                            cx,
                                        );
                                    }
                                })),
                        )
                        .child(div().flex_1().min_w(px(0.)).child(editor.clone()))
                        .when(filled, |this| {
                            this.child(
                                div()
                                    .id(SharedString::from(format!("server-trait-clear-{index}")))
                                    .cursor_pointer()
                                    .child(icon("search_clear", 16., "--icon-muted"))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if let Some(open) = this.server_settings.as_mut() {
                                            open.traits[index]
                                                .update(cx, |editor, _| editor.set_text(""));
                                            open.trait_emoji[index] = None;
                                        }
                                        cx.notify();
                                    })),
                            )
                        }),
                );
            }
            trait_rows = trait_rows.child(line);
        }

        // Private Profile beside the card non-members see, faded while the profile is public (module 989433 `I4`).
        let private_card = self.private_server_card(guild, open.color.as_deref(), 192.);
        let private_row = div()
            .flex()
            .gap(px(32.))
            .child(
                div()
                    .w(px(192.))
                    .flex()
                    .gap(px(24.))
                    .child(
                        div()
                            .w(px(120.))
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(label("Private Profile"))
                            .child(
                                div()
                                    .text_size(px(14.))
                                    .line_height(px(18.))
                                    .text_color(color("--text-subtle"))
                                    .child("When enabled, only server members can view profile content. Non-members won't be able to see this content unless they have an invite."),
                            ),
                    )
                    .child(
                        div()
                            .id("server-settings-private")
                            .cursor_pointer()
                            .child(super::create_channel::switch(private))
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(open) = this.server_settings.as_mut() {
                                    open.visibility = if !is_private(open.visibility) {
                                        VISIBILITY_RESTRICTED
                                    } else if open.saved.visibility == VISIBILITY_PUBLIC_WITH_RECRUITMENT {
                                        VISIBILITY_PUBLIC_WITH_RECRUITMENT
                                    } else {
                                        VISIBILITY_PUBLIC
                                    };
                                }
                                cx.notify();
                            })),
                    ),
            )
            .child(div().w(px(192.)).when(!private, |this| this.opacity(0.5)).child(private_card));

        div()
            .w(px(415.))
            .flex()
            .flex_col()
            .child(
                div()
                    .text_size(px(20.))
                    .line_height(px(24.))
                    .font_weight(FontWeight(600.))
                    .text_color(color("--text-strong"))
                    .child("Server Profile"),
            )
            .child(
                div()
                    .mt(px(8.))
                    .text_size(px(14.))
                    .line_height(px(18.))
                    .font_weight(FontWeight(500.))
                    .text_color(color("--text-default"))
                    .child("Customize how your server appears in invite links and, if enabled, in Server Discovery and Announcement Channel messages"),
            )
            .child(div().mt(px(40.)).child(Self::field_label("Name")).child(field(open.name.clone(), 40.)))
            .child(divider())
            .child(label("Icon"))
            .child(hint("We recommend an image of at least 512x512.").mb(px(8.)))
            .child(icon_buttons)
            .child(divider())
            .child(label("Banner").mb(px(8.)))
            .child(grid)
            .child(divider())
            .child(label("Traits"))
            .child(hint("Add up to 5 traits to show off your server\u{2019}s interests and personality.").mb(px(8.)))
            .child(trait_rows)
            .child(divider())
            .child(label("Description"))
            .child(hint("How did your server get started? Why should people join?").mb(px(8.)))
            .child(
                div()
                    .id("server-settings-description")
                    .cursor_text()
                    .on_click(cx.listener(|this, _, window, cx| {
                        if let Some(open) = this.server_settings.as_ref() {
                            let handle = gpui::Focusable::focus_handle(open.description.read(cx), cx);
                            window.focus(&handle, cx);
                        }
                    }))
                    .child(field(open.description.clone(), 89.)),
            )
            .child(divider())
            .child(self.server_games_section(cx))
            .child(divider())
            .child(private_row)
            .into_any_element()
    }

    /// Module 576055: the card non-members see for a private server, the banner over "Private Server".
    pub(super) fn private_server_card(
        &self,
        guild: Id,
        color_hex: Option<&str>,
        width: f32,
    ) -> AnyElement {
        let base = color_hex
            .and_then(hex_rgb)
            .unwrap_or_else(|| self.guild_banner_base(guild));
        let banner = self.banner_image(base, (width - 2.) as u32, 120);
        let known = self.stores.guilds.iter().find(|known| known.id == guild);
        // Module 576055 is given `name: null` here: no picture, a "?" in its place, as captured.
        let _ = known;
        let picture = None;
        let acronym = "?".to_owned();
        div()
            .w(px(width))
            .rounded(px(16.))
            .border_1()
            .border_color(color("--border-subtle"))
            .bg(color("--background-surface-highest"))
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(img(banner).w(px(width - 2.)).h(px(120.)).rounded_t(px(15.)))
            .child(
                div()
                    .mt(px(-34.))
                    .px(px(16.))
                    .child(self.profile_card_avatar(picture, acronym)),
            )
            .child(
                div()
                    .mt(px(8.))
                    .mb(px(8.))
                    .px(px(16.))
                    .text_size(px(20.))
                    .line_height(px(24.))
                    .font_weight(FontWeight(500.))
                    .text_color(color("--text-strong"))
                    .child(dc_intl::tr("Private Server")),
            )
            .child(
                div()
                    .mb(px(16.))
                    .px(px(16.))
                    .text_size(px(14.))
                    .line_height(px(18.))
                    .text_color(color("--text-subtle"))
                    .child(dc_intl::tr(
                        "The server has limited who can see this profile.",
                    )),
            )
            .into_any_element()
    }

    /// A page this client does not draw yet: its title, so the entry still lands somewhere visible.
    fn server_page_title(title: &'static str) -> AnyElement {
        div()
            .text_size(px(20.))
            .line_height(px(24.))
            .font_weight(FontWeight(600.))
            .text_color(color("--text-strong"))
            .child(title)
            .into_any_element()
    }

    pub(super) fn server_settings_layer(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let open = self.server_settings.as_ref()?;
        // The layer closes with its server.
        self.stores.guild(open.guild)?;
        let page = open.page;
        let dirty = self.server_settings_dirty(cx);
        let view = SidebarView::of(self.viewport.0);
        let nav = self.server_settings_nav(open.guild, page, view.narrow, cx);
        let content: AnyElement = match page {
            Page::Profile => self.server_profile_page(open, cx),
            Page::Tag => self.server_tag_page(open.guild, cx),
            Page::Engagement => self.server_engagement_page(open.guild, cx),
            Page::BoostPerks => self.server_boost_page(open.guild, cx),
            Page::Emoji => self.server_emoji_page(open.guild, cx),
            Page::Stickers => self.server_stickers_page(open.guild, cx),
            Page::Access => self.server_access_page(open.guild, cx),
            Page::Soundboard => self.server_sounds_page(open.guild, cx),
            Page::Members => self.server_members_page(open.guild, cx),
            Page::Roles => self.server_roles_page(open.guild, cx),
            Page::Invites => self.server_invites_page(open.guild, cx),
            Page::Integrations if open.webhooks.showing => {
                self.server_webhooks_page(open.guild, cx)
            }
            Page::Integrations if open.followed_open => self.followed_channels_page(open.guild, cx),
            Page::Integrations if open.app_open.is_some() => {
                let app = open.app_open.clone().unwrap_or_default();
                self.app_page(open.guild, &app, cx)
            }
            Page::Integrations => self.server_integrations_page(open.guild, cx),
            Page::AppDirectory
            | Page::GuildTheme
            | Page::OfficialMessages
            | Page::LinkedGameOrganization
            | Page::RoleSubscriptions
            | Page::GuildProducts
            | Page::Promo => {
                let facts = self.server_settings_nav_facts(open.guild);
                Self::server_page_title(super::server_settings_nav::page_label(page, &facts))
            }
            Page::SafetySetup => {
                let community = self.stores.guild(open.guild).is_some_and(|known| {
                    known.features.iter().any(|feature| feature == "COMMUNITY")
                });
                if community {
                    self.community_safety_page(open.guild, cx)
                } else {
                    self.server_safety_page(open.guild, cx)
                }
            }
            Page::AuditLog => self.server_audit_page(open.guild, cx),
            Page::Bans => self.server_bans_page(open.guild, cx),
            Page::AutoMod => self.server_automod_page(open.guild, cx),
            Page::Community => {
                let community = self.stores.guild(open.guild).is_some_and(|known| {
                    known.features.iter().any(|feature| feature == "COMMUNITY")
                });
                if community {
                    self.server_overview_page(open.guild, cx)
                } else {
                    self.server_community_page(open.guild, cx)
                }
            }
            Page::Onboarding => self.server_onboarding_page(open.guild, cx),
            Page::Insights => self.server_insights_page(open.guild, cx),
            Page::Welcome => self.server_welcome_page(open.guild, cx),
            Page::Landing => self.server_landing_page(open.guild, cx),
            Page::Template => self.server_template_page(open.guild, cx),
        };
        // ESC sits right of the content column: 835 beside Server Profile's card, 837 after the wide custom pages,
        // after `contentColumn_jnk11m` on the others.
        let pane_w = view.content;
        let close_left = match page {
            Page::Profile => view.tools_after(835.),
            Page::Members | Page::Landing => view.tools_after(837.),
            _ => view.tools_left,
        };
        // Custom pages (Invites) put ESC 32px higher: their scroller starts at the window's top.
        let close_top = if matches!(
            page,
            Page::Invites | Page::Members | Page::AuditLog | Page::Landing
        ) {
            0.
        } else {
            32.
        };
        let bare = page == Page::Profile && !open.loaded;
        let preview = (page == Page::Profile && open.loaded).then(|| {
            let name = open.name.read(cx).text().to_owned();
            let body = self.server_preview_body(cx);
            div().w(px(300.)).flex_none().children(self.invite_preview(
                open.guild,
                open.color.as_deref().and_then(hex_rgb),
                Some(open.custom_banner.as_deref()),
                Some(name),
                body,
                cx,
            ))
        });
        let close = close_tools(
            "server-settings-close",
            cx.listener(|this, _, _, cx| {
                if this.server_settings_dirty(cx) {
                    this.shake_server_settings_notice(cx);
                    return;
                }
                if this
                    .server_settings
                    .as_ref()
                    .is_some_and(|open| open.page == Page::Onboarding)
                {
                    this.onboarding_leave(cx);
                }
                this.server_settings = None;
                cx.notify();
            }),
        );
        let access_bar = match page {
            Page::Access => self.access_bar(open.guild, cx),
            Page::Welcome => Some(super::server_access::AccessBar {
                message: self.welcome_bar_message().to_owned(),
                save: Some(("Try Again", false)),
            }),
            Page::Landing => {
                self.landing_bar_message()
                    .map(|message| super::server_access::AccessBar {
                        message,
                        save: Some(("Save Changes", false)),
                    })
            }
            _ => None,
        };
        let save_disabled = access_bar
            .as_ref()
            .and_then(|bar| bar.save)
            .is_some_and(|(_, disabled)| disabled);
        let save_hidden = access_bar.as_ref().is_some_and(|bar| bar.save.is_none());
        let is_saving = page == Page::Roles
            && open
                .roles
                .as_ref()
                .is_some_and(|roles| roles.saving_pending > 0);
        let notice_message = self.access_error_text().unwrap_or_else(|| {
            access_bar.as_ref().map_or_else(
                || "Careful \u{2014} you have unsaved changes!".to_owned(),
                |bar| bar.message.clone(),
            )
        });
        let notice_save_label = access_bar.as_ref().and_then(|bar| bar.save).map_or(
            if page == Page::Onboarding {
                "Save"
            } else {
                "Save Changes"
            },
            |(label, _)| label,
        );
        let notice = notice_frame(
            dirty,
            &notice_message,
            notice_save_label,
            save_hidden,
            save_disabled,
            open.notice_shake_until,
            open.notice_shake_count,
        )
        .map(|pose| {
            let save_blocked = pose.save_disabled || is_saving || !pose.interactive;
            let save_content: AnyElement = if is_saving {
                motion::keep_animating();
                let dots = (0..3).map(|idx| {
                    let (opacity, scale) = motion::typing_dot(idx, true);
                    let size = 6. * scale;
                    div()
                        .size(px(size))
                        .rounded_full()
                        .bg(gpui::white())
                        .opacity(opacity)
                });
                div()
                    .h(px(16.))
                    .px(px(16.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(4.))
                    .children(dots)
                    .into_any_element()
            } else {
                pose.save_label.clone().into_any_element()
            };
            div()
                .absolute()
                .left(px(pose.shake_x))
                .bottom(px(-pose.offset_y - pose.shake_y))
                .w_full()
                .max_w(px(740.))
                .px(px(20.))
                .pb(px(20.))
                .opacity(pose.opacity)
                .child(
                    div()
                        .h(px(54.))
                        .pl(px(16.))
                        .pr(px(10.))
                        .rounded(px(8.))
                        .border_1()
                        .border_color(if pose.shaking {
                            color("--status-danger")
                        } else {
                            color("--border-subtle")
                        })
                        .bg(if pose.shaking {
                            color("--background-feedback-critical")
                        } else {
                            color("--background-surface-highest")
                        })
                        .shadow(vec![gpui::BoxShadow {
                            color: gpui::hsla(0., 0., 0., 0.24),
                            offset: gpui::point(px(0.), px(2.)),
                            blur_radius: px(10.),
                            spread_radius: px(0.),
                            inset: false,
                        }])
                        .flex()
                        .items_center()
                        .child(
                            div()
                                .flex_1()
                                .text_size(px(16.))
                                .line_height(px(20.))
                                .font_weight(FontWeight(500.))
                                .text_color(gpui::white())
                                .child(pose.message),
                        )
                        .child(
                            div()
                                .id("server-settings-reset")
                                .w(px(60.))
                                .h(px(32.))
                                .rounded(px(8.))
                                .when(!is_saving && pose.interactive, |this| {
                                    this.cursor_pointer().hover(|style| {
                                        style.text_decoration_1()
                                    })
                                })
                                .when(is_saving, |this| this.opacity(0.5))
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(px(14.))
                                .font_weight(FontWeight(500.))
                                .text_color(if pose.shaking {
                                    gpui::white().into()
                                } else {
                                    color("--text-brand")
                                })
                                .child("Reset")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if is_saving || !pose.interactive {
                                        return;
                                    }
                                    if let Some(open) = this.server_settings.as_mut() {
                                        open.notice_shake_until = None;
                                        open.notice_shake_count = 0;
                                    }
                                    match this
                                        .server_settings
                                        .as_ref()
                                        .map(|open| (open.page, open.guild))
                                    {
                                        Some((Page::Roles, _)) => this.reset_roles(cx),
                                        Some((Page::Template, guild)) => {
                                            this.reset_template(guild, cx)
                                        }
                                        Some((Page::Integrations, guild)) => {
                                            this.reset_webhook(guild, cx)
                                        }
                                        Some((Page::Engagement, _)) => this.reset_engagement(cx),
                                        Some((Page::Access, guild)) => this.reset_access(guild, cx),
                                        Some((Page::Community, _)) => this.reset_overview(cx),
                                        Some((Page::BoostPerks, _)) => this.reset_boost(cx),
                                        Some((Page::Tag, _)) => this.reset_tag(cx),
                                        Some((Page::Onboarding, _)) => this.reset_onboarding(cx),
                                        Some((Page::Welcome, guild)) => {
                                            this.reset_welcome(guild, cx)
                                        }
                                        Some((Page::Landing, guild)) => this.reset_landing(guild),
                                        _ => this.reset_server_settings(cx),
                                    }
                                })),
                        )
                        .child(
                            div()
                                .id("server-settings-save")
                                .ml(px(10.))
                                .h(px(32.))
                                .min_w(px(60.))
                                .justify_center()
                                .px(px(11.))
                                .rounded(px(8.))
                                .bg(color("--control-connected-background-default"))
                                .when(!save_blocked, |this| {
                                    this.cursor_pointer().hover(|style| {
                                        style.bg(color("--control-connected-background-hover"))
                                    })
                                })
                                .flex()
                                .items_center()
                                .text_size(px(14.))
                                .font_weight(FontWeight(500.))
                                .text_color(gpui::white())
                                .when(pose.save_hidden, |this| this.hidden())
                                .when(pose.save_disabled, |this| this.opacity(0.5))
                                .child(save_content)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if save_blocked {
                                        return;
                                    }
                                    if let Some(open) = this.server_settings.as_mut() {
                                        open.notice_shake_until = None;
                                        open.notice_shake_count = 0;
                                    }
                                    match this
                                        .server_settings
                                        .as_ref()
                                        .map(|open| (open.page, open.guild))
                                    {
                                        Some((Page::Roles, _)) => this.save_roles(cx),
                                        Some((Page::Template, guild)) => {
                                            this.save_template(guild, cx)
                                        }
                                        Some((Page::Integrations, guild)) => {
                                            this.save_webhook(guild, cx)
                                        }
                                        Some((Page::Engagement, guild)) => {
                                            this.save_engagement(guild, cx)
                                        }
                                        Some((Page::Access, guild)) => this.save_access(guild, cx),
                                        Some((Page::BoostPerks, guild)) => {
                                            this.save_boost(guild, cx)
                                        }
                                        Some((Page::Community, guild)) => {
                                            this.save_overview(guild, cx)
                                        }
                                        Some((Page::Tag, guild)) => this.save_tag(guild, cx),
                                        Some((Page::Onboarding, _)) => this.save_onboarding(cx),
                                        Some((Page::Welcome, guild)) => {
                                            this.retry_welcome(guild, cx)
                                        }
                                        Some((Page::Landing, guild)) => this.save_landing(guild),
                                        _ => this.save_server_settings(cx),
                                    }
                                })),
                        ),
                )
        });
        // The role editor fills the panel itself (`page_cKeB2a`): its role column and its own scroller.
        let raw = page == Page::Roles && open.role.is_some();
        let body: AnyElement = if page == Page::Members {
            // `settingsVerticalScroller_mg3aTC` holding `settingsHorizontalScroller_mg3aTC`: the 1000px column scrolls
            // sideways in an 844px window whose 16px `auto_tqapBM` gutter sits under the table.
            div()
                .id("server-members-scroller")
                .size_full()
                .pt(px(32.))
                .overflow_y_scroll()
                .track_scroll(&open.scroll)
                .child(
                    div()
                        .relative()
                        .w_full()
                        .max_w(px(844.))
                        .pb(px(16.))
                        .child(
                            div()
                                .id("server-members-hscroller")
                                .w_full()
                                .overflow_x_scroll()
                                .track_scroll(&open.members_hscroll)
                                .flex()
                                .items_start()
                                .child(content),
                        )
                        .child(super::settings::auto_scrollbar_x(
                            open.members_hscroll.clone(),
                        )),
                )
                .into_any_element()
        } else if raw {
            div()
                .size_full()
                .pt(px(32.))
                .child(div().h_full().w_full().max_w(px(700.)).child(content))
                .into_any_element()
        } else {
            div()
                .id("server-settings-scroller")
                .mt(px(32.))
                .w_full()
                .h_full()
                .overflow_y_scroll()
                .track_scroll(&open.scroll)
                .flex()
                // Stretched, the page would be exactly as tall as the scroller and never scroll.
                .items_start()
                .child(
                    div()
                        .w_full()
                        // `I7` puts its spinner and `IJ` in place of `content_mL61Cw` and its padding.
                        .when(!bare, |this| {
                            this.pt(px(60.))
                                .px(px(40.))
                                .pb(px(if page == Page::Landing { 128. } else { 100. }))
                        })
                        .flex()
                        .gap(px(40.))
                        // `contentColumn_jnk11m` inside its 40px padding, except beside the card.
                        .child(if matches!(page, Page::Profile | Page::Landing) {
                            content
                        } else {
                            div()
                                .flex_none()
                                .w(px((view.column - 80.).max(0.)))
                                .min_w(px(0.))
                                .child(content)
                                .into_any_element()
                        })
                        // The preview's column; the card itself stays put (below).
                        .when(preview.is_some(), |this| {
                            this.child(div().w(px(300.)).flex_none())
                        }),
                )
                .into_any_element()
        };
        let body = if page == Page::Landing {
            div()
                .relative()
                .h_full()
                .child(body)
                .children(self.landing_checklist(open.guild, cx))
                .into_any_element()
        } else {
            body
        };
        // A layer of the layer stack: it enters from `scale(1.1)` and opacity 0 (module 596339).
        let pose = crate::ui::motion::layer_pose("server-settings");
        Some(
            deferred(
                div()
                    .parity("server-settings")
                    .id("server-settings")
                    .opacity(pose.opacity)
                    .paint_scale(pose.scale, gpui::point(0.5, 0.5))
                    .occlude()
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .bg(solid("--background-base-lowest"))
                    .flex()
                    .child(
                        sidebar_region(view)
                            .child(
                                div()
                                    .id("server-settings-sidebar")
                                    .size_full()
                                    .bg(solid("--background-base-lowest"))
                                    .pr(px(8.))
                                    .overflow_y_scroll()
                                    .track_scroll(&open.sidebar_scroll)
                                    .flex()
                                    .justify_end()
                                    // Not stretched, or the list could never be taller than the window and scroll.
                                    .items_start()
                                    .child(nav),
                            )
                            .child(super::scrollbar::thin_vertical_fade(
                                open.sidebar_scroll.clone(),
                            )),
                    )
                    .child(
                        content_region(view)
                            .child(body)
                            .when(!raw, |this| {
                                this.child(super::scrollbar::auto_vertical_fade(
                                    open.scroll.clone(),
                                ))
                            })
                            // The preview card and ESC hold their place while the page scrolls, clamped inside the pane.
                            .children(preview.map(|preview| {
                                let preview_left = 495_f32.min((pane_w - 316.).max(200.));
                                div()
                                    .absolute()
                                    .left(px(preview_left))
                                    .top(px(92.))
                                    .child(preview)
                            }))
                            .child(
                                div()
                                    .absolute()
                                    .left(px(close_left))
                                    .top(px(close_top))
                                    .child(close),
                            )
                            .children(notice)
                            .children(self.onboarding_notice(open.guild, cx)),
                    )
                    .children(self.settings_impersonate_bar(open.guild, cx))
                    .child(div().absolute().top_0().right_0().child(window_controls())),
            )
            .with_priority(1)
            .into_any_element(),
        )
    }

    /// "Delete '{name}'" (`design/dom/modals/delete-server-darker-cozy.json`): the server's name typed back under
    /// "Enter server name", then `POST /guilds/{id}/delete`; a wrong name says `c2/DS/`.
    pub(super) fn delete_server_modal(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let open = self.server_settings.as_ref()?;
        let (field, _) = open.delete_name.as_ref()?;
        let guild = open.guild;
        let name = self
            .stores
            .guilds
            .iter()
            .find(|known| known.id == guild)?
            .name
            .clone();
        // Not in the pinned client: AlwaysTrust's `noDeleteSafety` asks its own question, with no name to type.
        if super::plugin_hooks::server_delete_safety() == super::plugin_hooks::DeleteSafety::Confirm
        {
            return Some(Self::plugin_delete_server_modal(guild, cx));
        }
        let wrong = open.delete_wrong;
        let body = div()
            .flex()
            .flex_col()
            .child(Self::field_label("Enter server name"))
            .child(
                div()
                    .h(px(40.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(if wrong {
                        color("--text-feedback-critical")
                    } else {
                        color("--input-border-default")
                    })
                    .bg(color("--input-background-default"))
                    .px(px(12.))
                    .flex()
                    .items_center()
                    .child(div().w_full().child(field.clone())),
            )
            .when(wrong, |this| {
                this.child(
                    div()
                        .mt(px(8.))
                        .text_size(px(12.))
                        .line_height(px(16.))
                        .text_color(color("--text-feedback-critical"))
                        .child("You didn't enter the server name correctly"),
                )
            })
            .into_any_element();
        let typed_name = name.clone();
        Some(super::modal::render(
            super::modal::Spec {
                id: "delete-server-modal",
                title: format!("Delete '{name}'").into(),
                subtitle: Some(
                    div()
                        .flex()
                        .flex_wrap()
                        .child("Are you sure you want to delete\u{a0}")
                        .child(div().font_weight(FontWeight(600.)).child(name.clone()))
                        .child("? This action cannot be undone.")
                        .into_any_element(),
                ),
                body: Some(body),
                buttons: vec![
                    super::modal::button(
                        "delete-server-cancel",
                        "Cancel",
                        super::modal::Tone::Secondary,
                        |this, _, _| {
                            if let Some(open) = this.server_settings.as_mut() {
                                open.delete_name = None;
                                open.delete_wrong = false;
                            }
                        },
                    ),
                    super::modal::button(
                        "delete-server-confirm",
                        "Delete Server",
                        super::modal::Tone::Critical,
                        move |this, _, cx| {
                            let Some(open) = this.server_settings.as_mut() else {
                                return;
                            };
                            let typed = open
                                .delete_name
                                .as_ref()
                                .map(|(field, _)| field.read(cx).text().to_owned())
                                .unwrap_or_default();
                            if typed != typed_name {
                                open.delete_wrong = true;
                                return;
                            }
                            let _ = this.requests.send(delete_guild_request(guild));
                            this.server_settings = None;
                            this.select_home(None);
                        },
                    ),
                ],
                close: Box::new(|this, _, _| {
                    if let Some(open) = this.server_settings.as_mut() {
                        open.delete_name = None;
                        open.delete_wrong = false;
                    }
                }),
            },
            cx,
        ))
    }
}

impl Root {
    /// AlwaysTrust's `HandleGuildDeleteModal` with `confirmModal` (Vencord `src/plugins/alwaysTrust`): "Delete server?",
    /// then the same delete as the pinned dialog.
    fn plugin_delete_server_modal(guild: Id, cx: &mut Context<Self>) -> AnyElement {
        let close = |this: &mut Root| {
            if let Some(open) = this.server_settings.as_mut() {
                open.delete_name = None;
                open.delete_wrong = false;
            }
        };
        super::modal::render(
            super::modal::Spec {
                id: "delete-server-plugin-modal",
                title: "Delete server?".into(),
                subtitle: Some(
                    div()
                        .child("It's permanent, if that wasn't obvious.")
                        .into_any_element(),
                ),
                body: None,
                buttons: vec![
                    super::modal::button(
                        "delete-server-plugin-cancel",
                        "Cancel",
                        super::modal::Tone::Secondary,
                        move |this, _, _| close(this),
                    ),
                    super::modal::button(
                        "delete-server-plugin-confirm",
                        "Delete",
                        super::modal::Tone::Critical,
                        move |this, _, _| {
                            let _ = this.requests.send(delete_guild_request(guild));
                            this.server_settings = None;
                            this.select_home(None);
                        },
                    ),
                ],
                close: Box::new(move |this, _, _| close(this)),
            },
            cx,
        )
    }
}

/// `--custom-standard-sidebar-view-sidebar-total-width`: the nav's width and the sidebar region's flex basis.
pub(super) const SIDEBAR_TOTAL_WIDTH: f32 = 264.;
/// `contentRegion_jnk11m`'s flex basis.
const CONTENT_REGION_BASIS: f32 = 800.;
/// The `@media (max-width:780px)` block of the `_jnk11m` sheet.
const NARROW_MAX_WIDTH: f32 = 780.;
/// `contentRegionScroller_jnk11m` is `scrollbarGutterStable_tqapBM auto_tqapBM`: a 16px gutter is always kept.
const CONTENT_GUTTER: f32 = 16.;
/// `toolsContainer_jnk11m` (`flex: 0 0 36px`) and its `margin-inline-end: 21px` inside the content scroller.
const TOOLS_WIDTH: f32 = 36.;
const TOOLS_END_MARGIN: f32 = 21.;
/// `contentColumn_jnk11m`: `flex: 1 1 auto`, `min-width: 460px`, `max-width: 740px`.
const COLUMN_MIN: f32 = 460.;
const COLUMN_MAX: f32 = 740.;

/// The regions of `standardSidebarView_jnk11m` in a window `width` px wide. Above 780px `sidebarRegion` is
/// `flex: 1 0 264px` and `contentRegion` `flex: 1 1 800px`, so both take half of any width past 1064 and only the
/// content shrinks below it; at 780px and under they are 30% and 70%. The content column and the tools share the
/// content scroller less its gutter, the column taking what the tools leave up to 740; under 780px the column fills the
/// scroller and the tools are pinned to the region's right edge. `column` and `tools_left` are from the region's left.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct SidebarView {
    pub(super) sidebar: f32,
    pub(super) content: f32,
    pub(super) column: f32,
    pub(super) tools_left: f32,
    pub(super) narrow: bool,
}

impl SidebarView {
    pub(super) fn of(width: f32) -> Self {
        let width = width.max(0.);
        if width <= NARROW_MAX_WIDTH {
            let sidebar = width * 0.3;
            let content = width - sidebar;
            return Self {
                sidebar,
                content,
                column: (content - CONTENT_GUTTER).max(0.),
                tools_left: (content - TOOLS_WIDTH).max(0.),
                narrow: true,
            };
        }
        let free = width - SIDEBAR_TOTAL_WIDTH - CONTENT_REGION_BASIS;
        let (sidebar, content) = if free >= 0. {
            (
                SIDEBAR_TOTAL_WIDTH + free / 2.,
                CONTENT_REGION_BASIS + free / 2.,
            )
        } else {
            (SIDEBAR_TOTAL_WIDTH, width - SIDEBAR_TOTAL_WIDTH)
        };
        let column = (content - CONTENT_GUTTER - TOOLS_WIDTH - TOOLS_END_MARGIN)
            .clamp(COLUMN_MIN, COLUMN_MAX);
        Self {
            sidebar,
            content,
            column,
            tools_left: column,
            narrow: false,
        }
    }

    /// The tools of a page whose own column is wider than `contentColumn_jnk11m` (Server Profile beside its card),
    /// at `left` while the region has room for them there.
    pub(super) fn tools_after(self, left: f32) -> f32 {
        if self.narrow {
            return self.tools_left;
        }
        let room = self.content - CONTENT_GUTTER - TOOLS_WIDTH - TOOLS_END_MARGIN;
        left.min(room.max(COLUMN_MIN))
    }
}

/// The shell's backgrounds are plain `background: var(--background-base-*)` with no `--background-gradient-*` form,
/// so under a colour theme they are the opaque mixed palette colour, never the translucent layer laid on the
/// window's gradient (which let the main window's backdrop and its rail and channel list shades show through).
pub(super) fn solid(token: &str) -> gpui::Rgba {
    super::settings::client_theme::solid(token)
}

/// `sidebarRegion_jnk11m`: `flex: 1 0 264px`, or `flex: 1 1 30%` from 0 under 780px.
pub(super) fn sidebar_region(view: SidebarView) -> gpui::Div {
    div()
        .relative()
        .h_full()
        .flex_grow(1.)
        .map(|this| {
            if view.narrow {
                this.flex_shrink(1.)
                    .flex_basis(gpui::relative(0.3))
                    .min_w(px(0.))
            } else {
                this.flex_shrink_0()
                    .flex_basis(px(SIDEBAR_TOTAL_WIDTH))
                    .min_w(px(SIDEBAR_TOTAL_WIDTH))
            }
        })
}

/// `contentRegion_jnk11m`: `flex: 1 1 800px` (`70%` under 780px) on `--background-base-low`.
pub(super) fn content_region(view: SidebarView) -> gpui::Div {
    div()
        .relative()
        .h_full()
        .flex_grow(1.)
        .flex_shrink(1.)
        .map(|this| {
            if view.narrow {
                this.flex_basis(gpui::relative(0.7))
            } else {
                this.flex_basis(px(CONTENT_REGION_BASIS))
            }
        })
        .min_w(px(0.))
        .bg(solid("--background-base-low"))
}

/// `toolsContainer_jnk11m` holding the close button (`closeButton_e76OBR`: 36px, 2px border, `--interactive-*`
/// colours) and its `ESC` keybind (`keybind_e76OBR`: 6px under it, centred, `body-xs/semibold`).
pub(super) fn close_tools(
    id: &'static str,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> gpui::Div {
    let group = SharedString::from(format!("{id}-tools"));
    div()
        .group(group.clone())
        .pt(px(60.))
        .w(px(TOOLS_WIDTH))
        .flex()
        .flex_col()
        .items_center()
        .child(
            div()
                .id(id)
                .size(px(36.))
                .flex_none()
                .rounded_full()
                .border_2()
                .border_color(color("--interactive-text-default"))
                .cursor_pointer()
                .flex()
                .items_center()
                .justify_center()
                .hover(|style| {
                    style
                        .bg(color("--interactive-background-hover"))
                        .border_color(color("--interactive-text-hover"))
                })
                .active(|style| {
                    style
                        .bg(color("--interactive-background-active"))
                        .border_color(color("--interactive-text-active"))
                })
                .child(
                    icon("settings_esc_close", 18., "--interactive-text-default")
                        .group_hover(group.clone(), |style| {
                            style.text_color(color("--interactive-text-hover"))
                        }),
                )
                .on_click(on_click),
        )
        .child(
            div()
                .mt(px(6.))
                .text_size(px(12.))
                .line_height(px(16.))
                .font_weight(FontWeight(600.))
                .text_color(color("--interactive-text-default"))
                .group_hover(group, |style| {
                    style.text_color(color("--interactive-text-hover"))
                })
                .child("ESC"),
        )
}

/// `deleteGuild` (module 727419): `POST /guilds/{id}/delete` (`GUILD_DELETE`, module 652215), which is the route that
/// takes the MFA step; the plain `DELETE /guilds/{id}` is not what the official client sends.
fn delete_guild_request(guild: Id) -> Request {
    Request::Rest {
        key: None,
        method: reqwest::Method::POST,
        route: format!("/guilds/{guild}/delete"),
        body: None,
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn deleting_a_server_is_the_official_post() {
        let super::Request::Rest {
            method,
            route,
            body,
            ..
        } = super::delete_guild_request(42)
        else {
            panic!("not rest");
        };
        assert_eq!(method, reqwest::Method::POST);
        assert_eq!(route, "/guilds/42/delete");
        assert!(body.is_none());
    }

    use super::*;

    #[test]
    fn the_regions_split_as_the_standard_sidebar_view_does() {
        // `guild-soundboard-darker-cozy.json` at 1280: sidebar region 372, content region 372..1280, the column
        // 740 wide and the tools at 1112.
        let at_1280 = SidebarView::of(1280.);
        assert_eq!((at_1280.sidebar, at_1280.content), (372., 908.));
        assert_eq!(at_1280.column, 740.);
        assert_eq!(at_1280.sidebar + at_1280.tools_left, 1112.);
        assert!(!at_1280.narrow);
        // Maximized on 1920: half of the 856 past 1064 to each region; the column stops at 740.
        let at_1920 = SidebarView::of(1920.);
        assert_eq!((at_1920.sidebar, at_1920.content), (692., 1228.));
        assert_eq!((at_1920.column, at_1920.tools_left), (740., 740.));
        // 2560: still 740, the rest of the region stays empty.
        let at_2560 = SidebarView::of(2560.);
        assert_eq!((at_2560.sidebar, at_2560.content), (1012., 1548.));
        assert_eq!(at_2560.column, 740.);
        // At 1064 the bases fit exactly.
        assert_eq!(SidebarView::of(1064.).sidebar, 264.);
        assert_eq!(SidebarView::of(1064.).column, 727.);
    }

    #[test]
    fn below_the_bases_only_the_content_shrinks() {
        // The 940px minimum window: the sidebar keeps 264, the column gives way to the gutter and the tools.
        let at_940 = SidebarView::of(940.);
        assert_eq!((at_940.sidebar, at_940.content), (264., 676.));
        assert_eq!((at_940.column, at_940.tools_left), (603., 603.));
        // 781: the column is held at its 460 minimum.
        let at_781 = SidebarView::of(781.);
        assert_eq!((at_781.sidebar, at_781.content), (264., 517.));
        assert_eq!(at_781.column, 460.);
        assert!(!at_781.narrow);
    }

    #[test]
    fn under_780_the_regions_are_thirty_and_seventy_percent() {
        let at_700 = SidebarView::of(700.);
        assert!(at_700.narrow);
        assert!((at_700.sidebar - 210.).abs() < 1e-3 && (at_700.content - 490.).abs() < 1e-3);
        // The column fills the scroller less its gutter; the tools sit on the region's right edge.
        assert!((at_700.column - 474.).abs() < 1e-3);
        assert!((at_700.tools_left - 454.).abs() < 1e-3);
        assert!(SidebarView::of(780.).narrow);
    }

    #[test]
    fn wide_pages_keep_their_tools_while_there_is_room() {
        assert_eq!(SidebarView::of(1920.).tools_after(835.), 835.);
        assert_eq!(SidebarView::of(1280.).tools_after(835.), 835.);
        // 940: 676 - 16 - 36 - 21.
        assert_eq!(SidebarView::of(940.).tools_after(835.), 603.);
        assert!((SidebarView::of(700.).tools_after(835.) - 454.).abs() < 1e-3);
    }

    #[test]
    fn the_profile_round_trips_as_module_9994_maps_it() {
        let body = serde_json::json!({
            "name": "cloudcord fixture",
            "description": "",
            "icon_hash": null,
            "custom_banner_hash": null,
            "brand_color_primary": "",
            "visibility": 2,
            "traits": [{"label": "chill", "position": 3, "emoji_name": "fire", "emoji_id": null}],
            "game_application_ids": ["363445589247131668"],
        });
        let values = Values::from_profile(&body);
        // An empty brand color reads as none (`wr`), and Private Profile is on for RESTRICTED.
        assert_eq!(values.color, None);
        assert!(is_private(values.visibility));
        assert!(is_private(0));
        assert!(!is_private(VISIBILITY_PUBLIC_WITH_RECRUITMENT));
        assert_eq!(values.traits[3].0, "chill");
        let sent = values.body();
        // `ow` sends only labelled traits, with their position, and every other field as held.
        assert_eq!(
            sent["traits"],
            serde_json::json!([{"label": "chill", "position": 3, "emoji_id": null, "emoji_name": "fire", "emoji_animated": false}])
        );
        assert_eq!(sent["brand_color_primary"], serde_json::Value::Null);
        assert_eq!(sent["visibility"], 2);
        assert_eq!(
            sent["game_application_ids"],
            serde_json::json!(["363445589247131668"])
        );
    }

    #[test]
    fn presets_parse() {
        assert_eq!(hex_rgb("#029FFC"), Some([2, 159, 252]));
        assert!(BANNER_PRESETS.iter().all(|(_, hex)| hex_rgb(hex).is_some()));
    }

    #[test]
    fn save_notice_springs_in_anticipates_on_leave_and_unmounts() {
        motion::reset_for_tests();
        NOTICE_MOTION.with(|cell| *cell.borrow_mut() = NoticeMotion::default());

        motion::freeze(Some(0.));
        motion::begin_frame(false);
        assert!(notice_frame(false, "", "", false, false, None, 0).is_none());

        // Enter: starts near 0 opacity and offset below rest.
        let p0 = notice_frame(true, "Unsaved!", "Save Changes", false, false, None, 0)
            .expect("notice mounts when dirty");
        assert!(p0.offset_y > 50.);

        // After ~400ms the spring settles near rest.
        motion::freeze(Some(400.));
        motion::begin_frame(false);
        let p1 = notice_frame(true, "Unsaved!", "Save Changes", false, false, None, 0)
            .expect("notice stays mounted");
        assert!(p1.offset_y.abs() < 8.);
        assert!(p1.opacity > 0.9);

        // Leave: anticipation bounce holds the notice visible past t=0 and nudges slightly upward.
        motion::freeze(Some(450.));
        motion::begin_frame(false);
        let p_leave = notice_frame(false, "", "", false, false, None, 0)
            .expect("notice stays mounted during leave");
        assert_eq!(p_leave.message, "Unsaved!");
        assert!(!p_leave.interactive);

        motion::freeze(Some(530.));
        motion::begin_frame(false);
        let p_bounce = notice_frame(false, "", "", false, false, None, 0)
            .expect("notice visible during anticipation");
        assert!(p_bounce.offset_y < 0., "expected upward anticipation bounce");

        // After exit spring settles, the notice unmounts cleanly.
        for step in (600..=2600).step_by(50) {
            motion::freeze(Some(step as f64));
            motion::begin_frame(false);
            if notice_frame(false, "", "", false, false, None, 0).is_none() {
                motion::freeze(None);
                return;
            }
        }
        motion::freeze(None);
        panic!("save notice never finished leaving");
    }
}
