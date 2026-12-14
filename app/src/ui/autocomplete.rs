//! The composer's suggestion popup for `@`, `#`, `#!`, `:` and a first word `+:` (the reaction shortcut). The rules (what is offered, in which order, what
//! goes into the text) live in `dc_state::autocomplete`, ported from modules 84046, 31498, 997625 and 927659; the
//! rows and sizes are from `design/dom/channel/autocomplete-*-darker-cozy.json`.

use super::{Root, avatar_source, color, icon, picker, status_dot_sized};
use crate::net::Request;
use dc_state::autocomplete::{self as ac, ChannelHit, Global, HitKind, Kind, Trigger};
use dc_state::{Channel, Id, User, permissions};
use dc_tokens::emoji_data::EMOJIS;
use gpui::{
    AnyElement, Context, FontWeight, IntoElement, MouseButton, ScrollHandle, Window, div, img,
    prelude::*, px, relative,
};
use std::collections::HashMap;
use std::time::{Duration, Instant};

/// `useRequestMembers`: the wait before asking the gateway, and how long an answer stays good.
const REQUEST_DELAY: Duration = Duration::from_millis(200);
const REQUEST_TTL: Duration = Duration::from_secs(60);
/// Emoji the list shows at most (`MAX_EMOJI_RESULTS` when stickers are off).
const EMOJI_LIMIT: usize = 50;

#[derive(Clone, Debug)]
pub(super) enum Entry {
    User {
        user: User,
        name: String,
    },
    Role {
        id: Id,
        name: String,
        color: u32,
    },
    Global(Global),
    Channel {
        hit: ChannelHit,
        secondary: String,
    },
    Emoji {
        item: picker::Item,
        name: String,
        insert: String,
    },
    /// A sticker the `:` list offers while "Show stickers in autocomplete results" is on (module 496533). The row's
    /// right side names the server or pack it belongs to.
    Sticker {
        sticker: dc_state::stickers::Sticker,
        source: String,
    },
}

impl Entry {
    /// What accepting the row puts in the text.
    fn markup(&self) -> String {
        match self {
            Self::User { user, .. } => ac::user_markup(user.id),
            Self::Role { id, .. } => ac::role_markup(*id),
            Self::Global(global) => global.text().to_owned(),
            Self::Channel { hit, .. } => ac::channel_markup(hit.id),
            Self::Emoji { insert, .. } => insert.clone(),
            // Choosing a sticker sends it; the text it replaces is removed.
            Self::Sticker { .. } => String::new(),
        }
    }
}

pub(super) struct Open {
    pub trigger: Trigger,
    pub entries: Vec<Entry>,
    pub selected: usize,
    pub scroll: ScrollHandle,
}

#[derive(Default)]
pub(super) struct State {
    pub open: Option<Open>,
    /// Escape hides the list until the text changes: the text it was hidden at.
    pub(super) hidden: Option<String>,
    /// The text and caret the list was last built for.
    signature: Option<(String, usize)>,
    /// `guild:query` (or `ids:...`) to when op 8 was asked, so a repeat inside a minute is skipped.
    searches: HashMap<String, Instant>,
    scheduled: Option<String>,
    /// The mention query the list is built for now.
    query: Option<String>,
    /// Module 717020 (`LegacyChatInputExplanationModal`): `"You're using the legacy chat input"` (`G9HG5O`).
    pub(super) legacy_explanation_modal: bool,
    /// The last list of people `@` can offer and what it was built from: typing reads it on every keystroke.
    candidates: std::cell::RefCell<Option<(CandidatesKey, Candidates)>>,
}

/// The people `@` can offer, with the name each is ranked and shown by.
pub(super) type Candidates = std::rc::Rc<Vec<(User, Option<String>)>>;

/// What the list of people `@` can offer depends on. The stores only change through an update, which moves the
/// data revision, and a change of guild or channel moves it as well; the ids are kept anyway.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct CandidatesKey {
    revision: u64,
    plugins: u64,
    scope: super::plugin_hooks::universal_mention::MentionScope,
    guild: Option<Id>,
    channel: Option<Id>,
}

/// The cached list when it was built for `key`.
fn cached_candidates(
    cell: &std::cell::RefCell<Option<(CandidatesKey, Candidates)>>,
    key: CandidatesKey,
) -> Option<Candidates> {
    match &*cell.borrow() {
        Some((built_for, list)) if *built_for == key => Some(list.clone()),
        _ => None,
    }
}

/// One line of the popup: a title, a rule or a row (an index into `entries`).
enum Line {
    Heading(String),
    Divider,
    Row(usize),
}

/// The section title of module 496533 (`_`): the plain title without a query, or the "matching" one with the query
/// as the section types it (`getQuery`).
fn title(with_query: &str, without: &str, query: &str, typed: &str) -> String {
    if query.is_empty() {
        dc_intl::t(without).to_owned()
    } else {
        dc_intl::format(with_query, &[("prefix", dc_intl::Arg::from(typed))])
    }
}

fn lines(open: &Open) -> Vec<Line> {
    let query = &open.trigger.query;
    let users = open
        .entries
        .iter()
        .any(|entry| matches!(entry, Entry::User { .. }));
    let globals = open
        .entries
        .iter()
        .any(|entry| matches!(entry, Entry::Global(_)));
    let mut out = Vec::new();
    let mut last_group = None;
    for (index, entry) in open.entries.iter().enumerate() {
        let group = match entry {
            Entry::User { .. } => 0,
            Entry::Global(_) => 1,
            Entry::Role { .. } => 2,
            Entry::Channel { hit, .. } if hit.kind == HitKind::Voice => 3,
            Entry::Channel { .. } => 4,
            Entry::Emoji { .. } => 5,
            Entry::Sticker { .. } => 6,
        };
        if last_group != Some(group) {
            if last_group.is_some() && matches!(group, 1 | 2 | 6) {
                out.push(Line::Divider);
            }
            let heading = match group {
                // The mention section has one title (module 496533): Members, or Options when it lists no member but
                // global mentions, or Roles when it lists only roles; a rule parts the three groups.
                0..=2 if last_group.is_none() => Some(if users {
                    title("rPNimn", "9Oq93m", query, &format!("@{query}"))
                } else if globals {
                    title("pg0anB", "+1H47t", query, &format!("@{query}"))
                } else {
                    title("MLiD1e", "LPJmL/", query, &format!("@{query}"))
                }),
                // A voice channel's query keeps the `!` it starts with out of the title.
                3 => Some(title("rMUL3+", "CYnO4s", query, &format!("#!{query}"))),
                4 => Some(title("UhnmJD", "nIfr0Y", query, &format!("#{query}"))),
                // `REACTIONS`: "Add reaction +:query" (`getQuery`).
                5 if open.trigger.kind == Kind::Reaction => {
                    Some(title("o1Nmpc", "sMOuuS", query, &format!("+:{query}")))
                }
                5 => Some(title("ksAVYt", "sMOuuS", query, &format!(":{query}"))),
                6 => Some(title("uferGG", "fT+Yjp", query, &format!(":{query}"))),
                _ => None,
            };
            out.extend(heading.map(Line::Heading));
            last_group = Some(group);
        }
        out.push(Line::Row(index));
    }
    out
}

impl Root {
    /// Rebuilds the list for the word before the caret. Called whenever the composer changes.
    pub(super) fn refresh_autocomplete(&mut self, force: bool, cx: &mut Context<Self>) {
        if force {
            // A forced refresh follows new members (`GUILD_MEMBERS_CHUNK`), applied before the data revision moves.
            *self.autocomplete.candidates.borrow_mut() = None;
        }
        let (text, caret) = {
            let composer = self.composer.read(cx);
            (composer.text().to_owned(), composer.collapsed_caret())
        };
        // The sticker rows need the pack list, which is otherwise fetched when the picker's tab opens.
        if self.pref_on("chat_stickers_autocomplete", false)
            && !self.stores.stickers.has_loaded_packs()
            && self.requested.insert(super::stickers::PACKS_KEY.to_owned())
        {
            let _ = self.requests.send(crate::net::Request::Fetch {
                key: super::stickers::PACKS_KEY.to_owned(),
                route: super::stickers::PACKS_ROUTE.to_owned(),
            });
        }
        let signature = caret.map(|caret| (text.clone(), caret));
        if !force && signature == self.autocomplete.signature {
            return;
        }
        self.autocomplete.signature = signature;
        if self.slash_convert(&text, cx) {
            return;
        }
        if self.slash.pending.is_some() {
            self.request_slash_autocomplete(cx);
        }
        if self.autocomplete.hidden.as_ref() != Some(&text) {
            self.autocomplete.hidden = None;
        }
        let trigger = match (caret, &self.autocomplete.hidden) {
            (Some(caret), None) => ac::detect(&text, caret, self.guild.is_none())
                // Not in the pinned client: BetterPlusReacts (`plugin_hooks/better_plus_reacts.rs`).
                .or_else(|| super::plugin_hooks::better_plus_reacts_trigger(&text, caret)),
            _ => None,
        };
        // `/` has its own list, with its own rail and rows.
        let slash_query = trigger
            .as_ref()
            .filter(|trigger| trigger.kind == Kind::Command)
            .map(|trigger| trigger.query.clone());
        let trigger = trigger.filter(|trigger| trigger.kind != Kind::Command);
        self.refresh_slash(slash_query.as_deref(), cx);
        let previous = self.autocomplete.open.take();
        self.autocomplete.query = trigger
            .as_ref()
            .filter(|trigger| trigger.kind == Kind::Mention)
            .map(|trigger| trigger.query.clone());
        let Some(trigger) = trigger else {
            if previous.is_some() {
                self.redraw_composer(cx);
            }
            return;
        };
        let entries = match trigger.kind {
            Kind::Mention => self.mention_entries(&trigger.query),
            Kind::Channel => self.channel_entries(&trigger.query, false),
            Kind::VoiceChannel => self.channel_entries(&trigger.query, true),
            Kind::Emoji => self.emoji_entries(&trigger.query, true),
            Kind::Reaction => self.reaction_entries(&trigger.query),
            Kind::Command => Vec::new(),
        };
        self.request_autocomplete_images(&entries);
        if trigger.kind == Kind::Mention {
            self.schedule_member_search(&trigger.query, cx);
        }
        if entries.is_empty() {
            if previous.is_some() {
                self.redraw_composer(cx);
            }
            return;
        }
        let (selected, scroll) = match previous {
            Some(open)
                if open.trigger.kind == trigger.kind && open.trigger.query == trigger.query =>
            {
                (open.selected.min(entries.len() - 1), open.scroll)
            }
            _ => (0, ScrollHandle::new()),
        };
        self.autocomplete.open = Some(Open {
            trigger,
            entries,
            selected,
            scroll,
        });
        self.redraw_composer(cx);
    }

    /// Redraws the composer, where the suggestion lists are drawn, and only what contains it. A notify of the main
    /// view would redraw every region with it, the message list included, on each keystroke while a list is open.
    pub(super) fn redraw_composer(&self, cx: &mut Context<Self>) {
        super::regions::wake_views(cx, &[self.composer.entity_id()]);
    }

    /// The channel `@` and `#` are about: the current one, or a thread's parent.
    pub(super) fn autocomplete_channel(&self) -> Option<Channel> {
        if let Some(channel) = self.current_channel() {
            return Some(channel.clone());
        }
        let thread = self.current_thread()?;
        self.current_guild()?
            .channels
            .iter()
            .find(|channel| channel.id == thread.parent_id)
            .cloned()
    }

    /// The people `@` can offer, with the name each is ranked and shown by. Built once per change of the stores,
    /// the guild, the channel or the plugin settings: copying every member on each keystroke stalled typing in
    /// large servers.
    pub(super) fn mention_candidates(&self) -> Candidates {
        let scope = super::plugin_hooks::universal_mention::scope();
        let key = CandidatesKey {
            revision: self.data_revision,
            plugins: crate::plugins::revision(),
            scope,
            guild: self.guild,
            channel: self.channel,
        };
        if let Some(list) = cached_candidates(&self.autocomplete.candidates, key) {
            return list;
        }
        let list = Candidates::new(self.build_mention_candidates(scope));
        *self.autocomplete.candidates.borrow_mut() = Some((key, list.clone()));
        list
    }

    fn build_mention_candidates(
        &self,
        scope: super::plugin_hooks::universal_mention::MentionScope,
    ) -> Vec<(User, Option<String>)> {
        let mut out: Vec<(User, Option<String>)> = Vec::new();
        if let Some(guild) = self.current_guild() {
            let channel = self.autocomplete_channel();
            for member in self.stores.members.of(guild.id) {
                if member.pending && !scope.bypass_channel_access {
                    continue;
                }
                if !scope.bypass_channel_access
                    && let Some(channel) = &channel
                    && !ac::member_can_view(guild, channel, member)
                {
                    continue;
                }
                out.push((member.user.clone(), member.nick.clone()));
            }
        } else if let Some(dm) = self.current_dm() {
            // `queryChannelUsers` in a DM or group DM: each recipient is ranked by the friend nickname given to
            // them (`RelationshipStore.getNickname`) as well as by their own names.
            for id in &dm.recipients {
                if let Some(user) = self.stores.users.get(id) {
                    out.push((user.clone(), self.nickname_for(*id).map(str::to_owned)));
                }
            }
        }
        super::plugin_hooks::universal_mention::append_extra_users(
            &mut out,
            &self.stores.users,
            &self.stores.private_channels,
            scope,
        );
        if let Some(me) = &self.stores.current_user
            && !out.iter().any(|(user, _)| user.id == me.id)
        {
            out.push((me.clone(), None));
        }
        out
    }

    fn mention_entries(&self, query: &str) -> Vec<Entry> {
        let candidates = self.mention_candidates();
        let users: Vec<usize> = if query.is_empty() {
            // `getRecentlyTalkedUsers`: authors of the channel's messages, newest first.
            let mut picked: Vec<usize> = Vec::new();
            if let Some(messages) = self
                .channel
                .and_then(|channel| self.stores.messages.get(&channel))
            {
                for message in messages.iter().rev() {
                    if picked.len() >= ac::LIMIT {
                        break;
                    }
                    if message.author.bot || message.webhook_id.is_some() {
                        continue;
                    }
                    if let Some(index) = candidates
                        .iter()
                        .position(|(user, _)| user.id == message.author.id)
                        && !picked.contains(&index)
                    {
                        picked.push(index);
                    }
                }
            }
            picked
        } else {
            let refs: Vec<(&User, Option<&str>)> = candidates
                .iter()
                .map(|(user, nick)| (user, nick.as_deref()))
                .collect();
            ac::rank_members(query, &refs, ac::LIMIT)
                .into_iter()
                .map(|ranked| ranked.index)
                .collect()
        };
        let everyone = self
            .autocomplete_channel()
            .is_some_and(|channel| self.can_in_channel(&channel, ac::MENTION_EVERYONE));
        let rules = ac::MentionRules {
            everyone,
            private: self.guild.is_none(),
        };
        let found = ac::mention_results(query, users, self.current_guild(), rules);
        let mut entries = Vec::new();
        for index in found.users {
            let (user, nick) = &candidates[index];
            let name = self
                .smyn_first_name(
                    user,
                    self.guild,
                    super::plugin_hooks::show_me_your_name::Place::SearchAutocomplete,
                )
                .unwrap_or_else(|| {
                    // In a server the candidate's name is the server nickname; in a DM it is already the friend
                    // nickname, and the row looks the friend nickname up for anyone else the list holds.
                    let (server_nick, friend_nick) = match self.guild {
                        Some(_) => (nick.as_deref(), None),
                        None => (None, nick.as_deref().or(self.nickname_for(user.id))),
                    };
                    ac::user_row_name(user, server_nick, friend_nick, self.guild.is_some())
                });
            entries.push(Entry::User {
                user: user.clone(),
                name,
            });
        }
        let roles: Vec<Entry> = self
            .current_guild()
            .map(|guild| {
                found
                    .roles
                    .iter()
                    .map(|&id| Entry::Role {
                        id,
                        name: guild.roles.get(&id).cloned().unwrap_or_default(),
                        color: guild.role_info.get(&id).map_or(0, |info| info.color),
                    })
                    .collect()
            })
            .unwrap_or_default();
        let listed = entries.len() + roles.len() + found.globals.len();
        entries.extend(found.globals.into_iter().map(Entry::Global));
        // `@game` (while the games setting is on) and `@time` follow `@everyone` and `@here`.
        entries.extend(
            ac::extra_globals_with(
                query,
                listed,
                self.pref_on("chat_game_mentions_autocomplete", true),
                super::plugin_hooks::at_someone::at_someone_on(),
            )
            .into_iter()
            .map(Entry::Global),
        );
        // Module 496533's mention `renderResults`: members, then the global mentions, then the roles.
        entries.extend(roles);
        entries
    }

    fn channel_entries(&self, query: &str, voice: bool) -> Vec<Entry> {
        let Some(guild) = self.current_guild() else {
            return Vec::new();
        };
        let hits = ac::channel_results(
            guild,
            query,
            voice,
            self.stores.current_user.as_ref().map(|user| user.id),
            |channel| self.can_in_channel(channel, permissions::VIEW_CHANNEL),
        );
        hits.into_iter()
            .take(ac::LIMIT)
            .map(|hit| {
                let secondary = hit
                    .parent
                    .and_then(|parent| guild.channels.iter().find(|channel| channel.id == parent))
                    .map(|parent| parent.name.clone())
                    .unwrap_or_default();
                Entry::Channel { hit, secondary }
            })
            .collect()
    }

    /// `REACTIONS` of module 496533: with `addReactionShortcut` (the chat input), and Add Reactions here or a DM, the
    /// emoji for the query (`queryEmojiResults` with the reaction intention, at most 50, no stickers); an empty query
    /// finds none.
    fn reaction_entries(&self, query: &str) -> Vec<Entry> {
        let allowed = self.guild.is_none()
            || self
                .autocomplete_channel()
                .as_ref()
                .is_some_and(|channel| self.can_in_channel(channel, permissions::ADD_REACTIONS));
        if !allowed || query.is_empty() {
            return Vec::new();
        }
        self.emoji_entries(query, false)
    }

    fn emoji_entries(&self, query: &str, stickers: bool) -> Vec<Entry> {
        let now = picker::now_ms();
        let scores = self.emoji_frecency().scores(now);
        let tone = self.skin_tone();
        let mut found: Vec<(f64, String, Entry)> = Vec::new();
        for (index, emoji) in EMOJIS.iter().enumerate() {
            // Skin tone variants are the picker's; the list offers the base.
            if !emoji.diversity.is_empty() {
                continue;
            }
            if !super::plugin_hooks::whitelisted_emojis::allows_unicode_emoji(
                emoji.surrogates,
                emoji.names[0],
            ) {
                continue;
            }
            let Some(score) = emoji
                .names
                .iter()
                .filter(|name| ac::emoji_matches(name, query))
                .map(|name| ac::emoji_score(name, query, scores.get(emoji.names[0]).copied()))
                .reduce(f64::max)
            else {
                continue;
            };
            let shown = picker::toned(emoji, tone);
            found.push((
                score,
                emoji.names[0].to_owned(),
                Entry::Emoji {
                    item: picker::Item::Unicode(index as u16),
                    name: emoji.names[0].to_owned(),
                    insert: ac::unicode_markup(shown.surrogates),
                },
            ));
        }
        // Custom emoji: this server's, and every other server's with Nitro + USE_EXTERNAL_EMOJIS.
        let tier = self.account_premium();
        let channel_allows_external = self.guild.is_none()
            || self
                .autocomplete_channel()
                .as_ref()
                .is_none_or(|ch| self.can_in_channel(ch, permissions::USE_EXTERNAL_EMOJIS));
        // FakeNitro's emoji bypass lets the `CHAT` intention past the external, premium and animated checks of
        // `getEmojiUnavailableReason`; `preSend` then sends the ones the account may not use as links.
        let fake_nitro = super::plugin_hooks::fake_nitro::emoji_bypass();
        let can_external = fake_nitro
            || (tier.has(dc_state::premium::Feature::EmojisEverywhere) && channel_allows_external);
        let can_animated = fake_nitro || tier.has(dc_state::premium::Feature::AnimatedEmojis);
        for guild in &self.stores.guilds {
            if Some(guild.id) != self.guild && !can_external {
                continue;
            }
            // Not in the pinned client: NoServerEmojis' `shouldSkip` (`plugin_hooks.rs`).
            if super::plugin_hooks::no_server_emojis_skip(guild.id, self.guild) {
                continue;
            }
            for emoji in guild.emojis.iter().filter(|emoji| emoji.available) {
                if emoji.animated && !can_animated {
                    continue;
                }
                if !ac::emoji_matches(&emoji.name, query) {
                    continue;
                }
                let score = ac::emoji_score(
                    &emoji.name,
                    query,
                    scores.get(&emoji.id.to_string()).copied(),
                );
                found.push((
                    score,
                    emoji.name.clone(),
                    Entry::Emoji {
                        item: picker::Item::Custom {
                            id: emoji.id,
                            name: emoji.name.clone(),
                            animated: emoji.animated,
                        },
                        name: emoji.name.clone(),
                        insert: ac::custom_emoji_markup(&emoji.name, emoji.id, emoji.animated),
                    },
                ));
            }
        }
        found.sort_by(|a, b| {
            b.0.partial_cmp(&a.0)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.1.cmp(&b.1))
        });
        // Not in the pinned client: FavoriteEmojiFirst sorts every match (`maxCount: Infinity`) with the favourites
        // first, then the list is cut where it was (`plugin_hooks.rs`).
        if let Some(favorites) = self.favorite_emoji_first() {
            let (first, rest): (Vec<_>, Vec<_>) =
                found.into_iter().partition(|(_, _, entry)| match entry {
                    Entry::Emoji { item, .. } => favorites.contains(item),
                    _ => false,
                });
            found = first.into_iter().chain(rest).collect();
        }
        // `queryResults` of module 496533: with stickers on, at most 10 emoji are searched and the list keeps
        // `max(6, 10 - stickers)` of them after `max(4, 8 - emoji)` stickers; off, 50 emoji.
        let stickers_on = stickers
            && self.pref_on("chat_stickers_autocomplete", false)
            && query.chars().count() > 1;
        let limit = if stickers_on { 10 } else { EMOJI_LIMIT };
        let mut emoji: Vec<Entry> = found
            .into_iter()
            .take(limit)
            .map(|(_, _, entry)| entry)
            .collect();
        if !stickers_on {
            return emoji;
        }
        let stickers = self.sticker_entries(query, 4.max(8usize.saturating_sub(emoji.len())));
        emoji.truncate(6.max(limit.saturating_sub(stickers.len())));
        emoji.extend(stickers);
        emoji
    }

    /// `queryStickers([query], true, [channel, sendable])`: the stickers this account can send here.
    fn sticker_entries(&self, query: &str, take: usize) -> Vec<Entry> {
        let now = picker::now_ms();
        self.stores
            .stickers
            .search(
                query,
                now,
                |tags| {
                    tags.split(',')
                        .filter_map(|tag| {
                            dc_tokens::emoji_by_name(tag.trim()).map(|e| e.surrogates.to_owned())
                        })
                        .collect()
                },
                |guild| self.stores.guild(guild).map(|guild| guild.name.clone()),
                |sticker| self.sticker_is_sendable(sticker),
            )
            .into_iter()
            .take(take)
            .map(|hit| {
                let source = match (hit.sticker.guild_id, hit.sticker.pack_id) {
                    (Some(guild), _) => self
                        .stores
                        .guild(guild)
                        .map(|guild| guild.name.clone())
                        .unwrap_or_default(),
                    (None, Some(pack)) => self
                        .stores
                        .stickers
                        .pack(pack)
                        .map(|pack| pack.name.clone())
                        .unwrap_or_default(),
                    _ => String::new(),
                };
                Entry::Sticker {
                    sticker: hit.sticker,
                    source,
                }
            })
            .collect()
    }

    fn request_autocomplete_images(&mut self, entries: &[Entry]) {
        let mut sheet_cells = Vec::new();
        for entry in entries {
            match entry {
                Entry::User { user, .. } => {
                    let (key, url) = avatar_source(user);
                    self.request_image(key, url);
                }
                Entry::Sticker { sticker, .. } => self.request_sticker_art(sticker),
                Entry::Emoji { item, .. } => match item {
                    picker::Item::Custom { id, animated, .. } => {
                        let ext = if *animated { "gif" } else { "webp" };
                        self.request_image(
                            format!("custom:{id}"),
                            format!("https://cdn.discordapp.com/emojis/{id}.{ext}?size=48"),
                        );
                    }
                    picker::Item::Unicode(index) => {
                        let emoji = &EMOJIS[usize::from(*index)];
                        if emoji.sprite.is_none() {
                            self.request_emoji_image(emoji.surrogates);
                        } else {
                            sheet_cells.push(item.image_key(0));
                        }
                    }
                },
                _ => {}
            }
        }
        if !sheet_cells.is_empty() {
            self.ensure_emoji_sheet();
            self.request_emoji_cells(sheet_cells);
        }
    }

    pub(super) fn request_open_autocomplete_emoji_cells(&mut self) {
        let Some(open) = self.autocomplete.open.as_ref() else {
            return;
        };
        let cells: Vec<String> = open
            .entries
            .iter()
            .filter_map(|entry| match entry {
                Entry::Emoji {
                    item: item @ picker::Item::Unicode(index),
                    ..
                } if EMOJIS[usize::from(*index)].sprite.is_some() => Some(item.image_key(0)),
                _ => None,
            })
            .collect();
        if !cells.is_empty() {
            self.request_emoji_cells(cells);
        }
    }

    /// `useRequestMembers`: a query the loaded members may not cover goes to the gateway after 200 ms, once a minute
    /// per query; an empty query asks for the people who wrote in the channel instead. Answers arrive as
    /// `GUILD_MEMBERS_CHUNK` and refresh the list.
    fn schedule_member_search(&mut self, query: &str, cx: &mut Context<Self>) {
        let Some(guild) = self.guild else {
            return;
        };
        let (key, user_ids) = if query.is_empty() {
            let ids = self.unknown_authors(guild);
            if ids.is_empty() {
                return;
            }
            (
                format!("{guild}:ids:{}", self.channel.unwrap_or_default()),
                ids,
            )
        } else {
            (format!("{guild}:{query}"), Vec::new())
        };
        let fresh = self
            .autocomplete
            .searches
            .get(&key)
            .is_some_and(|asked| asked.elapsed() < REQUEST_TTL);
        if fresh || self.autocomplete.scheduled.as_deref() == Some(key.as_str()) {
            return;
        }
        self.autocomplete.scheduled = Some(key.clone());
        let query = query.to_owned();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(REQUEST_DELAY).await;
            let _ = this.update(cx, |this, _| {
                this.autocomplete.scheduled = None;
                // Only when the word is still the one that was asked for.
                if this.autocomplete.query.as_deref() != Some(query.as_str()) {
                    return;
                }
                this.autocomplete.searches.insert(key, Instant::now());
                let _ = this.requests.send(Request::GuildMembers {
                    guilds: vec![guild],
                    query,
                    limit: ac::LIMIT as u64,
                    user_ids,
                });
            });
        })
        .detach();
    }

    /// Authors of the channel's loaded messages whose member this session has not seen.
    fn unknown_authors(&self, guild: Id) -> Vec<u64> {
        let mut ids: Vec<u64> = Vec::new();
        for message in self
            .channel
            .and_then(|channel| self.stores.messages.get(&channel))
            .into_iter()
            .flatten()
        {
            if message.webhook_id.is_none()
                && self.stores.members.get(guild, message.author.id).is_none()
                && !ids.contains(&message.author.id)
            {
                ids.push(message.author.id);
            }
        }
        ids
    }

    /// Up, Down, Tab, Enter and Escape while the list is open. True when the key was used.
    pub(super) fn autocomplete_key(
        &mut self,
        keys: &gpui::Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(open) = self.autocomplete.open.as_mut() else {
            return false;
        };
        let plain = !(keys.modifiers.control || keys.modifiers.alt || keys.modifiers.platform);
        let count = open.entries.len();
        match keys.key.as_str() {
            "up" if plain && !keys.modifiers.shift => {
                open.selected = (open.selected + count - 1) % count;
                self.scroll_autocomplete_to_selection();
            }
            "down" if plain && !keys.modifiers.shift => {
                open.selected = (open.selected + 1) % count;
                self.scroll_autocomplete_to_selection();
            }
            "tab" | "enter" if plain && !keys.modifiers.shift => {
                let selected = open.selected;
                self.accept_autocomplete(selected, window, cx);
                return true;
            }
            "escape" if plain => {
                self.autocomplete.hidden = Some(self.composer.read(cx).text().to_owned());
                self.autocomplete.open = None;
            }
            _ => return false,
        }
        cx.notify();
        true
    }

    fn scroll_autocomplete_to_selection(&self) {
        let Some(open) = &self.autocomplete.open else {
            return;
        };
        let at = lines(open)
            .iter()
            .position(|line| matches!(line, Line::Row(index) if *index == open.selected));
        if let Some(at) = at {
            open.scroll.scroll_to_item(at);
        }
    }

    /// Puts the row's markup where the word was, with a space after it, and keeps typing in the composer.
    pub(super) fn accept_autocomplete(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(open) = self.autocomplete.open.take() else {
            return;
        };
        let Some(entry) = open.entries.get(index) else {
            return;
        };
        if let Entry::Sticker { sticker, .. } = entry {
            // `sendSticker` after `insertText("")`: the typed `:word` goes, the sticker is sent or staged.
            let id = sticker.id;
            let Trigger { start, end, .. } = open.trigger;
            self.composer.update(cx, |composer, cx| {
                composer.replace_range(start..end, "", cx);
            });
            self.choose_sticker(id, false, cx);
            let focus = gpui::Focusable::focus_handle(self.composer.read(cx), cx);
            window.focus(&focus, cx);
            cx.notify();
            return;
        }
        // `REACTIONS.onSelect`: `sendMessage("+:name:")`, which the send path's reaction rule takes.
        if open.trigger.kind == Kind::Reaction
            && let Entry::Emoji { name, .. } = entry
        {
            // The typed pluses go with it: one in the pinned client, more with BetterPlusReacts.
            let pluses = self
                .composer
                .read(cx)
                .text()
                .get(open.trigger.start..)
                .unwrap_or("")
                .chars()
                .take_while(|ch| *ch == '+')
                .count()
                .max(1);
            let content = format!("{}:{name}:", "+".repeat(pluses));
            self.composer
                .update(cx, |composer, _| composer.set_text(""));
            self.last_typing_sent = None;
            self.send_typed(content, cx);
            let focus = gpui::Focusable::focus_handle(self.composer.read(cx), cx);
            window.focus(&focus, cx);
            cx.notify();
            return;
        }
        let insert = format!("{} ", entry.markup());
        let Trigger { start, end, .. } = open.trigger;
        self.composer.update(cx, |composer, cx| {
            composer.replace_range(start..end, &insert, cx);
        });
        let focus = gpui::Focusable::focus_handle(self.composer.read(cx), cx);
        window.focus(&focus, cx);
        cx.notify();
    }

    fn autocomplete_row(
        &self,
        index: usize,
        entry: &Entry,
        selected: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (height_pad, content): (f32, AnyElement) = match entry {
            Entry::User { user, name } => {
                let (key, _) = avatar_source(user);
                // The account's own presence is its settings status; others come from presences and member chunks.
                let status = if self
                    .stores
                    .current_user
                    .as_ref()
                    .is_some_and(|me| me.id == user.id)
                {
                    self.stores.status.clone()
                } else {
                    self.stores.status(user.id).to_owned()
                };
                let avatar = div()
                    .relative()
                    .size(px(24.))
                    .flex_none()
                    .child(
                        div()
                            .size(px(24.))
                            .rounded_full()
                            .overflow_hidden()
                            .children(
                                self.images
                                    .get(&key)
                                    .map(|image| img(image.clone()).size(px(24.)).rounded_full()),
                            ),
                    )
                    .child(status_dot_sized(
                        &status,
                        "--background-surface-high",
                        8.,
                        3.,
                    ));
                (
                    8.,
                    self.row_content(
                        Some(avatar.into_any_element()),
                        name,
                        None,
                        ac::user_row_tag(user).to_owned(),
                        selected,
                    ),
                )
            }
            Entry::Role {
                name, color: tint, ..
            } => (
                8.,
                self.row_content(
                    None,
                    &format!("@{name}"),
                    (*tint != 0).then_some(*tint),
                    "Notify users with this role who have permission to view this channel."
                        .to_owned(),
                    selected,
                ),
            ),
            Entry::Global(global) => (
                8.,
                self.row_content(
                    None,
                    global.text(),
                    None,
                    global.description().to_owned(),
                    selected,
                ),
            ),
            Entry::Channel { hit, secondary } => {
                let name = match hit.kind {
                    HitKind::Voice => "channel_type_voice",
                    HitKind::Thread => "system_thread",
                    _ => "text_channel",
                };
                (
                    8.,
                    self.row_content(
                        Some(icon(name, 16., "--interactive-text-default").into_any_element()),
                        &hit.name,
                        None,
                        secondary.clone(),
                        selected,
                    ),
                )
            }
            Entry::Sticker { sticker, source } => (
                4.,
                self.row_content(
                    Some(
                        div()
                            .size(px(40.))
                            .flex_none()
                            .children(self.sticker_picture(sticker.id, 40.))
                            .into_any_element(),
                    ),
                    &sticker.name,
                    None,
                    source.clone(),
                    selected,
                ),
            ),
            Entry::Emoji { item, name, .. } => {
                let picture = match item {
                    picker::Item::Unicode(at) => {
                        self.images.get(&item.image_key(0)).or_else(|| {
                            self.images
                                .get(&format!("emoji:{}", EMOJIS[usize::from(*at)].surrogates))
                        })
                    }
                    picker::Item::Custom { .. } => self.images.get(&item.image_key(0)),
                };
                let image = div()
                    .size(px(20.))
                    .flex_none()
                    .children(picture.map(|image| img(image.clone()).size(px(20.))));
                (
                    4.,
                    self.row_content(
                        Some(image.into_any_element()),
                        &format!(":{name}:"),
                        None,
                        String::new(),
                        selected,
                    ),
                )
            }
        };
        div()
            .id(("autocomplete-row", index))
            .px(px(8.))
            .cursor_pointer()
            .child(
                div()
                    .px(px(8.))
                    .py(px(height_pad))
                    .rounded(px(3.))
                    .when(selected, |this| {
                        this.bg(color("--interactive-background-hover"))
                    })
                    .child(content),
            )
            .on_mouse_move(cx.listener(move |this, _, _, cx| {
                if let Some(open) = this.autocomplete.open.as_mut()
                    && open.selected != index
                {
                    open.selected = index;
                    cx.notify();
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, window, cx| {
                    this.accept_autocomplete(index, window, cx);
                    cx.stop_propagation();
                }),
            )
            .into_any_element()
    }

    fn row_content(
        &self,
        lead: Option<AnyElement>,
        primary: &str,
        tint: Option<u32>,
        secondary: String,
        _selected: bool,
    ) -> AnyElement {
        div()
            .flex()
            .items_center()
            .min_h(px(if secondary.is_empty() { 23. } else { 0. }))
            .gap(px(8.))
            .children(lead)
            .child(
                div()
                    .flex_none()
                    .text_size(px(16.))
                    .line_height(px(20.))
                    .font_weight(FontWeight(400.))
                    .text_color(match tint {
                        Some(rgb) => gpui::rgb(rgb).into(),
                        None => gpui::Hsla::from(color("--interactive-text-active")),
                    })
                    .child(primary.to_owned()),
            )
            .when(!secondary.is_empty(), |this| {
                this.child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .ml(px(8.))
                        .truncate()
                        .text_right()
                        .text_size(px(12.))
                        .line_height(px(16.))
                        .font_weight(FontWeight(400.))
                        .text_color(color("--interactive-text-default"))
                        .child(secondary),
                )
            })
            .into_any_element()
    }

    /// The popup, placed 8px above the composer and spanning it.
    pub(super) fn autocomplete_popup(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let open = self.autocomplete.open.as_ref()?;
        let children: Vec<AnyElement> = lines(open)
            .into_iter()
            .map(|line| match line {
                Line::Heading(text) => div()
                    .px(px(8.))
                    .pt(px(8.))
                    .pb(px(8.))
                    .child(
                        div()
                            .py(px(4.))
                            .text_size(px(14.))
                            .line_height(px(18.6667))
                            .font_weight(FontWeight(500.))
                            .text_color(color("--interactive-text-default"))
                            .child(text),
                    )
                    .into_any_element(),
                Line::Divider => div()
                    .px(px(16.))
                    .h(px(17.))
                    .pt(px(8.))
                    .child(div().h(px(1.)).bg(color("--border-subtle")))
                    .into_any_element(),
                Line::Row(index) => {
                    self.autocomplete_row(index, &open.entries[index], index == open.selected, cx)
                }
            })
            .collect();
        Some(
            div()
                .id("autocomplete")
                .absolute()
                .left(px(8.))
                .right(px(16.))
                .bottom(relative(1.))
                .mb(px(8.))
                .occlude()
                .rounded(px(5.))
                .bg(color("--background-surface-high"))
                .shadow(vec![
                    gpui::BoxShadow {
                        color: gpui::hsla(0., 0., 1., 0.08),
                        offset: gpui::point(px(0.), px(0.)),
                        blur_radius: px(0.),
                        spread_radius: px(1.),
                        inset: false,
                    },
                    gpui::BoxShadow {
                        color: gpui::hsla(0., 0., 0., 0.24),
                        offset: gpui::point(px(0.), px(12.)),
                        blur_radius: px(24.),
                        spread_radius: px(0.),
                        inset: false,
                    },
                ])
                .pb(px(8.))
                .pr(px(8.))
                .child(
                    div()
                        .id("autocomplete-scroll")
                        .max_h(px(490.))
                        .overflow_y_scroll()
                        .track_scroll(&open.scroll)
                        .children(children),
                )
                .into_any_element(),
        )
    }

    /// Module 717020 (`LegacyChatInputExplanationModal`): 480px modal opened from legacy `/`
    /// autocomplete header link (`8a0P0y`). Title `G9HG5O`, subtitle `ZtUieE` with clickable
    /// `"User Settings > Accessibility"` link, primary `"Turn It Off"` (`VdzwlA`) disabling
    /// `enable_legacy_chat_input`.
    pub(super) fn legacy_chat_input_explanation_layer(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.autocomplete.legacy_explanation_modal {
            return None;
        }
        let _trigger_link = dc_intl::t("8a0P0y");
        let subtitle_runs = dc_intl::format_runs("ZtUieE", &[]);
        let mut lead_text = String::new();
        let mut link_text = String::new();
        let mut tail_text = String::new();
        let mut saw_link = false;
        for (chunk, hook) in subtitle_runs {
            if hook.as_deref() == Some("openSettingsHook") {
                link_text.push_str(&chunk);
                saw_link = true;
            } else if !saw_link {
                lead_text.push_str(&chunk);
            } else {
                tail_text.push_str(&chunk);
            }
        }
        let subtitle_row = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(4.))
            .text_size(px(14.))
            .line_height(px(20.))
            .text_color(color("--text-default"))
            .child(div().w_full().child(lead_text))
            .when(!link_text.is_empty(), |col| {
                col.child(
                    div()
                        .flex()
                        .items_baseline()
                        .child(
                            div()
                                .id("legacy-chat-settings-link")
                                .cursor_pointer()
                                .font_weight(FontWeight(500.))
                                .text_color(color("--text-link"))
                                .hover(|s| s.underline())
                                .child(link_text)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.autocomplete.legacy_explanation_modal = false;
                                    this.open_settings_section("Accessibility", cx);
                                })),
                        )
                        .when(!tail_text.is_empty(), |row| row.child(tail_text)),
                )
            });
        Some(
            gpui::deferred(
                div()
                    .id("legacy-chat-modal-backdrop")
                    .occlude()
                    .absolute()
                    .inset_0()
                    .bg(gpui::rgba(0x000000b3))
                    .flex()
                    .items_center()
                    .justify_center()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.autocomplete.legacy_explanation_modal = false;
                        cx.notify();
                    }))
                    .child(
                        div()
                            .id("legacy-chat-explanation-modal")
                            .occlude()
                            .on_click(|_, _, cx| cx.stop_propagation())
                            .w(px(480.))
                            .rounded(px(12.))
                            .border_1()
                            .border_color(color("--border-subtle"))
                            .bg(color("--background-surface-high"))
                            .shadow_lg()
                            .p(px(24.))
                            .flex()
                            .flex_col()
                            .gap(px(14.))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(12.))
                                    .child(
                                        div()
                                            .text_size(px(20.))
                                            .line_height(px(24.))
                                            .font_weight(FontWeight(600.))
                                            .text_color(color("--text-strong"))
                                            .child(dc_intl::t("G9HG5O")),
                                    )
                                    .child(
                                        div()
                                            .id("legacy-chat-modal-close")
                                            .size(px(24.))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .cursor_pointer()
                                            .child(icon("lb_close", 20., "--text-muted"))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.autocomplete.legacy_explanation_modal = false;
                                                cx.notify();
                                            })),
                                    ),
                            )
                            .child(subtitle_row)
                            .child(
                                div().mt(px(8.)).flex().justify_end().child(
                                    div()
                                        .id("legacy-chat-turn-off")
                                        .h(px(38.))
                                        .px(px(20.))
                                        .rounded(px(8.))
                                        .bg(color("--control-primary-background-default"))
                                        .hover(|s| {
                                            s.bg(color("--control-primary-background-hover"))
                                        })
                                        .cursor_pointer()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_size(px(14.))
                                        .font_weight(FontWeight(600.))
                                        .text_color(color("--white"))
                                        .child(dc_intl::t("VdzwlA"))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.setting_choices.insert(
                                                "enable_legacy_chat_input",
                                                super::settings::Choice::On(false),
                                            );
                                            this.autocomplete.legacy_explanation_modal = false;
                                            cx.notify();
                                        })),
                                ),
                            ),
                    ),
            )
            .with_priority(6)
            .into_any_element(),
        )
    }

    #[cfg(feature = "capture")]
    pub(crate) fn script_legacy_chat_modal(&mut self, arg: &str, cx: &mut Context<Self>) -> String {
        self.autocomplete.legacy_explanation_modal = !arg.eq_ignore_ascii_case("close");
        cx.notify();
        format!(
            "legacy-chat-modal: open={}",
            self.autocomplete.legacy_explanation_modal
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_mention_list_is_reused_until_what_it_was_built_from_changes() {
        let key = CandidatesKey {
            revision: 4,
            plugins: 1,
            scope: Default::default(),
            guild: Some(10),
            channel: Some(20),
        };
        let cell = std::cell::RefCell::new(None);
        assert!(cached_candidates(&cell, key).is_none());
        let list = Candidates::new(Vec::new());
        *cell.borrow_mut() = Some((key, list.clone()));
        // Typing again with nothing else changed: the same list, not a copy.
        let again = cached_candidates(&cell, key).unwrap();
        assert!(std::rc::Rc::ptr_eq(&again, &list));
        for changed in [
            CandidatesKey { revision: 5, ..key },
            CandidatesKey { plugins: 2, ..key },
            CandidatesKey {
                scope: super::super::plugin_hooks::universal_mention::MentionScope {
                    bypass_channel_access: true,
                    ..Default::default()
                },
                ..key
            },
            CandidatesKey {
                guild: Some(11),
                ..key
            },
            CandidatesKey {
                channel: Some(21),
                ..key
            },
        ] {
            assert!(cached_candidates(&cell, changed).is_none());
        }
    }

    fn open(entries: Vec<Entry>, query: &str) -> Open {
        Open {
            trigger: Trigger {
                kind: Kind::Mention,
                query: query.to_owned(),
                start: 0,
                end: 1,
            },
            entries,
            selected: 0,
            scroll: ScrollHandle::new(),
        }
    }

    fn user(id: Id) -> Entry {
        Entry::User {
            user: User {
                id,
                ..User::default()
            },
            name: String::new(),
        }
    }

    #[test]
    fn members_then_a_rule_then_the_global_mentions_with_titles_where_the_official_has_them() {
        let list = lines(&open(
            vec![
                user(1),
                user(2),
                Entry::Global(Global::Everyone),
                Entry::Global(Global::Here),
            ],
            "",
        ));
        let shape: Vec<&str> = list
            .iter()
            .map(|line| match line {
                Line::Heading(_) => "title",
                Line::Divider => "rule",
                Line::Row(_) => "row",
            })
            .collect();
        assert_eq!(shape, ["title", "row", "row", "rule", "row", "row"]);
        assert!(matches!(&list[0], Line::Heading(text) if text == "Members"));
    }

    fn role(id: u64) -> Entry {
        Entry::Role {
            id,
            name: String::new(),
            color: 0,
        }
    }

    #[test]
    fn the_mention_section_has_one_title_and_rules_between_its_groups() {
        let list = lines(&open(
            vec![user(1), Entry::Global(Global::Everyone), role(3)],
            "",
        ));
        let shape: Vec<&str> = list
            .iter()
            .map(|line| match line {
                Line::Heading(_) => "title",
                Line::Divider => "rule",
                Line::Row(_) => "row",
            })
            .collect();
        assert_eq!(shape, ["title", "row", "rule", "row", "rule", "row"]);
        assert!(matches!(&list[0], Line::Heading(text) if text == "Members"));
    }

    #[test]
    fn without_members_the_title_is_options_or_roles() {
        let list = lines(&open(vec![Entry::Global(Global::Here), role(3)], "h"));
        assert!(matches!(&list[0], Line::Heading(text) if text == "Options matching @h"));
        let list = lines(&open(vec![role(3)], "mo"));
        assert!(matches!(&list[0], Line::Heading(text) if text == "Roles matching @mo"));
        let list = lines(&open(vec![role(3)], ""));
        assert!(matches!(&list[0], Line::Heading(text) if text == "Roles"));
    }

    #[test]
    fn a_query_is_named_in_the_title() {
        let list = lines(&open(vec![user(1)], "ab"));
        assert!(matches!(&list[0], Line::Heading(text) if text == "Members matching @ab"));
    }

    #[test]
    fn rows_put_their_official_markup_into_the_text() {
        assert_eq!(user(7).markup(), "<@7>");
        assert_eq!(
            Entry::Role {
                id: 9,
                name: String::new(),
                color: 0
            }
            .markup(),
            "<@&9>"
        );
        assert_eq!(Entry::Global(Global::Here).markup(), "@here");
        let channel = Entry::Channel {
            hit: ChannelHit {
                id: 5,
                name: "x".to_owned(),
                kind: HitKind::Text,
                parent: None,
                score: 1.,
            },
            secondary: String::new(),
        };
        assert_eq!(channel.markup(), "<#5>");
    }

    #[test]
    fn legacy_chat_input_modal_717020_strings() {
        assert_eq!(dc_intl::t("G9HG5O"), "You're using the legacy chat input");
        assert_eq!(dc_intl::t("VdzwlA"), "Turn It Off");
        assert!(dc_intl::has_key("ZtUieE"));
        assert!(dc_intl::has_key("8a0P0y"));
    }
}
