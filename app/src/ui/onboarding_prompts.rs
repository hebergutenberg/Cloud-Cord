//! A member's onboarding prompts and answers: the prompt shape of module 539916 (`Uh`/`I`), the store of module
//! 591552 (`GuildOnboardingPromptsStore`), the answer actions of module 669953 (`selectOption`, the debounced
//! `updateOnboardingResponses`, `updateRolesLocal`), the channel and role changes of `nl` in module 624186, and the
//! option button of module 164048 (CSS `455168`) shared by the Channels & Roles page and the onboarding flow.
use super::{Root, color, icon, motion};
use dc_state::{Channel, ChannelKind, Guild, Id, permissions};
use gpui::{
    AnyElement, Context, FontWeight, Hsla, IntoElement, SharedString, div, img, prelude::*, px,
};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::Duration;

/// `GET /guilds/{id}/onboarding`, the key the channel browser and the onboarding flow share.
pub(super) const FETCH_PREFIX: &str = "channel-browser:onboarding:";
/// `PUT /guilds/{id}/onboarding-responses` (669953 `L` outside onboarding).
pub(super) const SAVE_KEY: &str = "onboarding-responses-put:";
/// `ChannelFlags.OPT_IN_ENABLED` (355097 `vv`).
const OPT_IN_ENABLED: u64 = 4096;
/// `shouldFetchPrompts`: an hour (927813 `Millis.HOUR`).
const REFETCH_MS: i64 = 3_600_000;
/// `updateOnboardingResponses: debounce(L, 1e3)`.
const SAVE_DEBOUNCE: Duration = Duration::from_millis(1000);
/// `.emoji` draws at `--custom-emoji-size-emoji` (1.375em) on the button's inherited 16px.
const EMOJI_SIZE: f32 = 22.;

/// `ME.MULTIPLE_CHOICE` of module 539916 (`DROPDOWN` is 1).
const MULTIPLE_CHOICE: u64 = 0;
/// `ME.DROPDOWN`: the question shows the combobox instead of the option buttons.
pub(super) const DROPDOWN: u64 = 1;

/// What a dropdown question does with one answer: the option, and whether it is now selected.
pub(super) type OnSelect = Rc<dyn Fn(&mut Root, Id, bool, &mut Context<Root>)>;

/// An option's emoji: `emoji` (`{id, name, animated}`) as module 539916 `I` reads it, or the flat
/// `emoji_id`/`emoji_name`/`emoji_animated` fields that module 539916 `SA` also writes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct OptionEmoji {
    pub id: Option<Id>,
    pub name: Option<String>,
    pub animated: bool,
}

fn parse_id(value: &Value) -> Option<Id> {
    value
        .as_str()
        .and_then(|raw| raw.parse::<Id>().ok())
        .or_else(|| value.as_u64())
}

fn ids(value: &Value) -> Vec<Id> {
    value
        .as_array()
        .map(|list| list.iter().filter_map(parse_id).collect())
        .unwrap_or_default()
}

fn seen(value: &Value) -> HashMap<Id, i64> {
    value
        .as_object()
        .map(|map| {
            map.iter()
                .filter_map(|(id, at)| Some((id.parse().ok()?, at.as_i64().unwrap_or(0))))
                .collect()
        })
        .unwrap_or_default()
}

impl OptionEmoji {
    /// `null != e && (null != e.id || null != e.name)` (839447 `u`); `None` for an option without one.
    pub(super) fn parse(option: &Value) -> Option<Self> {
        let text = |value: &Value| value.as_str().filter(|s| !s.is_empty()).map(str::to_owned);
        let object = &option["emoji"];
        let emoji = if object.is_object() {
            Self {
                id: parse_id(&object["id"]),
                name: text(&object["name"]),
                animated: object["animated"].as_bool().unwrap_or(false),
            }
        } else {
            Self {
                id: parse_id(&option["emoji_id"]),
                name: text(&option["emoji_name"]),
                animated: option["emoji_animated"].as_bool().unwrap_or(false),
            }
        };
        (emoji.id.is_some() || emoji.name.is_some()).then_some(emoji)
    }
}

/// What module 565645 draws for an option's emoji.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum EmojiPicture {
    /// A picture by cache key and address; `still` is the key of the still copy shown until a moving one is in.
    Image {
        key: String,
        url: String,
        still: Option<String>,
    },
    /// No picture for the name (`emoji-text`): the name itself.
    Text(String),
}

/// `getEmojiURL` for a custom emoji (`animated` when it moves and may play), or the unicode emoji's asset, on the keys
/// and addresses every other emoji in this client uses so the pictures are shared. `known_animated` is
/// `EmojiStore.getCustomEmojiById(id)?.animated` (164048 `D`); `play` is the AnimateEmoji setting with the window
/// focused, or the pointer over the emoji (565645 `O`).
pub(super) fn emoji_picture(
    emoji: &OptionEmoji,
    known_animated: bool,
    play: bool,
) -> Option<EmojiPicture> {
    if let Some(id) = emoji.id {
        let animated = emoji.animated || known_animated;
        return Some(if animated && play {
            EmojiPicture::Image {
                key: format!("custom-animated:{id}"),
                url: format!("https://cdn.discordapp.com/emojis/{id}.webp?size=96&animated=true"),
                still: Some(format!("custom:{id}")),
            }
        } else {
            EmojiPicture::Image {
                key: format!("custom:{id}"),
                url: format!(
                    "https://cdn.discordapp.com/emojis/{id}.webp?size=96&quality=lossless"
                ),
                still: None,
            }
        });
    }
    let name = emoji.name.as_ref()?;
    Some(match dc_tokens::emoji_file(name) {
        Some(file) => EmojiPicture::Image {
            key: format!("emoji:{name}"),
            url: format!("{}/assets/{file}", dc_proto::pin::WEBAPP_ORIGIN),
            still: None,
        },
        None => EmojiPicture::Text(name.clone()),
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct PromptOption {
    pub id: Id,
    pub title: String,
    pub description: String,
    pub emoji: Option<OptionEmoji>,
    pub role_ids: Vec<Id>,
    pub channel_ids: Vec<Id>,
    /// 591552 `p`: no `onboarding_responses_seen` entry.
    pub is_unseen: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Prompt {
    pub id: Id,
    pub title: String,
    pub options: Vec<PromptOption>,
    pub single_select: bool,
    pub required: bool,
    pub in_onboarding: bool,
    pub kind: u64,
    /// No `onboarding_prompts_seen` entry.
    pub is_new: bool,
    pub has_new_answers: bool,
}

/// One server's entry of 591552.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct GuildPrompts {
    pub enabled: bool,
    pub prompts: Vec<Prompt>,
    pub default_channel_ids: Vec<Id>,
    pub responses: Vec<Id>,
    pub prompts_seen: HashMap<Id, i64>,
    pub responses_seen: HashMap<Id, i64>,
    pub connections: Value,
}

/// 539916 `I` over the wire prompts, with 591552 `p`'s seen marks.
fn parse_prompts(
    raw: &Value,
    prompts_seen: &HashMap<Id, i64>,
    responses_seen: &HashMap<Id, i64>,
) -> Vec<Prompt> {
    raw.as_array()
        .into_iter()
        .flatten()
        .filter_map(|prompt| {
            let id = parse_id(&prompt["id"])?;
            let options: Vec<PromptOption> = prompt["options"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|option| {
                    let id = parse_id(&option["id"])?;
                    Some(PromptOption {
                        id,
                        title: option["title"].as_str().unwrap_or_default().to_owned(),
                        description: option["description"]
                            .as_str()
                            .unwrap_or_default()
                            .to_owned(),
                        emoji: OptionEmoji::parse(option),
                        role_ids: ids(&option["role_ids"]),
                        channel_ids: ids(&option["channel_ids"]),
                        is_unseen: !responses_seen.contains_key(&id),
                    })
                })
                .collect();
            Some(Prompt {
                id,
                title: prompt["title"].as_str().unwrap_or_default().to_owned(),
                has_new_answers: options.iter().any(|option| option.is_unseen),
                options,
                single_select: prompt["single_select"].as_bool().unwrap_or(false),
                required: prompt["required"].as_bool().unwrap_or(false),
                in_onboarding: prompt["in_onboarding"].as_bool().unwrap_or(true),
                kind: prompt["type"].as_u64().unwrap_or(MULTIPLE_CHOICE),
                is_new: !prompts_seen.contains_key(&id),
            })
        })
        .collect()
}

/// 591552 `p` again: the seen marks re-applied after a save.
fn mark_seen(
    prompts: &mut [Prompt],
    prompts_seen: &HashMap<Id, i64>,
    responses_seen: &HashMap<Id, i64>,
) {
    for prompt in prompts {
        for option in &mut prompt.options {
            option.is_unseen = !responses_seen.contains_key(&option.id);
        }
        prompt.has_new_answers = prompt.options.iter().any(|option| option.is_unseen);
        prompt.is_new = !prompts_seen.contains_key(&prompt.id);
    }
}

impl GuildPrompts {
    /// `GUILD_ONBOARDING_PROMPTS_FETCH_SUCCESS` with 539916 `Uh` over the `GET /guilds/{id}/onboarding` body.
    pub(super) fn from_wire(body: &Value) -> Self {
        let prompts_seen = seen(&body["onboarding_prompts_seen"]);
        let responses_seen = seen(&body["onboarding_responses_seen"]);
        Self {
            enabled: body["enabled"].as_bool().unwrap_or(false),
            prompts: parse_prompts(&body["prompts"], &prompts_seen, &responses_seen),
            default_channel_ids: ids(&body["default_channel_ids"]),
            responses: ids(&body["responses"]),
            prompts_seen,
            responses_seen,
            connections: body["connections"].clone(),
        }
    }

    /// `getEnabledOnboardingPrompts`.
    pub(super) fn enabled_prompts(&self) -> &[Prompt] {
        if self.enabled { &self.prompts } else { &[] }
    }

    pub(super) fn prompt(&self, id: Id) -> Option<&Prompt> {
        self.prompts.iter().find(|prompt| prompt.id == id)
    }

    /// `getOnboardingResponsesForPrompt`: the prompt's options that are answered, in option order.
    pub(super) fn responses_for_prompt(&self, prompt: Id) -> Vec<Id> {
        self.prompt(prompt)
            .map(|prompt| {
                prompt
                    .options
                    .iter()
                    .map(|option| option.id)
                    .filter(|id| self.responses.contains(id))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// 669953 `L`'s body: the answered options prompt by prompt (`getOnboardingPromptsForOnboarding` while
    /// onboarding, every prompt otherwise), and every prompt and option of them stamped seen at `now`.
    pub(super) fn responses_body(&self, onboarding: bool, now: i64) -> Value {
        let prompts: Vec<&Prompt> = self
            .prompts
            .iter()
            .filter(|prompt| !onboarding || prompt.in_onboarding)
            .collect();
        let answered: Vec<String> = prompts
            .iter()
            .flat_map(|prompt| prompt.options.iter())
            .filter(|option| self.responses.contains(&option.id))
            .map(|option| option.id.to_string())
            .collect();
        let mut prompts_seen = serde_json::Map::new();
        let mut options_seen = serde_json::Map::new();
        for prompt in &prompts {
            prompts_seen.insert(prompt.id.to_string(), json!(now));
            for option in &prompt.options {
                options_seen.insert(option.id.to_string(), json!(now));
            }
        }
        json!({
            "onboarding_responses": answered,
            "onboarding_prompts_seen": prompts_seen,
            "onboarding_responses_seen": options_seen,
        })
    }
}

/// The store of module 591552 with the debounce of 669953.
#[derive(Default)]
pub(super) struct Store {
    pub guilds: HashMap<Id, GuildPrompts>,
    /// `f`: answers changed here that the server has not confirmed, in the order they changed.
    pending: HashMap<Id, Vec<(Id, bool)>>,
    fetched_at: HashMap<Id, i64>,
    loading: HashSet<Id>,
    /// The debounced save: its generation and the server of the last call (lodash keeps the last arguments).
    save_generation: u64,
    save_guild: Option<Id>,
    /// The server whose Channels & Roles Customize tab was drawn last, for its mount and unmount effects.
    pub mounted: Option<Id>,
    /// `MemberVerificationFormStore` (60175) as the onboarding flow reads it: each server's join form
    /// (`version`, `form_fields`), an empty one after a failed fetch.
    pub verification_forms: HashMap<Id, Value>,
    /// `getInviteKeyForGuildId` of `InviteStore` (299091): the key of the invite last resolved or accepted for each
    /// server.
    pub invite_keys: HashMap<Id, String>,
}

impl Store {
    /// `shouldFetchPrompts`: not while a fetch runs, and when never fetched or fetched over an hour ago.
    pub(super) fn should_fetch(&self, guild: Id, now: i64) -> bool {
        !self.loading.contains(&guild)
            && self
                .fetched_at
                .get(&guild)
                .is_none_or(|at| now - at > REFETCH_MS)
    }

    /// `isLoading` of 591552 for one server.
    pub(super) fn is_loading(&self, guild: Id) -> bool {
        self.loading.contains(&guild)
    }

    pub(super) fn fetch_started(&mut self, guild: Id) {
        self.loading.insert(guild);
    }

    pub(super) fn fetch_failed(&mut self, guild: Id) {
        self.loading.remove(&guild);
    }

    /// `GUILD_ONBOARDING_PROMPTS_FETCH_SUCCESS`, then `T` over the answers.
    pub(super) fn fetched(&mut self, guild: Id, body: &Value, now: i64) {
        self.loading.remove(&guild);
        self.guilds.insert(guild, GuildPrompts::from_wire(body));
        self.fetched_at.insert(guild, now);
        let responses = self.guilds[&guild].responses.clone();
        self.reconcile(guild, &responses);
    }

    /// `T` of 591552: keeps the answers changed here the server does not show yet.
    fn reconcile(&mut self, guild: Id, server: &[Id]) {
        let Some(pending) = self.pending.get(&guild) else {
            return;
        };
        let kept: Vec<(Id, bool)> = pending
            .iter()
            .copied()
            .filter(|&(id, selected)| server.contains(&id) != selected)
            .collect();
        let mut responses: Vec<Id> = server
            .iter()
            .copied()
            .filter(|id| {
                kept.iter()
                    .all(|&(pending, selected)| pending != *id || selected)
            })
            .collect();
        for &(id, selected) in &kept {
            if selected && !server.contains(&id) {
                responses.push(id);
            }
        }
        self.pending.insert(guild, kept);
        if let Some(entry) = self.guilds.get_mut(&guild) {
            entry.responses = responses;
        }
    }

    /// `selectOption` and `GUILD_ONBOARDING_SELECT_OPTION`: a single-select prompt drops its other answers (even when
    /// this one is being deselected).
    pub(super) fn select_option(
        &mut self,
        guild: Id,
        prompt: Id,
        option: Id,
        selected: bool,
    ) -> bool {
        let Some(entry) = self.guilds.get_mut(&guild) else {
            return false;
        };
        let Some(found) = entry.prompt(prompt) else {
            return false;
        };
        let removed: Vec<Id> = if found.single_select {
            found
                .options
                .iter()
                .map(|other| other.id)
                .filter(|other| *other != option)
                .collect()
        } else {
            Vec::new()
        };
        entry.responses.retain(|id| !removed.contains(id));
        if selected {
            if !entry.responses.contains(&option) {
                entry.responses.push(option);
            }
        } else {
            entry.responses.retain(|id| *id != option);
        }
        let pending = self.pending.entry(guild).or_default();
        let mut mark = |id: Id, on: bool| match pending.iter_mut().find(|(known, _)| *known == id) {
            Some(slot) => slot.1 = on,
            None => pending.push((id, on)),
        };
        mark(option, selected);
        for id in removed {
            mark(id, false);
        }
        true
    }

    /// `GUILD_ONBOARDING_UPDATE_RESPONSES_SUCCESS`.
    pub(super) fn saved(&mut self, guild: Id, body: &Value) {
        let options = ids(&body["onboarding_responses"]);
        self.reconcile(guild, &options);
        let prompts_seen = seen(&body["onboarding_prompts_seen"]);
        let responses_seen = seen(&body["onboarding_responses_seen"]);
        if let Some(entry) = self.guilds.get_mut(&guild) {
            mark_seen(&mut entry.prompts, &prompts_seen, &responses_seen);
            entry.prompts_seen = prompts_seen;
            entry.responses_seen = responses_seen;
        }
    }

    pub(super) fn has_pending(&self, guild: Id) -> bool {
        self.pending
            .get(&guild)
            .is_some_and(|pending| !pending.is_empty())
    }
}

/// The roles an answer adds and removes (the first helper of `nl` in 624186). `responses` are the server's answers
/// before this one.
pub(super) fn role_changes(
    prompt: &Prompt,
    option: &PromptOption,
    selected: bool,
    responses: &[Id],
) -> (Vec<Id>, Vec<Id>) {
    changes(prompt, option, selected, responses, |option| {
        &option.role_ids
    })
}

/// The channels an answer adds and removes (the second helper of `nl`); while the member still follows every channel
/// (234053 `cE`), the server's default channels join the added ones.
pub(super) fn channel_changes(
    prompt: &Prompt,
    option: &PromptOption,
    selected: bool,
    responses: &[Id],
    legacy_defaults: Option<&[Id]>,
) -> (Vec<Id>, Vec<Id>) {
    let (mut added, removed) = changes(prompt, option, selected, responses, |option| {
        &option.channel_ids
    });
    if let Some(defaults) = legacy_defaults {
        added.extend_from_slice(defaults);
    }
    (added, removed)
}

/// lodash `difference`: `left` without anything in `right`, order kept.
fn difference(left: &[Id], right: &[Id]) -> Vec<Id> {
    left.iter()
        .copied()
        .filter(|id| !right.contains(id))
        .collect()
}

fn changes(
    prompt: &Prompt,
    option: &PromptOption,
    selected: bool,
    responses: &[Id],
    of: impl Fn(&PromptOption) -> &Vec<Id>,
) -> (Vec<Id>, Vec<Id>) {
    if prompt.single_select && selected {
        let previous = prompt
            .options
            .iter()
            .find(|other| responses.contains(&other.id));
        let before: &[Id] = previous.map_or(&[], |other| of(other).as_slice());
        (
            difference(of(option), before),
            difference(before, of(option)),
        )
    } else if selected {
        (of(option).clone(), Vec::new())
    } else {
        let answered: Vec<&PromptOption> = prompt
            .options
            .iter()
            .filter(|other| responses.contains(&other.id))
            .collect();
        let all: Vec<Id> = answered
            .iter()
            .flat_map(|other| of(other).iter().copied())
            .collect();
        let others: Vec<Id> = answered
            .iter()
            .filter(|other| other.id != option.id)
            .flat_map(|other| of(other).iter().copied())
            .collect();
        (Vec::new(), difference(&all, &others))
    }
}

/// `updateRolesLocal`: lodash `difference(union(roles, added), removed)`.
pub(super) fn roles_after(roles: &[Id], added: &[Id], removed: &[Id]) -> Vec<Id> {
    let mut union: Vec<Id> = Vec::new();
    for id in roles.iter().chain(added) {
        if !union.contains(id) {
            union.push(*id);
        }
    }
    difference(&union, removed)
}

/// `lA(flags, OPT_IN_ENABLED, on)`: only the opt-in bit changes.
pub(super) fn opt_in_flags(flags: u64, on: bool) -> u64 {
    if on {
        flags | OPT_IN_ENABLED
    } else {
        flags & !OPT_IN_ENABLED
    }
}

/// `nf`'s `onSelect`: deselecting the only answer of a required prompt is refused (and flags the asterisk).
pub(super) fn deselect_refused(prompt: &Prompt, answered: &[Id], selected: bool) -> bool {
    !selected && answered.len() == 1 && prompt.required
}

/// The sections of `nj` in 624186: the new prompts, the prompts with new answers, how many new answers those hold,
/// and the rest (those outside onboarding first).
pub(super) struct Sections<'a> {
    pub new_prompts: Vec<&'a Prompt>,
    pub new_answers: Vec<&'a Prompt>,
    pub new_answers_count: usize,
    pub rest: Vec<&'a Prompt>,
}

pub(super) fn sections(prompts: &[Prompt]) -> Sections<'_> {
    let mut out = Sections {
        new_prompts: Vec::new(),
        new_answers: Vec::new(),
        new_answers_count: 0,
        rest: Vec::new(),
    };
    let mut onboarding = Vec::new();
    for prompt in prompts {
        if prompt.is_new {
            out.new_prompts.push(prompt);
        } else if prompt.has_new_answers {
            out.new_answers_count += prompt
                .options
                .iter()
                .filter(|option| option.is_unseen)
                .count();
            out.new_answers.push(prompt);
        } else if prompt.in_onboarding {
            onboarding.push(prompt);
        } else {
            out.rest.push(prompt);
        }
    }
    out.rest.extend(onboarding);
    out
}

/// 961973 `a` / `vV`: the roles or channels of some options, once each in option order.
pub(super) fn union_of(
    options: &[&PromptOption],
    of: impl Fn(&PromptOption) -> &Vec<Id>,
) -> Vec<Id> {
    let mut out: Vec<Id> = Vec::new();
    for option in options {
        for id in of(option) {
            if !out.contains(id) {
                out.push(*id);
            }
        }
    }
    out
}

/// 47167 `m1` with the prefix asked for: `#name` for text-like channels, the bare name otherwise.
pub(super) fn channel_label(channel: &Channel) -> String {
    match channel.kind {
        ChannelKind::Text | ChannelKind::Other(5 | 15 | 16 | dc_state::GUILD_APP_CHANNEL_TYPE) => {
            format!("#{}", channel.name)
        }
        _ => channel.name.clone(),
    }
}

/// Private-use stand-ins for `role1`, `role2`, `channel1` and `channel2` while a help line is formatted, so the
/// names land in their own runs whatever text they hold.
const ROLE1: char = '\u{F8F0}';
const ROLE2: char = '\u{F8F1}';
const CHANNEL1: char = '\u{F8F2}';
const CHANNEL2: char = '\u{F8F3}';

fn stand_in(mark: char) -> dc_intl::Arg<'static> {
    dc_intl::Arg::Str(mark.to_string().into())
}

/// The `itemHook` runs of a help line. The names are formatted as stand-ins and put back here, so a name that holds
/// text of the sentence still lands in a run of its own.
fn mark_items(
    runs: &[(String, Option<Box<str>>)],
    roles: &[String],
    channels: &[String],
) -> Vec<(String, bool)> {
    let name = |list: &[String], at: usize| list.get(at).cloned().unwrap_or_default();
    let mut out: Vec<(String, bool)> = Vec::new();
    let mut plain = String::new();
    for c in runs.iter().flat_map(|(text, _)| text.chars()) {
        let item = match c {
            ROLE1 => name(roles, 0),
            ROLE2 => name(roles, 1),
            CHANNEL1 => name(channels, 0),
            CHANNEL2 => name(channels, 1),
            _ => {
                plain.push(c);
                continue;
            }
        };
        if !plain.is_empty() {
            out.push((std::mem::take(&mut plain), false));
        }
        out.push((item, true));
    }
    if !plain.is_empty() {
        out.push((plain, false));
    }
    out
}

/// `W` of module 218785 (the Channels & Roles help line) as runs, each `true` when it is a named item (`itemHook`).
pub(super) fn help_runs(
    prompt: &Prompt,
    roles: &[String],
    channels: &[String],
) -> Vec<(String, bool)> {
    let count = |n: usize| dc_intl::Arg::Num(n as f64);
    let extra = |n: usize| dc_intl::Arg::Num(n.saturating_sub(2) as f64);
    let runs = if channels.is_empty() && !roles.is_empty() {
        dc_intl::format_runs(
            "vdtNYa",
            &[
                ("count", count(roles.len())),
                ("extraCount", extra(roles.len())),
                ("role1", stand_in(ROLE1)),
                ("role2", stand_in(ROLE2)),
            ],
        )
    } else if !channels.is_empty() && roles.is_empty() {
        dc_intl::format_runs(
            "ZKywGU",
            &[
                ("count", count(channels.len())),
                ("extraCount", extra(channels.len())),
                ("channel1", stand_in(CHANNEL1)),
                ("channel2", stand_in(CHANNEL2)),
            ],
        )
    } else if !channels.is_empty() {
        dc_intl::format_runs(
            "WewRHM",
            &[
                ("channelCount", count(channels.len())),
                ("extraChannelCount", extra(channels.len())),
                ("channel1", stand_in(CHANNEL1)),
                ("channel2", stand_in(CHANNEL2)),
                ("roleCount", count(roles.len())),
                ("extraRoleCount", extra(roles.len())),
                ("role1", stand_in(ROLE1)),
                ("role2", stand_in(ROLE2)),
            ],
        )
    } else if prompt.single_select {
        Vec::new()
    } else {
        vec![(dc_intl::t("JshhEl").to_owned(), None)]
    };
    mark_items(&runs, roles, channels)
}

/// `A` of module 218785 (the onboarding flow's help line, `helpText` then `helpTextAdditional`) as runs.
pub(super) fn flow_help_runs(
    prompt: &Prompt,
    roles: &[String],
    channels: &[String],
) -> Vec<(String, bool)> {
    let count = |n: usize| dc_intl::Arg::Num(n as f64);
    let extra = |n: usize| dc_intl::Arg::Num(n.saturating_sub(2) as f64);
    let role_runs = |key: &str| {
        dc_intl::format_runs(
            key,
            &[
                ("count", count(roles.len())),
                ("extraCount", extra(roles.len())),
                ("role1", stand_in(ROLE1)),
                ("role2", stand_in(ROLE2)),
            ],
        )
    };
    let runs = if channels.is_empty() && !roles.is_empty() {
        role_runs("Kj5GIT")
    } else if !channels.is_empty() {
        let mut runs = dc_intl::format_runs(
            "Rj841R",
            &[
                ("count", count(channels.len())),
                ("extraCount", extra(channels.len())),
                ("channel1", stand_in(CHANNEL1)),
                ("channel2", stand_in(CHANNEL2)),
            ],
        );
        if !roles.is_empty() {
            runs.push((" ".to_owned(), None));
            runs.extend(role_runs("cJZxWf"));
        }
        runs
    } else if prompt.single_select {
        Vec::new()
    } else {
        vec![(dc_intl::t("JshhEl").to_owned(), None)]
    };
    mark_items(&runs, roles, channels)
}

/// The option button's look (`optionButtonWrapper_87WSWY` and its states).
struct ChipColors {
    background: &'static str,
    border: &'static str,
}

fn chip_colors(selected: bool) -> ChipColors {
    if selected {
        ChipColors {
            background: "--opacity-blurple-8",
            border: "--background-brand",
        }
    } else {
        ChipColors {
            background: "--background-mod-muted",
            border: "--border-subtle",
        }
    }
}

impl Root {
    /// The emoji of an option (module 565645 at its default size): the custom emoji's picture (moving when it moves,
    /// the AnimateEmoji setting is on and the window has focus, or while the pointer is over it), the unicode emoji's
    /// picture, or its name when there is no picture.
    pub(super) fn onboarding_option_emoji(
        &self,
        option: Id,
        emoji: &OptionEmoji,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        self.onboarding_option_emoji_spaced(option, emoji, 12., cx)
    }

    /// [`Self::onboarding_option_emoji`] with `gap` after it (none in the combobox's leading box).
    pub(super) fn onboarding_option_emoji_spaced(
        &self,
        option: Id,
        emoji: &OptionEmoji,
        gap: f32,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let known_animated = emoji.id.is_some_and(|id| {
            self.stores
                .guilds
                .iter()
                .flat_map(|guild| guild.emojis.iter())
                .any(|known| known.id == id && known.animated)
        });
        let hover_key = format!("onboarding-emoji:{option}");
        let hovered = self.avatar_hovered(&hover_key);
        let focused = motion::effective_focus(
            motion::window_active(),
            motion::window_visible(),
            super::plugin_hooks::always_animate_enabled()
                && !super::voice_video::is_fake_unfocused(),
        );
        let play = focused && (self.pref_on("animate_emojis", true) || hovered);
        let picture = emoji_picture(emoji, known_animated, play)?;
        let boxed = div()
            .id(SharedString::from(hover_key.clone()))
            .flex_none()
            .self_center()
            .mr(px(gap))
            .size(px(EMOJI_SIZE))
            .when(emoji.animated || known_animated, |this| {
                this.on_hover(self.avatar_hover(hover_key.clone(), cx))
            });
        Some(match picture {
            EmojiPicture::Text(name) => boxed
                .text_size(px(16.))
                .line_height(px(EMOJI_SIZE))
                .child(name)
                .into_any_element(),
            EmojiPicture::Image { key, url, still } => {
                let image = self.images.get(&key).cloned();
                if image.is_none() {
                    self.images.want(key.clone(), url);
                }
                let image =
                    image.or_else(|| still.and_then(|still| self.images.get(&still).cloned()));
                let pixels = (EMOJI_SIZE * self.ui_scale.get().max(1.)).round().max(1.) as u32;
                boxed
                    .children(image.map(|image| {
                        if play && super::gif_tiles::animated(image.bytes()) {
                            self.media_tile_weak(
                                &format!("onboarding-option-{option}-{key}"),
                                image,
                                super::gif_tiles::TileLook {
                                    pixels: (pixels, pixels),
                                    radius: 0.,
                                    cover: false,
                                    post: None,
                                    wanted: true,
                                },
                            )
                        } else {
                            img(image).size(px(EMOJI_SIZE)).into_any_element()
                        }
                    }))
                    .into_any_element()
            }
        })
    }

    /// A DROPDOWN question (module 839447 over the design-system combobox): each option by its title, its emoji
    /// before it (`renderOptionPrefix`), and, for an option with an emoji, the suffix (`suffix_WpMpCz`) with the NEW
    /// badge of an unseen option when `can_be_new`. The member count of the suffix (`memberCount_WpMpCz`) stays at
    /// opacity 0 in this list (only `[data-searchable-select-option]` rows show it), so it is not drawn. A change
    /// asks `on_select` for each answer that changes, as `el` of 215764 and `np` of 624186 do.
    pub(super) fn onboarding_question_dropdown(
        &self,
        key: String,
        prompt: &Prompt,
        answered: &[Id],
        can_be_new: bool,
        on_select: OnSelect,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let options = prompt
            .options
            .iter()
            .map(|option| {
                let has_emoji = option
                    .emoji
                    .as_ref()
                    .is_some_and(|emoji| emoji.id.is_some() || emoji.name.is_some());
                let leading = option
                    .emoji
                    .as_ref()
                    .filter(|_| has_emoji)
                    .and_then(|emoji| self.onboarding_option_emoji_spaced(option.id, emoji, 0., cx));
                let trailing = (has_emoji && can_be_new && option.is_unseen).then(|| {
                    div()
                        .flex()
                        .gap(px(4.))
                        .child(div().self_start().flex().child(super::settings::new_badge()))
                        .into_any_element()
                });
                super::ds::combobox::ComboOption {
                    id: option.id,
                    label: option.title.clone(),
                    leading,
                    trailing,
                }
            })
            .collect();
        let selected: Vec<Id> = prompt
            .options
            .iter()
            .map(|option| option.id)
            .filter(|id| answered.contains(id))
            .collect();
        let before = selected.clone();
        self.combobox(
            super::ds::combobox::Spec {
                key: key.into(),
                options,
                selected,
                required: false,
                single: false,
                placeholder: None,
                on_change: Rc::new(move |this, next, cx| {
                    for (option, on) in super::ds::combobox::changes(&before, &next) {
                        on_select(this, option, on, cx);
                    }
                }),
            },
            cx,
        )
    }

    /// `OnboardingOptionButton` (module 164048, CSS 455168) without its member count (`hideMemberCount`): the emoji,
    /// the title (`body-md/medium`) over the description (`body-xs/normal`), the check badge while selected and the
    /// NEW badge on an unseen option of a seen prompt. A click asks `on_select` for the opposite state.
    pub(super) fn onboarding_option_button(
        &self,
        option: &PromptOption,
        selected: bool,
        can_be_new: bool,
        on_select: impl Fn(&mut Self, bool, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let colors = chip_colors(selected);
        let unseen = can_be_new && !selected && option.is_unseen;
        // The unseen border settles on `--border-subtle` at half (dark) or a quarter (light) opacity.
        // GAP: the 300ms fade from `--brand-500` 500ms after the option shows is not played.
        let unseen_border: Option<Hsla> = unseen.then(|| {
            let mut border: Hsla = color("--border-subtle").into();
            border.a = if super::theme() == dc_tokens::Theme::Light {
                0.25
            } else {
                0.5
            };
            border
        });
        let id = option.id;
        div()
            .id(("onboarding-option", id))
            .relative()
            .flex()
            .items_center()
            .rounded(px(12.))
            .border_1()
            .bg(color(colors.background))
            .map(|this| match unseen_border {
                Some(border) => this.border_color(border),
                None => this.border_color(color(colors.border)),
            })
            .when(!selected, |this| {
                this.hover(|style| {
                    let style = style.bg(color("--background-mod-subtle"));
                    if unseen_border.is_some() {
                        style
                    } else {
                        style.border_color(color("--border-muted"))
                    }
                })
            })
            .active(move |style| {
                style.bg(color(if selected {
                    "--opacity-blurple-12"
                } else {
                    "--background-mod-normal"
                }))
            })
            .child(
                div()
                    .flex()
                    .flex_grow(1.)
                    .items_center()
                    .px(px(16.))
                    .py(px(12.))
                    .cursor_pointer()
                    .children(
                        option
                            .emoji
                            .as_ref()
                            .and_then(|emoji| self.onboarding_option_emoji(id, emoji, cx)),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(
                                div()
                                    .text_size(px(16.))
                                    .line_height(px(20.))
                                    .font_weight(FontWeight(500.))
                                    .text_color(color("--text-strong"))
                                    .child(option.title.clone()),
                            )
                            .when(!option.description.is_empty(), |text| {
                                text.child(
                                    div()
                                        .text_size(px(12.))
                                        .line_height(px(16.))
                                        .font_weight(FontWeight(400.))
                                        .text_color(color("--text-default"))
                                        .child(option.description.clone()),
                                )
                            }),
                    ),
            )
            // `checkIcon_87WSWY`: a 20px `--brand-500` circle 10px over the top and end corner.
            // GAP: its 150ms scale-in from 0.7 is not played; it shows at full size.
            .when(selected, |this| {
                this.child(
                    div()
                        .absolute()
                        .top(px(-10.))
                        .right(px(-10.))
                        .size(px(20.))
                        .rounded_full()
                        .bg(color("--brand-500"))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(icon("ob_check", 10., "--white")),
                )
            })
            .when(unseen, |this| {
                this.child(
                    div()
                        .absolute()
                        .top(px(-10.))
                        .right(px(-10.))
                        .flex()
                        .child(super::settings::new_badge()),
                )
            })
            .on_click(cx.listener(move |this, _, _, cx| on_select(this, !selected, cx)))
            .into_any_element()
    }

    /// `GUILD_ONBOARDING_PROMPTS_FETCH_SUCCESS` for an answer of `GET /guilds/{id}/onboarding`.
    pub(super) fn onboarding_prompts_fetched(&mut self, key: &str) {
        let Some(guild) = key
            .strip_prefix(FETCH_PREFIX)
            .and_then(|id| id.parse::<Id>().ok())
        else {
            return;
        };
        match self.fetched.get(key) {
            Some(body) if body.is_object() => {
                let body = body.clone();
                self.onboarding_prompts.fetched(
                    guild,
                    &body,
                    chrono::Utc::now().timestamp_millis(),
                );
            }
            _ => self.onboarding_prompts.fetch_failed(guild),
        }
    }

    /// `jx` of module 817818 when `shouldFetchPrompts` says so.
    pub(super) fn fetch_onboarding_prompts(&mut self, guild: Id) {
        let key = format!("{FETCH_PREFIX}{guild}");
        if self.fetch_failures.contains_key(&key) {
            // `GUILD_ONBOARDING_PROMPTS_FETCH_FAILURE`; asked again once the failure wait is over.
            if !self.retry_failed_fetch(&key) {
                return;
            }
            self.onboarding_prompts.fetch_failed(guild);
        }
        if !self
            .onboarding_prompts
            .should_fetch(guild, chrono::Utc::now().timestamp_millis())
        {
            return;
        }
        self.onboarding_prompts.fetch_started(guild);
        self.requested.insert(key.clone());
        let _ = self.requests.send(crate::net::Request::Fetch {
            key,
            route: format!("/guilds/{guild}/onboarding"),
        });
    }

    /// The debounced `updateOnboardingResponses` (`debounce(L, 1e3)`): the last call within a second wins.
    pub(super) fn schedule_onboarding_save(&mut self, guild: Id, cx: &mut Context<Self>) {
        self.onboarding_prompts.save_generation += 1;
        self.onboarding_prompts.save_guild = Some(guild);
        let generation = self.onboarding_prompts.save_generation;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_DEBOUNCE).await;
            let _ = this.update(cx, |this, _| {
                if this.onboarding_prompts.save_generation != generation {
                    return;
                }
                if let Some(guild) = this.onboarding_prompts.save_guild.take() {
                    this.send_onboarding_responses(guild);
                }
            });
        })
        .detach();
    }

    /// 669953 `L` outside onboarding: `PUT /guilds/{id}/onboarding-responses`.
    fn send_onboarding_responses(&mut self, guild: Id) {
        let Some(entry) = self.onboarding_prompts.guilds.get(&guild) else {
            return;
        };
        let body = entry.responses_body(false, chrono::Utc::now().timestamp_millis());
        let _ = self.requests.send(crate::net::Request::Rest {
            key: Some(format!("{SAVE_KEY}{guild}")),
            method: reqwest::Method::PUT,
            route: format!("/guilds/{guild}/onboarding-responses"),
            body: Some(body),
        });
    }

    /// The answer to a save: `GUILD_ONBOARDING_UPDATE_RESPONSES_SUCCESS` when it went through (a failure is only
    /// reported, as `captureException` does).
    pub(super) fn onboarding_responses_saved(
        &mut self,
        rest: &str,
        report: &Value,
        cx: &mut Context<Self>,
    ) {
        let Ok(guild) = rest.parse::<Id>() else {
            return;
        };
        if report["ok"] == true && report["body"].is_object() {
            self.onboarding_prompts.saved(guild, &report["body"]);
            cx.notify();
        } else {
            tracing::warn!(status = %report["status"], "onboarding responses were not saved");
        }
    }

    /// `handleSelectOption` of `nl` in 624186: the answer, the channels it opts into or out of
    /// (`USER_GUILD_SETTINGS_CHANNEL_UPDATE_BULK`, local), the roles it grants or takes (`updateRolesLocal`), then
    /// the debounced save.
    pub(super) fn select_onboarding_option(
        &mut self,
        guild: Id,
        prompt: Id,
        option: Id,
        selected: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(entry) = self.onboarding_prompts.guilds.get(&guild) else {
            return;
        };
        let Some(found) = entry.prompt(prompt).cloned() else {
            return;
        };
        let Some(chosen) = found
            .options
            .iter()
            .find(|known| known.id == option)
            .cloned()
        else {
            return;
        };
        let responses = entry.responses.clone();
        let legacy = self.stores.guild(guild).is_some_and(|known| {
            let settings = self
                .stores
                .guild_settings
                .guilds
                .get(&guild)
                .cloned()
                .unwrap_or_default();
            super::channel_browser::legacy_selection(known, &settings)
        });
        let defaults: Vec<Id> = self.stores.guild(guild).map_or_else(Vec::new, |known| {
            entry
                .default_channel_ids
                .iter()
                .copied()
                .filter(|id| known.channels.iter().any(|channel| channel.id == *id))
                .collect()
        });
        let (added_roles, removed_roles) = role_changes(&found, &chosen, selected, &responses);
        let (added_channels, removed_channels) = channel_changes(
            &found,
            &chosen,
            selected,
            &responses,
            legacy.then_some(&defaults[..]),
        );
        self.onboarding_prompts
            .select_option(guild, prompt, option, selected);
        let settings = self.stores.guild_settings.guilds.entry(guild).or_default();
        for (ids, on) in [(&added_channels, true), (&removed_channels, false)] {
            for id in ids {
                let entry =
                    settings
                        .channels
                        .entry(*id)
                        .or_insert(dc_state::guild_settings::Override {
                            message_notifications: dc_state::guild_settings::INHERIT,
                            ..Default::default()
                        });
                entry.flags = opt_in_flags(entry.flags, on);
            }
        }
        if let Some(known) = self
            .stores
            .guilds
            .iter_mut()
            .find(|known| known.id == guild)
        {
            if let Some(viewing) = known.viewing_roles.as_mut() {
                *viewing = roles_after(viewing, &added_roles, &removed_roles);
            } else if !added_roles.is_empty() || !removed_roles.is_empty() {
                known.my_roles = roles_after(&known.my_roles, &added_roles, &removed_roles);
            }
        }
        if self.onboarding_prompts.has_pending(guild) {
            self.schedule_onboarding_save(guild, cx);
        }
        cx.notify();
    }

    /// The names of the roles and the visible channels some answers of `prompt` give (`@role`, `m1` labels).
    fn picked_names(
        &self,
        guild: &Guild,
        prompt: &Prompt,
        picked: &[Id],
    ) -> (Vec<String>, Vec<String>) {
        let options: Vec<&PromptOption> = prompt
            .options
            .iter()
            .filter(|option| picked.contains(&option.id))
            .collect();
        let roles: Vec<String> = union_of(&options, |option| &option.role_ids)
            .into_iter()
            .filter_map(|id| guild.roles.get(&id).map(|name| format!("@{name}")))
            .collect();
        let channels: Vec<String> = union_of(&options, |option| &option.channel_ids)
            .into_iter()
            .filter_map(|id| guild.channels.iter().find(|channel| channel.id == id))
            .filter(|channel| self.can_in_channel(channel, permissions::VIEW_CHANNEL))
            .map(channel_label)
            .collect();
        (roles, channels)
    }

    /// The help line of a Channels & Roles prompt for the options picked on this visit.
    pub(super) fn onboarding_help_runs(
        &self,
        guild: &Guild,
        prompt: &Prompt,
        picked: &[Id],
    ) -> Vec<(String, bool)> {
        let (roles, channels) = self.picked_names(guild, prompt, picked);
        help_runs(prompt, &roles, &channels)
    }

    /// The help line of an onboarding flow question for its answers.
    pub(super) fn onboarding_flow_help_runs(
        &self,
        guild: &Guild,
        prompt: &Prompt,
        answered: &[Id],
    ) -> Vec<(String, bool)> {
        let (roles, channels) = self.picked_names(guild, prompt, answered);
        flow_help_runs(prompt, &roles, &channels)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wire() -> Value {
        json!({
            "enabled": true,
            "default_channel_ids": ["900"],
            "responses": ["11"],
            "onboarding_prompts_seen": { "1": 5 },
            "onboarding_responses_seen": { "11": 5, "12": 5 },
            "prompts": [
                {
                    "id": "1", "title": "Games", "single_select": false, "required": true, "in_onboarding": true,
                    "type": 0,
                    "options": [
                        { "id": "11", "title": "Borderlands 4", "description": "",
                          "emoji": { "id": "501", "name": "GhostCry", "animated": false },
                          "role_ids": ["70"], "channel_ids": ["800", "801"] },
                        { "id": "12", "title": "Avowed", "description": "Fantasy",
                          "emoji": { "id": null, "name": "\u{1F525}" },
                          "role_ids": ["71"], "channel_ids": ["801", "802"] },
                        { "id": "13", "title": "Hagrid", "emoji_id": "503", "emoji_name": "Hagrid",
                          "emoji_animated": true, "role_ids": [], "channel_ids": [] }
                    ]
                },
                {
                    "id": "2", "title": "Platform", "single_select": true, "required": false, "in_onboarding": false,
                    "type": 1,
                    "options": [
                        { "id": "21", "title": "PC", "role_ids": ["80"], "channel_ids": ["810"] },
                        { "id": "22", "title": "Console", "role_ids": ["81"], "channel_ids": ["811"] }
                    ]
                }
            ]
        })
    }

    #[test]
    fn option_emoji_reads_the_object_and_the_flat_fields() {
        let prompts = GuildPrompts::from_wire(&wire());
        let options = &prompts.prompts[0].options;
        assert_eq!(
            options[0].emoji,
            Some(OptionEmoji {
                id: Some(501),
                name: Some("GhostCry".into()),
                animated: false
            })
        );
        assert_eq!(
            options[1].emoji,
            Some(OptionEmoji {
                id: None,
                name: Some("\u{1F525}".into()),
                animated: false
            })
        );
        assert_eq!(
            options[2].emoji,
            Some(OptionEmoji {
                id: Some(503),
                name: Some("Hagrid".into()),
                animated: true
            })
        );
        assert_eq!(prompts.prompts[1].options[0].emoji, None);
        assert_eq!(
            OptionEmoji::parse(&json!({ "emoji": { "id": null, "name": null } })),
            None
        );
    }

    #[test]
    fn unicode_emoji_resolves_to_the_shared_asset() {
        let emoji = OptionEmoji {
            id: None,
            name: Some("\u{1F525}".into()),
            animated: false,
        };
        let Some(EmojiPicture::Image { key, url, still }) = emoji_picture(&emoji, false, true)
        else {
            panic!("a unicode emoji with an asset is a picture");
        };
        assert_eq!(key, "emoji:\u{1F525}");
        assert!(url.starts_with(dc_proto::pin::WEBAPP_ORIGIN) && url.contains("/assets/"));
        assert_eq!(still, None);
        let unknown = OptionEmoji {
            id: None,
            name: Some("not an emoji".into()),
            animated: false,
        };
        assert_eq!(
            emoji_picture(&unknown, false, true),
            Some(EmojiPicture::Text("not an emoji".into()))
        );
    }

    #[test]
    fn custom_static_emoji_uses_the_cdn_still() {
        let emoji = OptionEmoji {
            id: Some(501),
            name: Some("GhostCry".into()),
            animated: false,
        };
        for play in [false, true] {
            assert_eq!(
                emoji_picture(&emoji, false, play),
                Some(EmojiPicture::Image {
                    key: "custom:501".into(),
                    url: "https://cdn.discordapp.com/emojis/501.webp?size=96&quality=lossless"
                        .into(),
                    still: None,
                })
            );
        }
    }

    #[test]
    fn custom_animated_emoji_moves_only_when_it_may_play() {
        let moving = Some(EmojiPicture::Image {
            key: "custom-animated:503".into(),
            url: "https://cdn.discordapp.com/emojis/503.webp?size=96&animated=true".into(),
            still: Some("custom:503".into()),
        });
        let flagged = OptionEmoji {
            id: Some(503),
            name: Some("Hagrid".into()),
            animated: true,
        };
        assert_eq!(emoji_picture(&flagged, false, true), moving);
        // The setting off (or the window without focus) and no pointer over it: the still copy.
        assert_eq!(
            emoji_picture(&flagged, false, false),
            Some(EmojiPicture::Image {
                key: "custom:503".into(),
                url: "https://cdn.discordapp.com/emojis/503.webp?size=96&quality=lossless".into(),
                still: None,
            })
        );
        // Not flagged on the option, but the emoji store knows it moves (164048 `D`).
        let unflagged = OptionEmoji {
            animated: false,
            ..flagged
        };
        assert_eq!(emoji_picture(&unflagged, true, true), moving);
    }

    #[test]
    fn prompts_carry_seen_marks_types_and_every_prompt_kind() {
        let prompts = GuildPrompts::from_wire(&wire());
        assert_eq!(
            prompts.prompts.len(),
            2,
            "prompts outside onboarding are kept"
        );
        assert!(!prompts.prompts[0].is_new);
        assert!(prompts.prompts[0].has_new_answers);
        assert!(prompts.prompts[0].options[2].is_unseen);
        assert!(!prompts.prompts[0].options[0].is_unseen);
        assert!(prompts.prompts[1].is_new);
        assert_eq!(prompts.prompts[1].kind, 1, "DROPDOWN");
        assert!(!prompts.prompts[1].in_onboarding);
        let sections = sections(&prompts.prompts);
        assert_eq!(sections.new_prompts.len(), 1);
        assert_eq!(sections.new_answers.len(), 1);
        assert_eq!(sections.new_answers_count, 1);
        assert!(sections.rest.is_empty());
        let disabled = GuildPrompts {
            enabled: false,
            ..prompts
        };
        assert!(disabled.enabled_prompts().is_empty());
    }

    #[test]
    fn rest_lists_prompts_outside_onboarding_first() {
        let mut prompts = GuildPrompts::from_wire(&wire()).prompts;
        for prompt in &mut prompts {
            prompt.is_new = false;
            prompt.has_new_answers = false;
        }
        let order: Vec<Id> = sections(&prompts)
            .rest
            .iter()
            .map(|prompt| prompt.id)
            .collect();
        assert_eq!(order, vec![2, 1]);
    }

    #[test]
    fn single_select_drops_its_other_answers_and_multi_select_toggles() {
        let mut store = Store::default();
        store.fetched(7, &wire(), 0);
        assert!(store.select_option(7, 2, 21, true));
        assert!(store.select_option(7, 2, 22, true));
        assert_eq!(store.guilds[&7].responses_for_prompt(2), vec![22]);
        assert_eq!(store.pending[&7], vec![(21, false), (22, true)]);
        assert!(store.select_option(7, 1, 12, true));
        assert_eq!(store.guilds[&7].responses_for_prompt(1), vec![11, 12]);
        assert!(store.select_option(7, 1, 11, false));
        assert_eq!(store.guilds[&7].responses_for_prompt(1), vec![12]);
        assert!(
            !store.select_option(8, 1, 11, true),
            "an unknown server is left alone"
        );
    }

    #[test]
    fn the_only_answer_of_a_required_prompt_cannot_be_removed() {
        let prompts = GuildPrompts::from_wire(&wire());
        let required = &prompts.prompts[0];
        assert!(deselect_refused(required, &[11], false));
        assert!(!deselect_refused(required, &[11, 12], false));
        assert!(!deselect_refused(required, &[11], true));
        assert!(!deselect_refused(&prompts.prompts[1], &[21], false));
    }

    #[test]
    fn channel_and_role_changes_follow_nl() {
        let prompts = GuildPrompts::from_wire(&wire());
        let (games, platform) = (&prompts.prompts[0], &prompts.prompts[1]);
        // Multi-select: selecting adds its own, deselecting removes what no other answer still gives.
        assert_eq!(
            role_changes(games, &games.options[1], true, &[11]),
            (vec![71], vec![])
        );
        assert_eq!(
            channel_changes(games, &games.options[0], false, &[11, 12], None),
            (vec![], vec![800])
        );
        assert_eq!(
            role_changes(games, &games.options[0], false, &[11, 12]),
            (vec![], vec![70])
        );
        // Single-select: switching swaps the previous answer's channels for the new one's.
        assert_eq!(
            channel_changes(platform, &platform.options[1], true, &[21], None),
            (vec![811], vec![810])
        );
        assert_eq!(
            role_changes(platform, &platform.options[1], true, &[21]),
            (vec![81], vec![80])
        );
        // While every channel is still followed, the defaults are added too.
        assert_eq!(
            channel_changes(games, &games.options[1], true, &[11], Some(&[900])),
            (vec![801, 802, 900], vec![])
        );
        assert_eq!(roles_after(&[1, 70], &[71, 1], &[70]), vec![1, 71]);
        assert_eq!(opt_in_flags(2048 | 1, true), 2048 | 4096 | 1);
        assert_eq!(
            opt_in_flags(2048 | 4096, false),
            2048,
            "only the opt-in bit is cleared"
        );
    }

    #[test]
    fn the_request_body_lists_answers_by_prompt_and_stamps_everything_seen() {
        let mut store = Store::default();
        store.fetched(7, &wire(), 0);
        store.select_option(7, 2, 21, true);
        store.select_option(7, 1, 12, true);
        let body = store.guilds[&7].responses_body(false, 1_700_000_000_000);
        assert_eq!(body["onboarding_responses"], json!(["11", "12", "21"]));
        assert_eq!(
            body["onboarding_prompts_seen"],
            json!({ "1": 1_700_000_000_000_i64, "2": 1_700_000_000_000_i64 })
        );
        assert_eq!(
            body["onboarding_responses_seen"]
                .as_object()
                .map(|map| map.len()),
            Some(5)
        );
        // While onboarding, only the prompts in onboarding count.
        let onboarding = store.guilds[&7].responses_body(true, 1);
        assert_eq!(onboarding["onboarding_responses"], json!(["11", "12"]));
        assert_eq!(onboarding["onboarding_prompts_seen"], json!({ "1": 1 }));
    }

    #[test]
    fn a_dropdown_answers_through_the_combobox_as_215764_does() {
        use super::super::ds::combobox::{changes, picked, removed};
        let mut store = Store::default();
        store.fetched(7, &wire(), 0);
        let order: Vec<Id> = store.guilds[&7]
            .prompt(2)
            .map(|prompt| prompt.options.iter().map(|option| option.id).collect())
            .unwrap_or_default();
        let choose = |store: &mut Store, next: fn(&[Id], &[Id]) -> Option<Vec<Id>>| {
            let answered = store.guilds[&7].responses_for_prompt(2);
            let next = next(&order, &answered).unwrap_or_default();
            for (option, on) in changes(&answered, &next) {
                store.select_option(7, 2, option, on);
            }
        };
        choose(&mut store, |order, answered| picked(order, answered, 21, false));
        assert_eq!(store.guilds[&7].responses_for_prompt(2), vec![21]);
        // The combobox adds 22 next to 21; the single-select prompt keeps 22 alone.
        choose(&mut store, |order, answered| picked(order, answered, 22, false));
        assert_eq!(store.guilds[&7].responses_for_prompt(2), vec![22]);
        let body = store.guilds[&7].responses_body(false, 1);
        assert_eq!(body["onboarding_responses"], json!(["11", "22"]));
        // A tag's remove deselects it.
        choose(&mut store, |_, answered| removed(answered, 22, false));
        assert!(store.guilds[&7].responses_for_prompt(2).is_empty());
        let body = store.guilds[&7].responses_body(false, 1);
        assert_eq!(body["onboarding_responses"], json!(["11"]));
    }

    #[test]
    fn a_refetch_keeps_unconfirmed_answers_and_a_save_clears_them() {
        let mut store = Store::default();
        store.fetched(7, &wire(), 0);
        store.select_option(7, 1, 12, true);
        store.select_option(7, 1, 11, false);
        // The server still has the old answers: the local ones stay.
        store.fetched(7, &wire(), 10);
        assert_eq!(store.guilds[&7].responses, vec![12]);
        assert!(store.has_pending(7));
        store.saved(
            7,
            &json!({
                "onboarding_responses": ["12"],
                "onboarding_prompts_seen": { "1": 20, "2": 20 },
                "onboarding_responses_seen": { "11": 20, "12": 20, "13": 20, "21": 20, "22": 20 }
            }),
        );
        assert!(!store.has_pending(7));
        assert_eq!(store.guilds[&7].responses, vec![12]);
        assert!(
            store.guilds[&7]
                .prompts
                .iter()
                .all(|prompt| !prompt.is_new && !prompt.has_new_answers)
        );
    }

    #[test]
    fn prompts_are_fetched_again_after_an_hour_and_not_twice_at_once() {
        let mut store = Store::default();
        assert!(store.should_fetch(7, 0));
        store.fetch_started(7);
        assert!(!store.should_fetch(7, 0));
        store.fetched(7, &wire(), 1_000);
        assert!(!store.should_fetch(7, 1_000 + REFETCH_MS));
        assert!(store.should_fetch(7, 1_001 + REFETCH_MS));
    }

    #[test]
    fn help_text_names_what_the_picked_answers_gave() {
        let prompts = GuildPrompts::from_wire(&wire());
        let (games, platform) = (&prompts.prompts[0], &prompts.prompts[1]);
        let text =
            |runs: Vec<(String, bool)>| runs.into_iter().map(|(text, _)| text).collect::<String>();
        assert_eq!(text(help_runs(games, &[], &[])), dc_intl::t("JshhEl"));
        assert!(help_runs(platform, &[], &[]).is_empty());
        let runs = help_runs(games, &["@Looter".into()], &[]);
        assert!(runs.iter().any(|(text, item)| *item && text == "@Looter"));
        let both = help_runs(
            games,
            &["@A".into()],
            &["#a".into(), "#b".into(), "#c".into()],
        );
        assert!(both.iter().filter(|(_, item)| *item).count() >= 3);
        // A channel named like a word of the sentence is still only highlighted where it is named.
        let word = help_runs(games, &[], &["and".into(), "role".into()]);
        let items: Vec<&str> = word
            .iter()
            .filter(|(_, item)| *item)
            .map(|(text, _)| text.as_str())
            .collect();
        assert_eq!(items, ["and", "role"]);
    }

    #[test]
    fn flow_help_text_adds_the_roles_after_the_channels() {
        let prompts = GuildPrompts::from_wire(&wire());
        let (games, platform) = (&prompts.prompts[0], &prompts.prompts[1]);
        let text =
            |runs: Vec<(String, bool)>| runs.into_iter().map(|(text, _)| text).collect::<String>();
        assert_eq!(text(flow_help_runs(games, &[], &[])), dc_intl::t("JshhEl"));
        assert!(flow_help_runs(platform, &[], &[]).is_empty());
        assert_eq!(
            text(flow_help_runs(games, &["@Looter".into()], &[])),
            "You will receive the @Looter role."
        );
        assert_eq!(
            text(flow_help_runs(games, &["@A".into()], &["#a".into()])),
            "You will be added to #a. You will also receive the @A role."
        );
        let items: Vec<String> = flow_help_runs(games, &["@A".into()], &["#a".into()])
            .into_iter()
            .filter_map(|(text, item)| item.then_some(text))
            .collect();
        assert_eq!(items, ["#a", "@A"]);
    }
}
