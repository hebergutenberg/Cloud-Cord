//! Member channel browser: 624186, 406997, 543465 and 816662.
pub(super) mod customize;
mod preview;
use super::{Root, color, editor_style, icon};
use crate::ui::motion::Transitions as _;
use crate::{
    editor::{Editor, EditorEvent},
    net::Request,
    parity::Parity,
};
pub(in crate::ui) use customize::Section;
use dc_state::{Channel, ChannelKind, Guild, Id, permissions};
use gpui::{
    AnyElement, Context, Entity, Focusable, FontWeight, IntoElement, ScrollHandle, SharedString,
    Subscription, div, img, prelude::*, px,
};
use serde_json::json;
use std::collections::BTreeMap;

const OPT_IN: u64 = 4096;
const FAVORITE: u64 = 2048;
const OPT_IN_GUILD: u64 = 16384;
const INTRO: u16 = 98;
const NEW_BADGE: u16 = 133;
const INTRO_ART: &str = "https://discord.com/assets/b755a73425584e3c.svg";
const ONBOARDING: &str = "channel-browser:onboarding:";
const INTRO_TITLE: &str = "Choose Your Channels";
const INTRO_DESCRIPTION: &str =
    "Customize what's on your channel list, so you see just the stuff you care about.";

pub(super) struct Browser {
    guild: Id,
    pub(super) search: Entity<Editor>,
    _events: Subscription,
    query: String,
    scroll: ScrollHandle,
    preview_width: f32,
    resize_from: Option<(f32, f32)>,
    action_focus: BTreeMap<Id, gpui::FocusHandle>,
    /// The tab of Channels & Roles (`nb`'s `selectedSection`).
    pub(super) section: Section,
    /// `nf`'s `o`: the options picked on this visit, per prompt, for the help line.
    picked: BTreeMap<Id, Vec<Id>>,
    /// `nf`'s `s`: prompts whose last answer was refused removal (the asterisk is underlined).
    refused: std::collections::BTreeSet<Id>,
    customize_scroll: ScrollHandle,
}

fn has_prompts(guild: &Guild) -> bool {
    guild
        .features
        .iter()
        .any(|feature| feature == "GUILD_ONBOARDING_HAS_PROMPTS")
}

fn label(guild: &Guild) -> &'static str {
    if has_prompts(guild) {
        dc_intl::tr("Channels & Roles")
    } else {
        dc_intl::tr("Browse Channels")
    }
}

/// `nv`: the page header, the channel list icon and the page's name.
fn browser_header(guild: &Guild) -> gpui::Div {
    div()
        .parity_below("browser-header", 1.)
        .h(px(50.))
        .flex_none()
        .relative()
        .pt(px(1.))
        // `.header_xTP3zy` (`container_ybUK7Z`): a 1px `--app-frame-border` top border over the page's background.
        .child(super::settings::client_theme::frame_border_overlay(
            super::settings::client_theme::BorderOver::Painted,
        ))
        .px(px(20.))
        .border_b_1()
        .border_color(color("--border-subtle"))
        .flex()
        .items_center()
        .child(
            div()
                .size(px(32.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .child(icon("channel_browse", 20., "--icon-muted")),
        )
        .child(
            div()
                .text_size(px(16.))
                .line_height(px(20.))
                .font_weight(FontWeight(500.))
                .text_color(color("--text-strong"))
                .child(label(guild)),
        )
}

fn follows(flags: u64) -> bool {
    flags & OPT_IN != 0
}

fn follows_channel(settings: &dc_state::guild_settings::GuildSettings, channel: &Channel) -> bool {
    settings
        .channels
        .get(&channel.id)
        .is_some_and(|entry| follows(entry.flags))
        || channel.parent_id.is_some_and(|parent| {
            settings
                .channels
                .get(&parent)
                .is_some_and(|entry| follows(entry.flags))
        })
}

fn follow_flags(flags: u64, on: bool) -> u64 {
    if on {
        flags | OPT_IN
    } else {
        flags & !(OPT_IN | FAVORITE)
    }
}

pub(super) fn legacy_selection(
    guild: &Guild,
    settings: &dc_state::guild_settings::GuildSettings,
) -> bool {
    settings.flags & OPT_IN_GUILD == 0
        && guild.my_flags & 2 == 0
        && !settings
            .channels
            .values()
            .any(|channel| follows(channel.flags))
}

fn follow_changes(
    settings: &dc_state::guild_settings::GuildSettings,
    legacy: bool,
    channel: &Channel,
    available: impl Iterator<Item = Id>,
    defaults: &[Id],
) -> BTreeMap<Id, u64> {
    let old = |id| settings.channels.get(&id).map_or(0, |entry| entry.flags);
    if legacy {
        available
            .filter(|id| *id != channel.id)
            .chain((channel.kind == ChannelKind::Category).then_some(channel.id))
            .chain(defaults.iter().copied())
            .map(|id| (id, follow_flags(old(id), true)))
            .collect()
    } else {
        BTreeMap::from([(
            channel.id,
            follow_flags(old(channel.id), !follows(old(channel.id))),
        )])
    }
}

/// 91871 compares UTF-16 code units in order; topics use a substring instead.
fn search_matches(channel: &Channel, query: &str) -> bool {
    let name = channel.name.to_lowercase();
    let mut units = name.encode_utf16();
    query
        .encode_utf16()
        .all(|unit| units.any(|known| known == unit))
        || channel
            .topic
            .as_deref()
            .unwrap_or_default()
            .to_lowercase()
            .contains(query)
}

/// Whether the channel list includes `channel` (module 808728 + 791513): non-category channels require `VIEW_CHANNEL`
/// and must not be server-obfuscated unless holding the active voice call (`selectedVoiceChannelId`); categories
/// show when a child shows, or when empty with `VIEW_CHANNEL | MANAGE_CHANNELS`.
pub(super) fn sidebar_channel_visible(
    guild: &Guild,
    channel: &Channel,
    me: Option<permissions::Me>,
    connected_voice_channel: Option<Id>,
) -> bool {
    if channel.kind == ChannelKind::Category {
        let mut any = false;
        let visible = guild
            .channels
            .iter()
            .filter(|child| {
                child.kind != ChannelKind::Category && child.parent_id == Some(channel.id)
            })
            .any(|child| {
                any = true;
                sidebar_channel_visible(guild, child, me, connected_voice_channel)
            });
        return visible
            || (!any
                && !channel.is_obfuscated()
                && me.is_none_or(|me| {
                    permissions::can_in_channel(
                        guild,
                        channel,
                        me,
                        permissions::VIEW_CHANNEL | permissions::MANAGE_CHANNELS,
                    )
                }));
    }
    if connected_voice_channel == Some(channel.id) {
        return true;
    }
    if channel.is_obfuscated() {
        return false;
    }
    me.is_none_or(|me| permissions::can_in_channel(guild, channel, me, permissions::VIEW_CHANNEL))
}

/// Whether a channel of a collapsed category keeps its row (`eA.computeState` of module 791513, render level 4 against
/// 3). It stays when it is open, holds the call or has a mention (`attention`), or lists threads (its unread joined
/// ones). Otherwise it leaves when it or its category is muted, when it is a voice, Stage or store channel, and when
/// it is a readable channel (`ig` of module 95701) with nothing unread.
pub(super) fn collapsed_category_keeps(
    kind: ChannelKind,
    attention: bool,
    lists_threads: bool,
    muted: bool,
    category_muted: bool,
    unread: bool,
) -> bool {
    if attention || lists_threads {
        return true;
    }
    let readable = matches!(
        kind,
        ChannelKind::Text | ChannelKind::Other(5 | 14 | 15 | 16)
    ) || kind.is_guild_app();
    let vocal_or_store = matches!(
        kind,
        ChannelKind::Voice | ChannelKind::Other(13) | ChannelKind::Other(6)
    );
    !(muted || category_muted || vocal_or_store || (readable && !unread))
}

/// Whether the channel is pinned to the top of the list (`FAVORITED`, the `favoritesCategory` of module 791513).
pub(super) fn sidebar_pinned(stores: &dc_state::Stores, guild: Id, channel: Id) -> bool {
    stores.guild_settings.channel(guild, channel).flags & FAVORITE != 0
}

/// Whether the channel's own category is collapsed and hides it ([`collapsed_category_keeps`]). Pinned channels sit
/// outside their category. `attention` and `lists_threads` are asked only for a channel of a collapsed category.
pub(super) fn collapse_hides(
    stores: &dc_state::Stores,
    guild: &Guild,
    channel: &Channel,
    attention: impl FnOnce() -> bool,
    lists_threads: impl FnOnce() -> bool,
    now: chrono::DateTime<chrono::Utc>,
) -> bool {
    let Some(category) = channel.parent_id else {
        return false;
    };
    if channel.kind == ChannelKind::Category
        || sidebar_pinned(stores, guild.id, channel.id)
        || !stores.guild_settings.channel(guild.id, category).collapsed
    {
        return false;
    }
    let muted = |id| stores.guild_settings.channel_muted(guild.id, id, now);
    let unread_kept = collapsed_category_keeps(
        channel.kind,
        false,
        false,
        muted(channel.id),
        muted(category),
        stores.is_unread(channel.id),
    );
    !(unread_kept || attention() || lists_threads())
}

/// Whether `channel_id` is an accessible non-category guild channel or thread that may be selected or opened.
pub(super) fn guild_channel_selectable(
    guild: &Guild,
    channel_id: Id,
    me: Option<permissions::Me>,
) -> bool {
    if let Some(channel) = guild.channels.iter().find(|ch| ch.id == channel_id) {
        return channel.kind != ChannelKind::Category
            && !channel.is_obfuscated()
            && me.is_none_or(|me| {
                permissions::can_in_channel(guild, channel, me, permissions::VIEW_CHANNEL)
            });
    }
    if let Some(thread) = guild.threads.iter().find(|thread| thread.id == channel_id) {
        return guild
            .channels
            .iter()
            .find(|parent| parent.id == thread.parent_id)
            .is_some_and(|parent| {
                !parent.is_obfuscated()
                    && me.is_none_or(|me| {
                        permissions::can_in_channel(guild, parent, me, permissions::VIEW_CHANNEL)
                    })
            });
    }
    false
}

/// Default landing channel (`getDefaultChannel`, module 808728): first viewable non-obfuscated text or announcement
/// channel in sidebar order (preferring followed channels when opt-in browsing is on), else first viewable forum.
pub(super) fn pick_default_guild_channel(
    guild: &Guild,
    me: Option<permissions::Me>,
    settings: Option<&dc_state::guild_settings::GuildSettings>,
    has_guide: bool,
) -> Option<Id> {
    let rows = guild.sidebar_rows();
    let viewable = |row: &&Channel| {
        !row.is_obfuscated()
            && me.is_none_or(|me| {
                permissions::can_in_channel(guild, row, me, permissions::VIEW_CHANNEL)
            })
    };
    let opt_in = settings.is_some_and(|s| s.flags & OPT_IN_GUILD != 0)
        && guild.features.iter().any(|feature| feature == "COMMUNITY");
    let followed = |row: &&Channel| {
        settings.is_some_and(|s| follows_channel(s, row)) && !(has_guide && row.flags & 128 != 0)
    };
    let is_text_like = |row: &&Channel| matches!(row.kind, ChannelKind::Text | ChannelKind::Other(5));
    let is_forum_like = |row: &&Channel| row.is_forum();

    opt_in
        .then(|| {
            rows.iter()
                .copied()
                .find(|row| is_text_like(row) && viewable(row) && followed(row))
        })
        .flatten()
        .or_else(|| {
            rows.iter()
                .copied()
                .find(|row| is_text_like(row) && viewable(row))
        })
        .or_else(|| {
            opt_in
                .then(|| {
                    rows.iter()
                        .copied()
                        .find(|row| is_forum_like(row) && viewable(row) && followed(row))
                })
                .flatten()
        })
        .or_else(|| {
            rows.iter()
                .copied()
                .find(|row| is_forum_like(row) && viewable(row))
        })
        .map(|row| row.id)
}

impl Root {
    /// Synthetic opt-in state on the fixture; account and guild writes stay disabled.
    #[cfg(feature = "capture")]
    pub(crate) fn script_browser(&mut self, action: &str, cx: &mut Context<Self>) -> String {
        const FIXTURE: Id = 1568692564637524109;
        if action == "fixture" {
            if self.guild != Some(FIXTURE)
                || std::env::var("CLOUDCORD_NO_SETTINGS_WRITE").as_deref() != Ok("1")
            {
                return "fixture setup refused".into();
            }
            let Some(guild) = self
                .stores
                .guilds
                .iter_mut()
                .find(|guild| guild.id == FIXTURE)
            else {
                return "fixture unavailable".into();
            };
            if !guild.features.iter().any(|feature| feature == "COMMUNITY") {
                guild.features.push("COMMUNITY".into());
            }
            let settings = self
                .stores
                .guild_settings
                .guilds
                .entry(FIXTURE)
                .or_default();
            settings.flags |= OPT_IN_GUILD;
            for channel in &guild.channels {
                let entry = settings.channels.entry(channel.id).or_insert(
                    dc_state::guild_settings::Override {
                        message_notifications: dc_state::guild_settings::INHERIT,
                        ..Default::default()
                    },
                );
                entry.flags = follow_flags(
                    entry.flags,
                    channel.kind == ChannelKind::Category || channel.parent_id.is_none(),
                );
            }
            self.open_channel_browser(cx);
        }
        let Some(guild) = self.current_guild() else {
            return "no guild".into();
        };
        let followed = guild
            .channels
            .iter()
            .filter(|channel| {
                follows(
                    self.stores
                        .guild_settings
                        .channel(guild.id, channel.id)
                        .flags,
                )
            })
            .count();
        let visible = guild
            .channels
            .iter()
            .filter(|channel| self.followed_sidebar_row(guild, channel))
            .count();
        let query = self
            .channel_browser
            .as_ref()
            .map_or("", |browser| browser.query.as_str());
        format!(
            "open={} preview={} width={} followed={followed} sidebar={visible} query={query:?}",
            self.channel_browser_open,
            self.channel_browser_open && self.channel.is_some(),
            self.browser_preview_width()
        )
    }

    pub(super) fn sidebar_channel_attention(&self, guild: &Guild, channel: &Channel) -> bool {
        self.channel == Some(channel.id)
            || self
                .call
                .as_ref()
                .is_some_and(|call| call.channel == channel.id)
            || self.stores.read_states.mentions(channel.id) > 0
            || guild.threads.iter().any(|thread| {
                thread.parent_id == channel.id
                    && (self.channel == Some(thread.id)
                        || (!thread.archived
                            && thread.joined
                            && self.stores.read_states.mentions(thread.id) > 0))
            })
    }

    /// Whether the channel is pinned to the top of the list (`FAVORITED`, the `favoritesCategory` of module 791513).
    pub(in crate::ui) fn sidebar_pinned(&self, guild: Id, channel: Id) -> bool {
        sidebar_pinned(&self.stores, guild, channel)
    }

    /// Whether the channel's own category is collapsed and hides it ([`collapse_hides`]).
    pub(in crate::ui) fn sidebar_collapse_hides(&self, guild: &Guild, channel: &Channel) -> bool {
        collapse_hides(
            &self.stores,
            guild,
            channel,
            || self.sidebar_channel_attention(guild, channel),
            || !self.sidebar_threads_in(guild, channel.id).is_empty(),
            chrono::Utc::now(),
        )
    }

    /// Whether the sidebar lists the channel at all (modules 808728 and 791513).
    pub(super) fn sidebar_can_view(&self, guild: &Guild, channel: &Channel) -> bool {
        sidebar_channel_visible(
            guild,
            channel,
            self.stores.me(),
            self.call.as_ref().map(|call| call.channel),
        )
    }

    pub(in crate::ui) fn can_select_guild_channel(&self, guild: &Guild, channel_id: Id) -> bool {
        guild_channel_selectable(guild, channel_id, self.stores.me())
    }

    pub(in crate::ui) fn default_guild_channel(&self, guild: &Guild) -> Option<Id> {
        pick_default_guild_channel(
            guild,
            self.stores.me(),
            self.stores.guild_settings.guilds.get(&guild.id),
            self.guild_has_guide(guild),
        )
    }

    pub(super) fn followed_sidebar_row(&self, guild: &Guild, channel: &Channel) -> bool {
        let Some(settings) = self.stores.guild_settings.guilds.get(&guild.id) else {
            return true;
        };
        if settings.flags & OPT_IN_GUILD == 0
            || !guild.features.iter().any(|feature| feature == "COMMUNITY")
        {
            return true;
        }
        if channel.kind == ChannelKind::Category {
            let children: Vec<_> = guild
                .channels
                .iter()
                .filter(|child| {
                    child.kind != ChannelKind::Category && child.parent_id == Some(channel.id)
                })
                .collect();
            return if children.is_empty() {
                !channel.is_obfuscated()
                    && follows_channel(settings, channel)
                    && self.can_in_channel(
                        channel,
                        permissions::MANAGE_CHANNELS | permissions::VIEW_CHANNEL,
                    )
            } else {
                children.iter().any(|child| {
                    self.sidebar_can_view(guild, child) && self.followed_sidebar_row(guild, child)
                })
            };
        }
        if self.has_guild_guide() && channel.flags & 128 != 0 {
            return self.channel == Some(channel.id);
        }
        // Keep selected/mentioned channels reachable until their separate Suggested section is rendered.
        follows_channel(settings, channel) || self.sidebar_channel_attention(guild, channel)
    }

    pub(super) fn has_channel_browser(&self) -> bool {
        self.current_guild().is_some_and(|guild| {
            guild.features.iter().any(|feature| feature == "COMMUNITY")
                && !guild.features.iter().any(|feature| feature == "HUB")
                && (has_prompts(guild)
                    || self
                        .stores
                        .guild_settings
                        .guilds
                        .get(&guild.id)
                        .is_some_and(|settings| settings.flags & OPT_IN_GUILD != 0))
        })
    }

    fn dismiss_browser_content(&mut self, content: u16) {
        if self.stores.content_dismissed(content) {
            return;
        }
        let patch = self.stores.dismiss_content(content);
        if !crate::storage::settings_writes_blocked() {
            let _ = self.requests.send(Request::Rest {
                key: None,
                method: reqwest::Method::PATCH,
                route: "/users/@me/settings-proto/1".into(),
                body: Some(json!({"settings":patch})),
            });
        }
    }

    /// The sidebar's Channels & Roles row: `CUSTOMIZE_COMMUNITY` when the server has prompts, `CHANNEL_BROWSER`
    /// otherwise (`h` of the row in module 616740); both open `nb` on its matching tab.
    pub(super) fn open_channel_browser(&mut self, cx: &mut Context<Self>) {
        self.open_channels_and_roles(Section::Customize, cx);
    }

    /// Channels & Roles on `section` (`selectedSection` of the route; Customize falls back to Browse Channels
    /// without prompts).
    pub(super) fn open_channels_and_roles(&mut self, section: Section, cx: &mut Context<Self>) {
        if !self.has_channel_browser() {
            return;
        }
        let from = self.route();
        let mut to = from;
        to.favorites = false;
        to.channel = None;
        to.guild_guide = false;
        to.channel_browser = true;
        self.history.visit(from, to);
        self.favorites_view = false;
        self.channel = None;
        self.guild_guide_open = false;
        self.channel_browser_open = true;
        self.member_view = None;
        // Another route: the onboarding flow (`GUILD_ONBOARDING`) is left.
        self.onboarding_flow = None;
        self.dismiss_browser_content(NEW_BADGE);
        self.prepare_channel_browser(cx);
        let prompts = self.current_guild().is_some_and(has_prompts);
        if let Some(browser) = self.channel_browser.as_mut() {
            browser.section = if prompts { section } else { Section::Browse };
        }
        cx.notify();
    }

    pub(super) fn prepare_channel_browser(&mut self, cx: &mut Context<Self>) {
        if !self.channel_browser_open {
            return;
        }
        let Some(guild) = self.guild else {
            return;
        };
        if self
            .channel_browser
            .as_ref()
            .is_none_or(|browser| browser.guild != guild)
        {
            let search = cx.new(|cx| {
                let mut style = editor_style();
                style.size = 16.;
                style.line_height = 20.;
                style.font.weight = FontWeight(400.);
                style.text = "--input-text-default".into();
                style.caret = "--input-text-default".into();
                style.placeholder = "--input-placeholder-text-default".into();
                let mut editor = Editor::new(style, cx);
                editor.set_placeholder(dc_intl::tr("Search Channels").into());
                editor.set_reports_all_edits(true);
                editor
            });
            let events = cx.subscribe(&search, |this, editor, event: &EditorEvent, cx| {
                let query = match event {
                    EditorEvent::Edited => editor.read(cx).text().to_owned(),
                    EditorEvent::Cancel => {
                        editor.update(cx, |editor, _| editor.set_text(""));
                        String::new()
                    }
                    EditorEvent::Submit(text) => {
                        editor.update(cx, |editor, _| editor.set_text(text));
                        text.clone()
                    }
                };
                if let Some(browser) = this.channel_browser.as_mut() {
                    browser.query = query.to_lowercase();
                    browser.scroll.set_offset(Default::default());
                }
                cx.notify();
            });
            self.channel_browser = Some(Browser {
                guild,
                search,
                _events: events,
                query: String::new(),
                scroll: ScrollHandle::new(),
                preview_width: crate::storage::get("threadSidebarWidth")
                    .and_then(|value| value.as_f64())
                    .map_or(480., |width| (width as f32).clamp(450., 600.)),
                resize_from: None,
                action_focus: BTreeMap::new(),
                section: if self.current_guild().is_some_and(has_prompts) {
                    Section::Customize
                } else {
                    Section::Browse
                },
                picked: BTreeMap::new(),
                refused: Default::default(),
                customize_scroll: ScrollHandle::new(),
            });
        }
        if !self.stores.content_dismissed(INTRO) {
            self.request_image(INTRO_ART.into(), INTRO_ART.into());
        }
        let channels: Vec<_> = self
            .current_guild()
            .into_iter()
            .flat_map(|guild| guild.channels.iter().map(|channel| channel.id))
            .collect();
        if let Some(browser) = self.channel_browser.as_mut() {
            for channel in channels {
                browser
                    .action_focus
                    .entry(channel)
                    .or_insert_with(|| cx.focus_handle());
            }
        }
        if self.current_guild().is_some_and(|known| {
            legacy_selection(
                known,
                &self
                    .stores
                    .guild_settings
                    .guilds
                    .get(&guild)
                    .cloned()
                    .unwrap_or_default(),
            )
        }) {
            self.fetch_onboarding_prompts(guild);
        }
    }

    pub(super) fn channel_browser_row(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.has_channel_browser() {
            return None;
        }
        let guild = self.current_guild()?;
        let guild_id = guild.id;
        let selected = self.channel_browser_open;
        Some(
            div()
                .flex_none()
                .h(px(34.))
                .pt(px(1.))
                .px(px(8.))
                .child(
                    div()
                        .id("channel-browser-link")
                        .group("channel-browser-link")
                        .parity("browser-link")
                        .h(px(32.))
                        .w(px(self.sidebar_row_width()))
                        .px(px(8.))
                        .rounded(px(8.))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .cursor_pointer()
                        .when(selected, |row| row.bg(color("--background-mod-normal")))
                        // A channel-like row: `.wrapper:hover .link` and `:active .link` (f4b2f93f8f92b7).
                        .when(!selected, |row| {
                            row.hover(|style| style.bg(color("--interactive-background-hover")))
                        })
                        .active(|style| style.bg(color("--interactive-background-active")))
                        .on_click(cx.listener(|this, _, _, cx| this.open_channel_browser(cx)))
                        // Module 807431 on a right press.
                        .on_mouse_up(
                            gpui::MouseButton::Right,
                            cx.listener(move |this, event: &gpui::MouseUpEvent, _, cx| {
                                this.open_context_menu(
                                    super::context_menu::Target::BrowseChannels(guild_id),
                                    event.position,
                                    cx,
                                );
                                cx.stop_propagation();
                            }),
                        )
                        .child(icon(
                            "channel_browse",
                            20.,
                            if selected {
                                "--text-strong"
                            } else {
                                "--channels-default"
                            },
                        ))
                        .child(
                            div()
                                .id("channel-browser-link-label")
                                .flex_1()
                                .min_w(px(0.))
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .text_size(px(16.))
                                .line_height(px(24.))
                                .font_weight(FontWeight(500.))
                                .text_color(color(if selected {
                                    "--text-strong"
                                } else {
                                    "--channels-default"
                                }))
                                .when(!selected, |name| {
                                    name.group_hover("channel-browser-link", |style| {
                                        style.text_color(color("--interactive-text-hover"))
                                    })
                                })
                                .child(label(guild)),
                        )
                        .when(
                            !selected && !self.stores.content_dismissed(NEW_BADGE),
                            |row| {
                                row.child(
                                    div()
                                        .flex_none()
                                        .h(px(16.))
                                        .px(px(8.))
                                        .rounded(px(8.))
                                        .bg(color("--brand-500"))
                                        .text_size(px(12.))
                                        .line_height(px(16.))
                                        .font_weight(FontWeight(600.))
                                        .text_color(color("--white"))
                                        .child(dc_intl::tr("NEW")),
                                )
                            },
                        ),
                )
                .into_any_element(),
        )
    }

    pub(super) fn browser_follow(&mut self, guild: Id, channel: Id, cx: &mut Context<Self>) {
        let Some(known) = self.stores.guild(guild) else {
            return;
        };
        let Some(target) = known.channels.iter().find(|known| known.id == channel) else {
            return;
        };
        let settings = self
            .stores
            .guild_settings
            .guilds
            .get(&guild)
            .cloned()
            .unwrap_or_default();
        let legacy = legacy_selection(known, &settings);
        let onboarding_key = format!("{ONBOARDING}{guild}");
        if legacy
            && !self.fetched.contains_key(&onboarding_key)
            && self.fetch_failures.remove(&onboarding_key).is_some()
        {
            // The defaults never arrived: this click asks again, the next one follows.
            self.requested.insert(onboarding_key.clone());
            let _ = self.requests.send(Request::Fetch {
                key: onboarding_key,
                route: format!("/guilds/{guild}/onboarding"),
            });
            return;
        }
        let onboarding = self.fetched.get(&onboarding_key);
        if legacy && onboarding.is_none() {
            return;
        }
        let defaults: Vec<Id> = onboarding
            .into_iter()
            .flat_map(|body| body["default_channel_ids"].as_array())
            .flatten()
            .filter_map(|id| id.as_str()?.parse().ok())
            .collect();
        let available = known
            .channels
            .iter()
            .filter(|row| {
                row.kind != ChannelKind::Category
                    && row.kind != ChannelKind::Other(14)
                    && self.can_in_channel(row, permissions::VIEW_CHANNEL)
            })
            .map(|row| row.id);
        let changes = follow_changes(&settings, legacy, target, available, &defaults);
        if legacy && changes.is_empty() {
            return;
        }
        let entry = self.stores.guild_settings.guilds.entry(guild).or_default();
        let enable = entry.flags & OPT_IN_GUILD == 0;
        entry.flags |= OPT_IN_GUILD;
        for (&id, &flags) in &changes {
            entry
                .channels
                .entry(id)
                .or_insert(dc_state::guild_settings::Override {
                    message_notifications: dc_state::guild_settings::INHERIT,
                    ..Default::default()
                })
                .flags = flags;
        }
        let overrides: serde_json::Map<String, serde_json::Value> = changes
            .into_iter()
            .map(|(id, flags)| (id.to_string(), json!({"flags":flags})))
            .collect();
        let mut update = json!({"channel_overrides":overrides});
        if enable {
            update["flags"] = json!(entry.flags);
        }
        if !crate::storage::settings_writes_blocked() {
            let _ = self.requests.send(Request::GuildSettings {
                body: json!({"guilds":{guild.to_string():update}}),
            });
        }
        cx.notify();
    }

    fn browser_intro(&self, cx: &mut Context<Self>) -> AnyElement {
        // Pinned English NUX min-content width, measured in the 600px sidebar reference.
        // Blink's nested flex intrinsic width includes more than the widest individual word.
        let minimum = px(101.015625);
        let piece = |text: &str, weight| {
            self.piece(
                &dc_markdown::Span {
                    text: text.to_owned(),
                    style: Default::default(),
                    kind: dc_markdown::Kind::Text,
                },
                super::hsla("--text-default"),
                16.,
                weight,
                16.,
            )
        };
        let tip = crate::inline::inline(
            dc_intl::format_runs("Z0axjk", &[])
                .into_iter()
                .map(|(segment, tag)| {
                    piece(
                        &segment,
                        if tag.as_deref() == Some("$b") {
                            600.
                        } else {
                            400.
                        },
                    )
                })
                .collect(),
            px(20.),
        );
        let description = crate::inline::inline(
            vec![piece(dc_intl::tr(INTRO_DESCRIPTION), 400.)],
            px(20.),
        );
        let text = div()
            .flex_shrink_1()
            .min_w(minimum)
            .child(
                div()
                    .mb(px(8.))
                    .text_size(px(20.))
                    .line_height(px(24.))
                    .font_weight(FontWeight(600.))
                    .text_color(color("--text-strong"))
                    .child(dc_intl::tr(INTRO_TITLE)),
            )
            .child(
                div()
                    .text_size(px(16.))
                    .line_height(px(20.))
                    .text_color(color("--text-default"))
                    .child(description),
            )
            .child(
                div()
                    .mt(px(4.))
                    .text_size(px(16.))
                    .line_height(px(20.))
                    .text_color(color("--text-default"))
                    .child(tip),
            );
        let art = div()
            .w(px(180.))
            .min_w(px(160.))
            .aspect_ratio(1.6)
            .mb(px(-16.))
            .mr(px(24.))
            .flex_shrink_1()
            .children(
                self.images
                    .get(INTRO_ART)
                    .cloned()
                    .map(|picture| img(picture).size_full()),
            );
        div()
            .parity("browser-intro")
            .relative()
            .rounded(px(8.))
            .p(px(16.))
            .mb(px(24.))
            .bg(color("--background-base-lowest"))
            .child(div().flex().items_center().child(art).child(text))
            .child(
                div()
                    .id("browser-dismiss-intro")
                    .absolute()
                    .top(px(12.))
                    .right(px(12.))
                    .size(px(24.))
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.dismiss_browser_content(INTRO);
                        cx.notify();
                    }))
                    .child(icon("ob_x", 24., "--interactive-text-default")),
            )
            .into_any_element()
    }

    fn browser_channel_row(
        &self,
        guild: &Guild,
        channel: &Channel,
        first: bool,
        last: bool,
        window: &gpui::Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let parent_followed = channel.parent_id.is_some_and(|parent| {
            follows(self.stores.guild_settings.channel(guild.id, parent).flags)
        });
        let legacy = self
            .stores
            .guild_settings
            .guilds
            .get(&guild.id)
            .map_or(guild.my_flags & 2 == 0, |settings| {
                legacy_selection(guild, settings)
            });
        let checked = parent_followed
            || legacy
            || follows(
                self.stores
                    .guild_settings
                    .channel(guild.id, channel.id)
                    .flags,
            );
        let group = SharedString::from(format!("browser-channel-{}", channel.id));
        let (guild_id, channel_id) = (guild.id, channel.id);
        let focus = self
            .channel_browser
            .as_ref()
            .and_then(|browser| browser.action_focus.get(&channel_id))
            .cloned();
        let focused = focus.as_ref().is_some_and(|focus| focus.is_focused(window));
        let vocal = matches!(channel.kind, ChannelKind::Voice | ChannelKind::Other(13));
        let action = if vocal {
            dc_intl::tr("Join")
        } else if channel.is_forum() {
            dc_intl::tr("Open")
        } else {
            dc_intl::tr("View")
        };
        let tint = if parent_followed {
            "--text-muted"
        } else {
            "--text-default"
        };
        let mut subtitles = Vec::new();
        if channel.is_forum() {
            let count = guild
                .threads
                .iter()
                .filter(|thread| thread.parent_id == channel.id && !thread.archived)
                .count();
            if count > 0 {
                subtitles.push(dc_intl::format(
                    "z0qML2",
                    &[("count", dc_intl::Arg::Num(count as f64))],
                ));
            }
        }
        if !vocal {
            let last = self
                .stores
                .read_states
                .latest
                .get(&channel.id)
                .copied()
                .or(channel.last_message_id)
                .unwrap_or(channel.id);
            let age =
                chrono::Utc::now().timestamp() - (((last >> 22) as i64 + 1_420_070_400_000) / 1000);
            subtitles.push(dc_intl::format(
                "8N0BHR",
                &[("timeAgo", super::relative_time(age).into())],
            ));
        }
        if let Some(topic) = &channel.topic
            && !topic.is_empty()
        {
            subtitles.push(topic.clone());
        }
        let row = div()
            .id(group.clone())
            .group(group.clone())
            .px(px(12.))
            .py(px(8.))
            .min_h(px(36.))
            .border_t_1()
            .border_l_1()
            .border_r_1()
            .border_color(color("--border-subtle"))
            .when(last, |row| row.border_b_1().rounded_b(px(8.)))
            .when(first, |row| row.rounded_t(px(8.)))
            .bg(color("--background-base-low"))
            .when(!parent_followed, |row| {
                row.cursor_pointer()
                    .hover(|style| style.bg(color("--background-mod-subtle")))
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                if !parent_followed {
                    this.browser_follow(guild_id, channel_id, cx);
                }
            }))
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .mr(px(8.))
                            .child(icon(
                                super::server_onboarding::channel_glyph(
                                    guild,
                                    channel,
                                    guild.rules_channel_id,
                                ),
                                20.,
                                "--channel-icon",
                            ))
                            .child(
                                div()
                                    .text_size(px(16.))
                                    .line_height(px(20.))
                                    .font_weight(FontWeight(500.))
                                    .text_color(color(tint))
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .whitespace_nowrap()
                                    .child(channel.name.clone()),
                            ),
                    )
                    .when(!subtitles.is_empty(), |row| {
                        row.child(
                            div()
                                .mr(px(16.))
                                .flex()
                                .items_center()
                                .text_size(px(12.))
                                .line_height(px(16.))
                                .text_color(color("--text-default"))
                                .overflow_hidden()
                                .children(subtitles.iter().enumerate().flat_map(
                                    |(index, text)| {
                                        let mut items = Vec::new();
                                        if index > 0 {
                                            items.push(
                                                div()
                                                    .size(px(4.))
                                                    .mx(px(8.))
                                                    .flex_none()
                                                    .rounded(px(4.))
                                                    .bg(color("--border-subtle"))
                                                    .into_any_element(),
                                            );
                                        }
                                        let topic = index + 1 == subtitles.len()
                                            && channel
                                                .topic
                                                .as_ref()
                                                .is_some_and(|topic| !topic.is_empty());
                                        items.push(
                                            div()
                                                .when(!topic, |text| text.flex_none())
                                                .when(topic, |text| {
                                                    text.min_w(px(0.))
                                                        .overflow_hidden()
                                                        .text_ellipsis()
                                                        .whitespace_nowrap()
                                                })
                                                .child(text.clone())
                                                .into_any_element(),
                                        );
                                        items
                                    },
                                )),
                        )
                    }),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .child(
                        div()
                            .id(SharedString::from(format!("browser-view-{channel_id}")))
                            .mr(px(16.))
                            .h(px(32.))
                            .min_w(px(60.))
                            .px(px(12.))
                            .rounded(px(8.))
                            .bg(color("--white"))
                            .border_1()
                            .border_color(color("--border-subtle"))
                            .cursor_pointer()
                            .text_size(px(14.))
                            .line_height(px(20.))
                            .font_weight(FontWeight(500.))
                            .text_color(color("--black"))
                            .flex()
                            .invisible()
                            .when(focused, |button| button.visible())
                            .when_some(focus.clone(), |button, focus| button.track_focus(&focus))
                            .group_hover(group, |style| style.visible())
                            .items_center()
                            .justify_center()
                            .child(action)
                            .on_key_down(cx.listener(
                                move |this, event: &gpui::KeyDownEvent, _, cx| {
                                    if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                                        cx.stop_propagation();
                                        this.activate_browser_channel(
                                            guild_id,
                                            channel_id,
                                            event.keystroke.modifiers.shift,
                                            cx,
                                        );
                                    }
                                },
                            ))
                            .on_click(cx.listener(
                                move |this, event: &gpui::ClickEvent, window, cx| {
                                    cx.stop_propagation();
                                    if let Some(focus) = &focus {
                                        window.focus(focus, cx);
                                    }
                                    this.activate_browser_channel(
                                        guild_id,
                                        channel_id,
                                        event.modifiers().shift,
                                        cx,
                                    );
                                },
                            )),
                    )
                    .child(super::server_onboarding::checkbox(checked, parent_followed)),
            )
            .into_any_element();
        if parent_followed {
            self.with_tip(
                format!("browser-follow-category-{channel_id}"),
                super::tooltip::Tip::text(
                    dc_intl::tr(
                        "You must unfollow this category to add or remove specific channels.",
                    ),
                    super::tooltip::Side::Top,
                ),
                row,
                cx,
            )
            .into_any_element()
        } else {
            row
        }
    }

    pub(super) fn channel_browser_view(
        &self,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
        messages: AnyElement,
    ) -> AnyElement {
        let (Some(guild), Some(browser)) = (self.current_guild(), self.channel_browser.as_ref())
        else {
            return div().into_any_element();
        };
        let guild_id = guild.id;
        // `nb`: with prompts, the tab bar sits under the header and the Customize tab replaces the list.
        let tabs = has_prompts(guild).then(|| self.channels_roles_tabs(guild, browser.section, cx));
        if tabs.is_some() && browser.section == Section::Customize {
            return div()
                .flex_1()
                .min_w(px(0.))
                .h_full()
                .flex()
                .flex_col()
                .bg(color("--background-base-lower"))
                .child(browser_header(guild))
                .children(tabs)
                .child(self.customize_tab(guild, window, cx))
                .into_any_element();
        }
        let mut groups: Vec<(Option<&Channel>, Vec<&Channel>)> = vec![(None, Vec::new())];
        for channel in guild.sidebar_rows() {
            if channel.kind == ChannelKind::Category {
                groups.push((Some(channel), Vec::new()));
                continue;
            }
            if channel.flags & 128 != 0 && self.has_guild_guide() {
                continue;
            }
            if channel.is_obfuscated()
                || !search_matches(channel, &browser.query)
                || !self.can_in_channel(channel, permissions::VIEW_CHANNEL)
            {
                continue;
            }
            if let Some((_, rows)) = groups.last_mut() {
                rows.push(channel);
            }
        }
        let mut list = div().px(px(8.)).pb(px(4.)).flex().flex_col();
        if !self.stores.content_dismissed(INTRO) {
            list = list.child(self.browser_intro(cx));
        }
        let mut first_heading = true;
        let mut first_row = true;
        for (category, rows) in groups {
            if rows.is_empty()
                && (!browser.query.is_empty()
                    || category.is_none_or(|cat| {
                        !self.sidebar_can_view(guild, cat)
                            || guild.channels.iter().any(|child| {
                                child.kind != ChannelKind::Category
                                    && child.parent_id == Some(cat.id)
                            })
                    }))
            {
                continue;
            }
            let mut heading = div()
                .pt(px(if category.is_none() { 0. } else { 16. }))
                .pb(px(8.))
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .min_w(px(0.))
                        .overflow_hidden()
                        .text_ellipsis()
                        .whitespace_nowrap()
                        .text_size(px(20.))
                        .line_height(px(24.))
                        .font_weight(FontWeight(500.))
                        .text_color(color("--text-strong"))
                        .child(
                            category
                                .map_or(dc_intl::tr("Uncategorized"), |category| {
                                    category.name.as_str()
                                })
                                .to_owned(),
                        ),
                );
            if let Some(category) = category {
                let id = category.id;
                let checked = follows(self.stores.guild_settings.channel(guild_id, id).flags);
                heading =
                    heading.child(
                        div()
                            .id(SharedString::from(format!("browser-category-{id}")))
                            .min_w(px(0.))
                            .flex()
                            .items_center()
                            .gap(px(24.))
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.browser_follow(guild_id, id, cx)
                            }))
                            .child(
                                div()
                                    .min_w(px(0.))
                                    .text_size(px(16.))
                                    .line_height(px(20.))
                                    .text_color(color("--text-default"))
                                    .child(dc_intl::tr("Follow Category")),
                            )
                            .child(super::create_channel::switch(checked)),
                    );
            }
            list = list.child(heading.when(first_heading, |heading| {
                heading.parity("browser-first-category")
            }));
            first_heading = false;
            let count = rows.len();
            for (index, channel) in rows.into_iter().enumerate() {
                list = list.child(
                    div()
                        .when(first_row, |row| row.parity("browser-first-channel"))
                        .child(self.browser_channel_row(
                            guild,
                            channel,
                            index == 0,
                            index + 1 == count,
                            window,
                            cx,
                        )),
                );
                first_row = false;
            }
        }
        let search = browser.search.clone();
        let focused = search.read(cx).focus_handle(cx).is_focused(window);
        let border = if focused { 2. } else { 1. };
        let page = div()
            .flex_1()
            .min_w(px(0.))
            .h_full()
            .flex()
            .flex_col()
            .bg(color("--background-base-lower"))
            .child(browser_header(guild))
            .children(tabs)
            .child(
                div()
                    .flex_1()
                    .min_h(px(0.))
                    .py(px(16.))
                    .px(px(8.))
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .parity_with_border("browser-search", border)
                            .ml(px(8.))
                            .mr(px(24.))
                            .mb(px(16.))
                            .h(px(40.))
                            .flex_none()
                            .border(px(border))
                            .border_color(color(if focused {
                                "--input-border-active"
                            } else {
                                "--input-border-default"
                            }))
                            .rule(crate::ui::motion::Rule::TextField)
                            .rounded(px(8.))
                            .bg(color("--input-background-default"))
                            .pl(px(5. - border))
                            .pr(px(if browser.query.is_empty() {
                                13. - border
                            } else {
                                5. - border
                            }))
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .child(
                                div()
                                    .size(px(30.))
                                    .flex_none()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(icon("forum_search", 16., "--icon-strong")),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .h(px(20.))
                                    .child(search.clone()),
                            )
                            .when(!browser.query.is_empty(), |row| {
                                row.child(
                                    div()
                                        .id("browser-clear-search")
                                        .size(px(30.))
                                        .flex_none()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor_pointer()
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            search.update(cx, |editor, _| editor.set_text(""));
                                            window.focus(&search.read(cx).focus_handle(cx), cx);
                                            if let Some(browser) = this.channel_browser.as_mut() {
                                                browser.query.clear();
                                            }
                                            cx.notify();
                                        }))
                                        .child(icon(
                                            "circle_x_small",
                                            16.,
                                            "--interactive-text-default",
                                        )),
                                )
                            }),
                    )
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_h(px(0.))
                            .child(
                                div()
                                    .id("channel-browser-scroll")
                                    .size_full()
                                    .overflow_y_scroll()
                                    .track_scroll(&browser.scroll)
                                    .pr(px(16.))
                                    .child(list),
                            )
                            .child(super::settings::auto_scrollbar(browser.scroll.clone())),
                    ),
            )
            .into_any_element();
        if self.channel.is_none() {
            return page;
        }
        div()
            .flex()
            .flex_1()
            .min_w(px(0.))
            .h_full()
            .child(page)
            .child(self.browser_resize_handle(cx))
            .child(self.browser_preview(messages, cx))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn following_preserves_other_flags_and_unfollowing_clears_favorite() {
        assert_eq!(follow_flags(128 | FAVORITE, true), 128 | FAVORITE | OPT_IN);
        assert_eq!(follow_flags(128 | FAVORITE | OPT_IN, false), 128);
    }

    #[test]
    fn legacy_following_starts_from_visible_channels_and_keeps_defaults() {
        let mut stores = dc_state::Stores::default();
        stores.dispatch(
            "READY",
            &json!({"guilds":[{"id":"100","name":"fixture","channels":[
                {"id":"1","type":0,"name":"one"}, {"id":"10","type":4,"name":"category"}
            ]}]}),
        );
        let guild = &stores.guilds[0];
        let mut settings = dc_state::guild_settings::GuildSettings::default();
        settings.channels.insert(
            2,
            dc_state::guild_settings::Override {
                flags: FAVORITE | 64,
                ..Default::default()
            },
        );
        assert!(legacy_selection(guild, &settings));
        let removed = follow_changes(
            &settings,
            true,
            &guild.channels[0],
            [1, 2, 3].into_iter(),
            &[],
        );
        assert_eq!(
            removed,
            BTreeMap::from([(2, FAVORITE | 64 | OPT_IN), (3, OPT_IN)])
        );
        let defaults = follow_changes(
            &settings,
            true,
            &guild.channels[0],
            [1, 2, 3].into_iter(),
            &[1],
        );
        assert_eq!(defaults.get(&1), Some(&OPT_IN));
        let category = follow_changes(
            &settings,
            true,
            &guild.channels[1],
            [1, 2, 3].into_iter(),
            &[],
        );
        assert_eq!(category.len(), 4);
        assert_eq!(category.get(&10), Some(&OPT_IN));
        settings.flags |= OPT_IN_GUILD;
        assert!(!legacy_selection(guild, &settings));
    }

    #[test]
    fn following_a_category_includes_its_children_without_rewriting_their_flags() {
        let mut stores = dc_state::Stores::default();
        stores.dispatch(
            "READY",
            &json!({"guilds":[{"id":"100","name":"fixture","channels":[
                {"id":"1","type":0,"name":"one","parent_id":"10"},
                {"id":"2","type":0,"name":"two","parent_id":"11"}
            ]}]}),
        );
        let mut settings = dc_state::guild_settings::GuildSettings::default();
        settings.channels.insert(
            10,
            dc_state::guild_settings::Override {
                flags: OPT_IN,
                ..Default::default()
            },
        );
        let channels = &stores.guilds[0].channels;
        assert!(follows_channel(&settings, &channels[0]));
        assert!(!follows_channel(&settings, &channels[1]));
        settings.channels.get_mut(&10).unwrap().flags = 0;
        assert!(!follows_channel(&settings, &channels[0]));
        settings.channels.insert(
            1,
            dc_state::guild_settings::Override {
                flags: OPT_IN,
                ..Default::default()
            },
        );
        assert!(follows_channel(&settings, &channels[0]));
    }
    #[test]
    fn name_search_is_a_subsequence_and_topic_search_is_contiguous() {
        let mut stores = dc_state::Stores::default();
        stores.dispatch(
            "READY",
            &json!({"guilds":[{"id":"100","name":"fixture","channels":[
                {"id":"1","type":0,"name":"Patch-Notes","topic":"Render fixes"}
            ]}]}),
        );
        let channel = &stores.guilds[0].channels[0];
        assert!(search_matches(channel, "ptnts"));
        assert!(search_matches(channel, "render"));
        assert!(!search_matches(channel, "rndr"));
        assert!(!search_matches(channel, "notespatch"));
    }

    #[test]
    fn sidebar_hides_unviewable_and_obfuscated_channels_and_categories_unless_in_voice_call() {
        let mut stores = dc_state::Stores::default();
        let view = permissions::VIEW_CHANNEL.to_string();
        let view_manage = (permissions::VIEW_CHANNEL | permissions::MANAGE_CHANNELS).to_string();
        stores.dispatch(
            "READY",
            &json!({
                "user": {"id": "5", "username": "member", "mfa_enabled": false},
                "guilds": [{
                    "id": "100",
                    "properties": {"name": "WinBoat", "owner_id": "1"},
                    "roles": [{"id": "100", "name": "@everyone", "permissions": view}],
                    "channels": [
                        {"id": "10", "type": 4, "name": "___hidden___", "position": 0, "flags": 131072,
                         "permission_overwrites": [{"id": "100", "type": 0, "allow": "0", "deny": view}]},
                        {"id": "11", "type": 0, "name": "___hidden___", "parent_id": "10", "position": 1, "flags": 131072,
                         "permission_overwrites": [{"id": "100", "type": 0, "allow": "0", "deny": view}]},
                        {"id": "12", "type": 2, "name": "___hidden___", "parent_id": "10", "position": 2, "flags": 131072,
                         "permission_overwrites": [{"id": "100", "type": 0, "allow": "0", "deny": view}]},
                        {"id": "20", "type": 4, "name": "___hidden___", "position": 3,
                         "permission_overwrites": [{"id": "100", "type": 0, "allow": "0", "deny": view}]},
                        {"id": "25", "type": 4, "name": "empty-manageable", "position": 4,
                         "permission_overwrites": [{"id": "100", "type": 0, "allow": view_manage, "deny": "0"}]},
                        {"id": "30", "type": 4, "name": "General", "position": 5},
                        {"id": "31", "type": 0, "name": "general", "parent_id": "30", "position": 6},
                        {"id": "40", "type": 0, "name": "___hidden___", "parent_id": "30", "position": 7, "flags": 131072,
                         "permission_overwrites": []}
                    ]
                }]
            }),
        );
        let guild = &stores.guilds[0];
        let me = stores.me();
        let by_id = |id: Id| guild.channels.iter().find(|ch| ch.id == id).unwrap();

        assert!(!sidebar_channel_visible(guild, by_id(10), me, None));
        assert!(!sidebar_channel_visible(guild, by_id(11), me, None));
        assert!(!sidebar_channel_visible(guild, by_id(12), me, None));
        assert!(!sidebar_channel_visible(guild, by_id(20), me, None));
        assert!(sidebar_channel_visible(guild, by_id(25), me, None));
        assert!(sidebar_channel_visible(guild, by_id(30), me, None));
        assert!(sidebar_channel_visible(guild, by_id(31), me, None));
        assert!(!sidebar_channel_visible(guild, by_id(40), me, None));

        // Connected voice channel (and its category) remains visible while in that call.
        assert!(sidebar_channel_visible(guild, by_id(12), me, Some(12)));
        assert!(sidebar_channel_visible(guild, by_id(10), me, Some(12)));
        assert!(!sidebar_channel_visible(guild, by_id(11), me, Some(12)));
    }

    #[test]
    fn default_and_selectable_guild_channel_skips_hidden_obfuscated_and_prefers_followed_in_opt_in_guilds() {
        let mut stores = dc_state::Stores::default();
        let view = permissions::VIEW_CHANNEL.to_string();
        stores.dispatch(
            "READY",
            &json!({
                "user": {"id": "5", "username": "member", "mfa_enabled": false},
                "guilds": [{
                    "id": "100",
                    "properties": {"name": "WinBoat", "owner_id": "1", "features": ["COMMUNITY"]},
                    "roles": [{"id": "100", "name": "@everyone", "permissions": view}],
                    "channels": [
                        {"id": "10", "type": 4, "name": "___hidden___", "position": 0, "flags": 131072,
                         "permission_overwrites": [{"id": "100", "type": 0, "allow": "0", "deny": view}]},
                        {"id": "11", "type": 0, "name": "___hidden___", "parent_id": "10", "position": 1, "flags": 131072,
                         "permission_overwrites": [{"id": "100", "type": 0, "allow": "0", "deny": view}]},
                        {"id": "40", "type": 0, "name": "___hidden___", "position": 2, "flags": 131072},
                        {"id": "31", "type": 0, "name": "unfollowed", "position": 3},
                        {"id": "32", "type": 0, "name": "chat", "position": 4},
                        {"id": "33", "type": 15, "name": "forum", "position": 5}
                    ],
                    "threads": [
                        {"id": "51", "type": 11, "parent_id": "11", "name": "hidden-thread"},
                        {"id": "52", "type": 11, "parent_id": "31", "name": "public-thread"}
                    ]
                }]
            }),
        );
        let guild = &stores.guilds[0];
        let me = stores.me();

        assert!(!guild_channel_selectable(guild, 10, me));
        assert!(!guild_channel_selectable(guild, 11, me));
        assert!(!guild_channel_selectable(guild, 40, me));
        assert!(!guild_channel_selectable(guild, 51, me));
        assert!(guild_channel_selectable(guild, 31, me));
        assert!(guild_channel_selectable(guild, 33, me));
        assert!(guild_channel_selectable(guild, 52, me));

        assert_eq!(pick_default_guild_channel(guild, me, None, false), Some(31));

        let mut settings = dc_state::guild_settings::GuildSettings {
            flags: OPT_IN_GUILD,
            ..Default::default()
        };
        settings.channels.insert(
            32,
            dc_state::guild_settings::Override {
                flags: OPT_IN,
                ..Default::default()
            },
        );
        assert_eq!(
            pick_default_guild_channel(guild, me, Some(&settings), false),
            Some(32)
        );

        // When no viewable text/forum channels remain, returns None rather than selecting hidden channels.
        let mut hidden_only = guild.clone();
        hidden_only
            .channels
            .retain(|ch| matches!(ch.id, 10 | 11 | 40));
        assert_eq!(
            pick_default_guild_channel(&hidden_only, me, None, false),
            None
        );
    }

    /// A snowflake for `ms_ago` milliseconds before now.
    fn snowflake_ago(ms_ago: i64) -> u64 {
        ((chrono::Utc::now().timestamp_millis() - ms_ago - 1_420_070_400_000) as u64) << 22
    }

    /// The threads the list shows under `parent` with nothing open, from the same parts as `Root::sidebar_threads_in`.
    fn listed_threads(stores: &dc_state::Stores, guild: &Guild, parent: Id) -> Vec<u64> {
        use dc_state::thread_list::{Query, Standing, sidebar_threads};
        let now = chrono::Utc::now();
        let row = guild.channels.iter().find(|row| row.id == parent).unwrap();
        let collapsed = row
            .parent_id
            .is_some_and(|category| stores.guild_settings.channel(guild.id, category).collapsed);
        let source = super::super::threads::sidebar_thread_source(
            sidebar_pinned(stores, guild.id, parent),
            false,
            collapsed,
            stores.guild_settings.channel_muted(guild.id, parent, now),
        );
        sidebar_threads(&Query {
            threads: &guild.threads,
            parent,
            source,
            selected_thread: None,
            parent_selected: false,
            hide_muted: false,
            standing: |thread: &dc_state::Thread| Standing {
                has_unread: stores.is_unread(thread.id),
                mentions: stores.read_states.mentions(thread.id),
                in_voice: false,
            },
            now,
        })
    }

    /// A community with many categories, two of them collapsed (one also muted), forum channels with joined threads,
    /// a pinned forum, and permission overwrites on a channel; "Show all channels" is on (no opt-in flag).
    fn collapsed_guild() -> dc_state::Stores {
        let new = snowflake_ago(60_000).to_string();
        let old = snowflake_ago(3_600_000).to_string();
        let channel = |id: &str, kind: u64, parent: &str, last: &str| {
            json!({"id": id, "type": kind, "name": format!("c{id}"), "parent_id": parent,
                "position": id.parse::<u64>().unwrap(), "last_message_id": last})
        };
        let mut channels = vec![
            json!({"id": "10", "type": 4, "name": "forum-gtid", "position": 1}),
            json!({"id": "20", "type": 4, "name": "open", "position": 2}),
            json!({"id": "30", "type": 4, "name": "muted", "position": 3}),
            channel("11", 0, "10", &new),
            channel("12", 0, "10", &old),
            channel("13", 15, "10", &new),
            channel("14", 0, "10", &new),
            json!({"id": "15", "type": 2, "name": "voice", "parent_id": "10", "position": 15}),
            channel("16", 15, "10", &old),
            channel("17", 15, "10", &old),
            channel("18", 5, "10", &old),
            channel("21", 0, "20", &old),
            channel("31", 0, "30", &new),
        ];
        // Members may not see channel 19; the list leaves it out on permissions, before any collapse rule.
        let mut hidden = channel("19", 0, "10", &new);
        hidden["permission_overwrites"] =
            json!([{"id": "100", "type": 0, "allow": "0", "deny": "1024"}]);
        channels.push(hidden);
        // Old messages read up to `old`; the threads were joined a minute ago and stay active for a day.
        let read = [
            "11", "12", "13", "14", "16", "17", "18", "19", "21", "31", "161", "171",
        ]
        .map(|id| json!({"id": id, "last_message_id": old}));
        let thread = |id: &str, parent: &str, last: &str| {
            json!({"id": id, "type": 11, "parent_id": parent, "name": format!("t{id}"),
                "last_message_id": last, "thread_metadata": {"archived": false,
                "auto_archive_duration": 1440}, "member": {"flags": 1,
                "join_timestamp": chrono::Utc::now().to_rfc3339()}})
        };
        let mut stores = dc_state::Stores::default();
        stores.dispatch(
            "READY",
            &json!({"user": {"id": "3", "username": "me"}, "users": [],
                "guilds": [{"id": "100", "name": "fixture", "features": ["COMMUNITY"],
                    "roles": [{"id": "100", "name": "@everyone", "permissions": "1024"}],
                    "channels": channels,
                    "threads": [thread("161", "16", &new), thread("171", "17", &old)]}],
                "read_state": {"entries": read},
                "user_guild_settings": {"entries": [{"guild_id": "100",
                    "channel_overrides": [
                    {"channel_id": "10", "collapsed": true, "flags": OPT_IN},
                    {"channel_id": "30", "collapsed": true, "muted": true, "flags": OPT_IN},
                    {"channel_id": "20", "flags": OPT_IN},
                    {"channel_id": "14", "muted": true},
                    {"channel_id": "17", "flags": FAVORITE}]}]}}),
        );
        stores
    }

    #[test]
    fn a_collapsed_category_keeps_unread_channels_and_those_listing_unread_threads() {
        let stores = collapsed_guild();
        let guild = &stores.guilds[0];
        let now = chrono::Utc::now();
        let hides = |id: Id, attention: bool| {
            let channel = guild.channels.iter().find(|row| row.id == id).unwrap();
            collapse_hides(
                &stores,
                guild,
                channel,
                || attention,
                || !listed_threads(&stores, guild, id).is_empty(),
                now,
            )
        };
        let visible = |id: Id| {
            let channel = guild.channels.iter().find(|row| row.id == id).unwrap();
            sidebar_channel_visible(guild, channel, stores.me(), None)
        };
        assert!(visible(11) && visible(13) && !visible(19));
        // Unread text and forum channels stay under the collapsed header.
        assert!(!hides(11, false));
        assert!(!hides(13, false));
        // A read forum stays while it lists one of its joined unread threads.
        assert_eq!(listed_threads(&stores, guild, 16), vec![161]);
        assert!(!hides(16, false));
        // Read, muted and voice channels leave, as does everything under a muted collapsed category.
        assert!(hides(12, false));
        assert!(hides(14, false));
        assert!(hides(15, false));
        assert!(hides(31, false));
        // An open or mentioned channel stays whatever its state.
        assert!(!hides(18, true));
        assert!(!hides(31, true));
        // Categories and channels of an open category are never hidden by a collapse.
        assert!(!hides(10, false));
        assert!(!hides(21, false));
        // A pinned channel is outside its collapsed category and lists its read but active threads.
        assert!(!hides(17, false));
        assert_eq!(listed_threads(&stores, guild, 17), vec![171]);
    }

    #[test]
    fn the_collapsed_category_rule_follows_the_render_levels() {
        // (kind, muted, category muted, unread) -> kept without attention or threads.
        let text = ChannelKind::Text;
        let forum = ChannelKind::Other(15);
        assert!(collapsed_category_keeps(
            text, false, false, false, false, true
        ));
        assert!(!collapsed_category_keeps(
            text, false, false, false, false, false
        ));
        assert!(collapsed_category_keeps(
            forum, false, false, false, false, true
        ));
        assert!(!collapsed_category_keeps(
            forum, false, false, false, false, false
        ));
        assert!(!collapsed_category_keeps(
            text, false, false, true, false, true
        ));
        assert!(!collapsed_category_keeps(
            text, false, false, false, true, true
        ));
        for vocal_or_store in [
            ChannelKind::Voice,
            ChannelKind::Other(13),
            ChannelKind::Other(6),
        ] {
            assert!(!collapsed_category_keeps(
                vocal_or_store,
                false,
                false,
                false,
                false,
                true
            ));
            assert!(collapsed_category_keeps(
                vocal_or_store,
                true,
                false,
                false,
                false,
                false
            ));
        }
        // Attention and listed threads win over mute and read state.
        assert!(collapsed_category_keeps(
            text, true, false, true, true, false
        ));
        assert!(collapsed_category_keeps(
            forum, false, true, true, true, false
        ));
    }
}
