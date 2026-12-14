//! Slash commands and the app launcher. The `/` list is fed by the application command index
//! (`/guilds/{id}/application-command-index`, `/channels/{id}/application-command-index`) and the built-in commands of
//! modules 12115 and 743361; a chosen command becomes chips in the composer and its options are filled one after the
//! other. App commands are sent as `POST /interactions` (type 2); built-ins run their own effect, as the official
//! `execute` functions do. Strings are from `design/snapshot/dumps/STRINGS/en-US.json`; rows and sizes from
//! `design/dom/channel/autocomplete-slash-darker-cozy.json` and `apps-launcher-darker-cozy.json`.

use super::{Root, color, editor_style, icon};
use crate::editor::{Editor, EditorEvent};
use crate::net::Request;
use dc_state::{Channel, ChannelKind, Id, permissions};
use gpui::{
    AnyElement, Context, Entity, Focusable, FontWeight, IntoElement, MouseButton, ScrollHandle,
    Window, div, img, prelude::*, px, relative,
};
use serde_json::{Value, json};

/// `ApplicationCommandOptionType`.
pub(in crate::ui) const SUB_COMMAND: u64 = 1;
const SUB_COMMAND_GROUP: u64 = 2;
pub(in crate::ui) const STRING: u64 = 3;
pub(in crate::ui) const INTEGER: u64 = 4;
pub(in crate::ui) const BOOLEAN: u64 = 5;
pub(in crate::ui) const USER: u64 = 6;
const CHANNEL: u64 = 7;
pub(in crate::ui) const ROLE: u64 = 8;
const MENTIONABLE: u64 = 9;
pub(in crate::ui) const NUMBER: u64 = 10;
pub(in crate::ui) const ATTACHMENT: u64 = 11;

/// The id the official gives the built-in "application".
const BUILT_IN_APP: &str = "-1";
/// Rows the list shows before it scrolls (`MAX_LIST_HEIGHT` 420 in the capture).
const LIST_HEIGHT: f32 = 420.;
/// The message length limit without Nitro, for options that carry a message (`getMaxMessageLength`).
const MESSAGE_LIMIT: usize = 2000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Builtin {
    Ban,
    Gif,
    Kick,
    Leave,
    Me,
    Msg,
    Nick,
    Shrug,
    Spoiler,
    Tableflip,
    Thread,
    Timeout,
    Unflip,
    /// Not in the pinned client: a plugin's command, by its place in the plugins' table
    /// (`plugin_hooks/plugin_commands.rs`).
    Plugin(u16),
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Opt {
    pub name: String,
    pub description: String,
    pub kind: u64,
    pub required: bool,
    pub choices: Vec<(String, Value)>,
    pub channel_types: Vec<u64>,
    pub autocomplete: bool,
    pub max_length: Option<usize>,
    pub options: Vec<Opt>,
}

impl Opt {
    pub(in crate::ui) fn new(name: &str, kind: u64, description: &str, required: bool) -> Self {
        Self {
            name: name.to_owned(),
            description: description.to_owned(),
            kind,
            required,
            choices: Vec::new(),
            channel_types: Vec::new(),
            autocomplete: false,
            max_length: None,
            options: Vec::new(),
        }
    }

    fn from_value(value: &Value) -> Self {
        Self {
            name: value["name_default"]
                .as_str()
                .or_else(|| value["name"].as_str())
                .unwrap_or_default()
                .to_owned(),
            description: value["description_localized"]
                .as_str()
                .or_else(|| value["description"].as_str())
                .unwrap_or_default()
                .to_owned(),
            kind: value["type"].as_u64().unwrap_or(STRING),
            required: value["required"].as_bool().unwrap_or(false),
            choices: value["choices"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|choice| {
                    (
                        choice["name_localized"]
                            .as_str()
                            .or_else(|| choice["name"].as_str())
                            .unwrap_or_default()
                            .to_owned(),
                        choice["value"].clone(),
                    )
                })
                .collect(),
            channel_types: value["channel_types"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_u64)
                .collect(),
            autocomplete: value["autocomplete"].as_bool().unwrap_or(false),
            max_length: value["max_length"].as_u64().map(|n| n as usize),
            options: value["options"]
                .as_array()
                .into_iter()
                .flatten()
                .map(Self::from_value)
                .collect(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Cmd {
    pub id: String,
    pub name: String,
    pub description: String,
    pub app_id: String,
    pub app_name: String,
    pub icon: Option<String>,
    pub built_in: Option<Builtin>,
    pub options: Vec<Opt>,
    /// The index entry as it came, which an interaction repeats as `application_command`.
    pub raw: Value,
}

/// What the account may do where the list is shown (the `predicate`s of the built-ins).
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct CommandScope {
    pub in_guild: bool,
    pub group_dm: bool,
    pub can_kick: bool,
    pub can_ban: bool,
    pub can_moderate: bool,
    pub can_nick: bool,
    pub can_thread: bool,
}

pub(in crate::ui) fn built_in(
    id: i32,
    name: &str,
    which: Builtin,
    description: &str,
    options: Vec<Opt>,
) -> Cmd {
    Cmd {
        id: id.to_string(),
        name: name.to_owned(),
        description: description.to_owned(),
        app_id: BUILT_IN_APP.to_owned(),
        app_name: "Built-In".to_owned(),
        icon: None,
        built_in: Some(which),
        options,
        raw: Value::Null,
    }
}

pub(in crate::ui) fn message_option(description: &str, required: bool) -> Opt {
    let mut option = Opt::new("message", STRING, description, required);
    option.max_length = Some(MESSAGE_LIMIT);
    option
}

/// Modules 12115 and 743361 (`getBuiltInCommands`), filtered by each command's predicate, in name order.
pub(super) fn built_in_commands(ctx: CommandScope) -> Vec<Cmd> {
    let hours = |label: &str, seconds: i64| (label.to_owned(), json!(seconds));
    let mut ban_days = Opt::new(
        "delete_messages",
        INTEGER,
        "How much of their recent message history to delete",
        true,
    );
    ban_days.choices = vec![
        hours("Don't Delete Any", 0),
        hours("Previous Hour", 3600),
        hours("Previous 6 Hours", 6 * 3600),
        hours("Previous 12 Hours", 12 * 3600),
        hours("Previous 24 Hours", 86400),
        hours("Previous 3 Days", 3 * 86400),
        hours("Previous 7 Days", 7 * 86400),
    ];
    let mut duration = Opt::new(
        "duration",
        INTEGER,
        "How long they should be timed out for",
        true,
    );
    duration.choices = vec![
        hours("60 secs", 60),
        hours("5 mins", 300),
        hours("10 mins", 600),
        hours("1 hour", 3600),
        hours("1 day", 86400),
        hours("1 week", 604800),
    ];
    let mut out = Vec::new();
    let mut add = |command: Cmd| out.push(command);
    if ctx.in_guild && ctx.can_ban {
        add(built_in(
            -12,
            "ban",
            Builtin::Ban,
            "Ban user",
            vec![
                Opt::new("user", USER, "The user to ban", true),
                ban_days,
                Opt::new("reason", STRING, "The reason for banning, if any", false),
            ],
        ));
    }
    add(built_in(
        -16,
        "gif",
        Builtin::Gif,
        "Search Animated GIFs on the Web",
        vec![Opt::new("query", STRING, "Search for a GIF", true)],
    ));
    if ctx.in_guild && ctx.can_kick {
        add(built_in(
            -11,
            "kick",
            Builtin::Kick,
            "Kick user",
            vec![
                Opt::new("user", USER, "The user to kick", true),
                Opt::new("reason", STRING, "The reason for kicking, if any", false),
            ],
        ));
    }
    if ctx.group_dm {
        add(built_in(
            -15,
            "leave",
            Builtin::Leave,
            "Leave group",
            vec![Opt::new(
                "silent",
                BOOLEAN,
                "Leave without notifying other members",
                false,
            )],
        ));
    }
    add(built_in(
        -5,
        "me",
        Builtin::Me,
        "Displays text with emphasis.",
        vec![message_option("Your message", true)],
    ));
    add(built_in(
        -14,
        "msg",
        Builtin::Msg,
        "Message user",
        vec![
            Opt::new("user", USER, "The user to message", true),
            message_option("Message to send", true),
        ],
    ));
    if ctx.in_guild && ctx.can_nick {
        let mut nick = Opt::new("new_nick", STRING, "New nickname", false);
        nick.max_length = Some(32);
        add(built_in(
            -7,
            "nick",
            Builtin::Nick,
            "Change nickname on this server.",
            vec![nick],
        ));
    }
    add(built_in(
        -1,
        "shrug",
        Builtin::Shrug,
        "Appends ¯\\_(ツ)_/¯ to your message.",
        vec![message_option("Your message", false)],
    ));
    add(built_in(
        -6,
        "spoiler",
        Builtin::Spoiler,
        "Marks your message as a spoiler.",
        vec![message_option("Your message", true)],
    ));
    add(built_in(
        -2,
        "tableflip",
        Builtin::Tableflip,
        "Appends (╯°□°)╯︵ ┻━┻ to your message.",
        vec![message_option("Your message", false)],
    ));
    if ctx.in_guild && ctx.can_thread {
        let mut name = Opt::new("name", STRING, "Type a name for your thread", true);
        name.max_length = Some(100);
        add(built_in(
            -10,
            "thread",
            Builtin::Thread,
            "Start new thread",
            vec![
                name,
                message_option("Type the first message in your thread", true),
            ],
        ));
    }
    if ctx.in_guild && ctx.can_moderate {
        add(built_in(
            -13,
            "timeout",
            Builtin::Timeout,
            "Timeout user",
            vec![
                Opt::new("user", USER, "The user to timeout", true),
                duration,
                Opt::new(
                    "reason",
                    STRING,
                    "The reason for timing them out, if any",
                    false,
                ),
            ],
        ));
    }
    add(built_in(
        -3,
        "unflip",
        Builtin::Unflip,
        "Appends ┬─┬ ノ( ゜-゜ノ) to your message.",
        vec![message_option("Your message", false)],
    ));
    out
}

impl Cmd {
    /// Localized name for display and search (`displayName` of module 168186), falling back to canonical `name`.
    pub(super) fn display_name(&self) -> &str {
        self.raw["name_localized"].as_str().unwrap_or(&self.name)
    }
}

/// `ed` of module 264322: restores canonical `name_default` and records `name_localized` when distinct.
fn normalize_choice(value: &Value) -> Value {
    let Some(obj) = value.as_object() else {
        return value.clone();
    };
    let mut out = obj.clone();
    let orig_name = obj.get("name").and_then(Value::as_str);
    let default_name = obj.get("name_default").and_then(Value::as_str);
    if let Some(name) = default_name.or(orig_name) {
        out.insert("name".to_owned(), json!(name));
    }
    if orig_name != default_name
        && let Some(localized) = orig_name
        && (default_name.is_some() || !obj.contains_key("name_localized"))
    {
        out.insert("name_localized".to_owned(), json!(localized));
    }
    Value::Object(out)
}

/// `eo` of module 264322: recursively normalizes an index command option's localized names, descriptions, choices,
/// and nested options.
fn normalize_option(value: &Value) -> Value {
    let Some(obj) = value.as_object() else {
        return value.clone();
    };
    let mut out = obj.clone();
    match obj.get("choices") {
        Some(Value::Array(list)) => {
            out.insert(
                "choices".to_owned(),
                Value::Array(list.iter().map(normalize_choice).collect()),
            );
        }
        Some(Value::Null) => {
            out.remove("choices");
        }
        _ => {}
    }
    match obj.get("options") {
        Some(Value::Array(list)) => {
            out.insert(
                "options".to_owned(),
                Value::Array(list.iter().map(normalize_option).collect()),
            );
        }
        Some(Value::Null) => {
            out.remove("options");
        }
        _ => {}
    }
    let orig_name = obj.get("name").and_then(Value::as_str);
    let default_name = obj.get("name_default").and_then(Value::as_str);
    if let Some(name) = default_name.or(orig_name) {
        out.insert("name".to_owned(), json!(name));
    }
    if orig_name != default_name
        && let Some(localized) = orig_name
        && (default_name.is_some() || !obj.contains_key("name_localized"))
    {
        out.insert("name_localized".to_owned(), json!(localized));
    }
    let orig_desc = obj.get("description").and_then(Value::as_str);
    let default_desc = obj.get("description_default").and_then(Value::as_str);
    if let Some(desc) = default_desc.or(orig_desc) {
        out.insert("description".to_owned(), json!(desc));
    }
    if orig_desc != default_desc
        && let Some(localized) = orig_desc
        && (default_desc.is_some() || !obj.contains_key("description_localized"))
    {
        out.insert("description_localized".to_owned(), json!(localized));
    }
    Value::Object(out)
}

/// `ec` of module 264322: turns an index command's `{user, channels, roles}` permission object into the
/// `[{type, id, permission}]` array `POST /interactions` expects (`ROLE=1, USER=2, CHANNEL=3` of module 392054).
fn normalize_permissions(value: &Value, current_user: Option<Id>) -> Option<Value> {
    match value {
        Value::Array(_) => Some(value.clone()),
        Value::Object(map) => {
            let mut out = Vec::new();
            if let Some(perm) = map.get("user").filter(|v| !v.is_null())
                && let Some(uid) = current_user
            {
                out.push(json!({"type": 2, "id": uid.to_string(), "permission": perm}));
            }
            if let Some(channels) = map.get("channels").and_then(Value::as_object) {
                for (id, perm) in channels {
                    out.push(json!({"type": 3, "id": id, "permission": perm}));
                }
            }
            if let Some(roles) = map.get("roles").and_then(Value::as_object) {
                for (id, perm) in roles {
                    out.push(json!({"type": 1, "id": id, "permission": perm}));
                }
            }
            Some(Value::Array(out))
        }
        _ => None,
    }
}

/// Normalizes a raw `application-command-index` entry to the `rootCommand` shape built by module 264322 (`q`/`eo`/
/// `ed`/`ec`) and sent as `data.application_command` in `POST /interactions`.
pub(super) fn normalize_index_command(value: &Value, current_user: Option<Id>) -> Value {
    let Some(obj) = value.as_object() else {
        return value.clone();
    };
    let mut out = obj.clone();
    let orig_desc = obj.get("description").and_then(Value::as_str);
    let default_desc = obj.get("description_default").and_then(Value::as_str);
    out.insert(
        "description".to_owned(),
        json!(default_desc.or(orig_desc).unwrap_or("")),
    );
    if orig_desc != default_desc
        && let Some(localized) = orig_desc
        && (default_desc.is_some() || !obj.contains_key("description_localized"))
    {
        out.insert("description_localized".to_owned(), json!(localized));
    }
    let orig_name = obj.get("name").and_then(Value::as_str);
    let default_name = obj.get("name_default").and_then(Value::as_str);
    if let Some(name) = default_name.or(orig_name) {
        out.insert("name".to_owned(), json!(name));
    }
    if orig_name != default_name
        && let Some(localized) = orig_name
        && (default_name.is_some() || !obj.contains_key("name_localized"))
    {
        out.insert("name_localized".to_owned(), json!(localized));
    }
    let options = obj
        .get("options")
        .and_then(Value::as_array)
        .map(|list| list.iter().map(normalize_option).collect())
        .unwrap_or_default();
    out.insert("options".to_owned(), Value::Array(options));
    match obj
        .get("permissions")
        .and_then(|perms| normalize_permissions(perms, current_user))
    {
        Some(perms) => {
            out.insert("permissions".to_owned(), perms);
        }
        None => {
            out.remove("permissions");
        }
    }
    Value::Object(out)
}

/// The chat-input commands of an index body, with their applications (`type: 1` or absent).
pub(super) fn index_commands(index: &Value) -> Vec<Cmd> {
    index_commands_for(index, None)
}

/// Like [`index_commands`], with `current_user` for normalizing `{user: bool}` command permissions (`264322` `ec`).
pub(super) fn index_commands_for(index: &Value, current_user: Option<Id>) -> Vec<Cmd> {
    let applications = index["applications"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    index["application_commands"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|command| command["type"].as_u64().unwrap_or(1) == 1)
        .map(|command| {
            let normalized = normalize_index_command(command, current_user);
            let app_id = normalized["application_id"].as_str().unwrap_or_default();
            let application = applications
                .iter()
                .find(|application| application["id"].as_str() == Some(app_id));
            Cmd {
                id: normalized["id"].as_str().unwrap_or_default().to_owned(),
                name: normalized["name"].as_str().unwrap_or_default().to_owned(),
                description: normalized["description_localized"]
                    .as_str()
                    .or_else(|| normalized["description"].as_str())
                    .unwrap_or_default()
                    .to_owned(),
                app_id: app_id.to_owned(),
                app_name: application
                    .and_then(|application| application["name"].as_str())
                    .unwrap_or_default()
                    .to_owned(),
                icon: application
                    .and_then(|application| application["icon"].as_str())
                    .map(str::to_owned),
                built_in: None,
                options: normalized["options"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(Opt::from_value)
                    .collect(),
                raw: normalized,
            }
        })
        .collect()
}

/// `USE_APPLICATION_COMMANDS` of module 652215.
pub(super) const USE_APPLICATION_COMMANDS: u64 = 1 << 31;

/// Does this index command answer the mention `</name:id>` (module 990474 `E`, `untranslatedName === commandName`)?
/// Its id and its name are the mention's, and the mention's further words name its sub-command group and sub-command.
pub(super) fn answers_mention(command: &Value, name: &str, id: u64) -> bool {
    let mut words = name.split(' ');
    let same_id = command["id"]
        .as_str()
        .and_then(|known| known.parse::<u64>().ok())
        == Some(id);
    let canonical_name = command["name_default"]
        .as_str()
        .or_else(|| command["name"].as_str());
    if !same_id || command["type"].as_u64().unwrap_or(1) != 1 || canonical_name != words.next() {
        return false;
    }
    let mut options = &command["options"];
    for word in words {
        let Some(found) = options.as_array().into_iter().flatten().find(|option| {
            option["name_default"]
                .as_str()
                .or_else(|| option["name"].as_str())
                == Some(word)
                && matches!(
                    option["type"].as_u64(),
                    Some(SUB_COMMAND | SUB_COMMAND_GROUP)
                )
        }) else {
            return false;
        };
        options = &found["options"];
    }
    true
}

/// The commands a query lists: names starting with it, then names containing it, then app names. Grouped by
/// application in the order they come (apps first, the built-ins last), each group sorted by name.
pub(super) fn matching(commands: &[Cmd], query: &str) -> Vec<Cmd> {
    let query = query.to_lowercase();
    let rank = |command: &Cmd| -> Option<u8> {
        let name = command.name.to_lowercase();
        let display = command.display_name().to_lowercase();
        if query.is_empty() || name.starts_with(&query) || display.starts_with(&query) {
            Some(0)
        } else if name.contains(&query) || display.contains(&query) {
            Some(1)
        } else if command.app_name.to_lowercase().contains(&query) {
            Some(2)
        } else {
            None
        }
    };
    let mut hits: Vec<(u8, Cmd)> = commands
        .iter()
        .filter_map(|command| rank(command).map(|rank| (rank, command.clone())))
        .collect();
    hits.sort_by(|(a_rank, a), (b_rank, b)| {
        let built_in = |command: &Cmd| command.app_id == BUILT_IN_APP;
        built_in(a)
            .cmp(&built_in(b))
            .then_with(|| a.app_id.cmp(&b.app_id))
            .then_with(|| a_rank.cmp(b_rank))
            .then_with(|| a.name.cmp(&b.name))
    });
    hits.into_iter().map(|(_, command)| command).collect()
}

/// A value the user filled in, with how it is shown in its chip.
#[derive(Clone, Debug)]
pub(super) struct Filled {
    pub opt: Opt,
    pub value: Value,
    pub shown: String,
}

/// A command whose options are being filled in the composer.
pub(super) struct Pending {
    pub cmd: Cmd,
    pub filled: Vec<Filled>,
    pub selected: usize,
    /// The arrows moved the highlight in the current option's list: Enter picks it rather than skipping the option.
    pub navigated: bool,
}

/// The options now being asked: the command's, or those of the sub-command or group chosen so far.
pub(super) fn active_options<'a>(cmd: &'a Cmd, filled: &[Filled]) -> &'a [Opt] {
    let mut options: &[Opt] = &cmd.options;
    for step in filled {
        if matches!(step.opt.kind, SUB_COMMAND | SUB_COMMAND_GROUP)
            && let Some(found) = options.iter().find(|option| option.name == step.opt.name)
        {
            options = &found.options;
        }
    }
    options
}

fn leaf_filled(filled: &[Filled]) -> &[Filled] {
    filled
        .iter()
        .rposition(|step| matches!(step.opt.kind, SUB_COMMAND | SUB_COMMAND_GROUP))
        .map_or(filled, |index| &filled[index + 1..])
}

/// The option to ask next: a sub-command to choose, or the first option not filled yet.
pub(super) fn current_option(cmd: &Cmd, filled: &[Filled]) -> Option<Opt> {
    let options = active_options(cmd, filled);
    if options
        .iter()
        .any(|option| matches!(option.kind, SUB_COMMAND | SUB_COMMAND_GROUP))
    {
        return Some(Opt {
            name: "subcommand".to_owned(),
            description: String::new(),
            kind: SUB_COMMAND,
            required: true,
            choices: options
                .iter()
                .map(|option| (option.name.clone(), json!(option.name)))
                .collect(),
            channel_types: Vec::new(),
            autocomplete: false,
            max_length: None,
            options: Vec::new(),
        });
    }
    let filled = leaf_filled(filled);
    options
        .iter()
        .find(|option| !filled.iter().any(|step| step.opt.name == option.name))
        .cloned()
}

fn missing_required(cmd: &Cmd, filled: &[Filled]) -> Option<Opt> {
    let options = active_options(cmd, filled);
    if options
        .iter()
        .any(|option| matches!(option.kind, SUB_COMMAND | SUB_COMMAND_GROUP))
    {
        return current_option(cmd, filled);
    }
    let filled = leaf_filled(filled);
    options
        .iter()
        .find(|option| option.required && !filled.iter().any(|step| step.opt.name == option.name))
        .cloned()
}

/// `options` of an interaction: a chosen sub-command (and group) nests the options filled after it.
pub(super) fn nested_options(filled: &[Filled]) -> Vec<Value> {
    fn build(filled: &[Filled]) -> Vec<Value> {
        let mut out = Vec::new();
        let mut index = 0;
        while index < filled.len() {
            let step = &filled[index];
            if matches!(step.opt.kind, SUB_COMMAND | SUB_COMMAND_GROUP) {
                out.push(json!({
                    "type": step.opt.kind,
                    "name": step.opt.name,
                    "options": build(&filled[index + 1..]),
                }));
                break;
            }
            out.push(json!({"type": step.opt.kind, "name": step.opt.name, "value": step.value}));
            index += 1;
        }
        out
    }
    build(filled)
}

/// `options` of an autocomplete request (type 4): nests the focused option inside any chosen sub-command.
pub(super) fn autocomplete_options(filled: &[Filled], focused: &Opt, query: &str) -> Vec<Value> {
    fn build(filled: &[Filled], focused: &Opt, query: &str) -> Vec<Value> {
        let mut out = Vec::new();
        for (index, step) in filled.iter().enumerate() {
            if matches!(step.opt.kind, SUB_COMMAND | SUB_COMMAND_GROUP) {
                out.push(json!({
                    "type": step.opt.kind,
                    "name": step.opt.name,
                    "options": build(&filled[index + 1..], focused, query),
                }));
                return out;
            }
            if !step.value.is_null() {
                out.push(json!({"type": step.opt.kind, "name": step.opt.name, "value": step.value}));
            }
        }
        out.push(json!({
            "type": focused.kind,
            "name": focused.name,
            "value": query,
            "focused": true,
        }));
        out
    }
    build(filled, focused, query)
}

/// Converts raw `APPLICATION_COMMAND_AUTOCOMPLETE_RESPONSE` `choices` array into [`Choice`] entries.
pub(super) fn parse_autocomplete_choices(choices: &[Value], option_kind: u64) -> Vec<Choice> {
    choices
        .iter()
        .filter_map(|choice| {
            let label = choice["name_localized"]
                .as_str()
                .or_else(|| choice["name"].as_str())?
                .to_owned();
            let raw_val = &choice["value"];
            let value = if option_kind == INTEGER
                && let Some(n) = raw_val.as_str().and_then(|s| s.parse::<i64>().ok())
            {
                json!(n)
            } else {
                raw_val.clone()
            };
            Some(Choice { label, value })
        })
        .take(25)
        .collect()
}

/// Filters a guild's channels for an application command `CHANNEL` option by `channel_types`, `VIEW_CHANNEL`,
/// and query substring, ordered by channel position.
pub(super) fn filter_channel_choices(
    guild: &dc_state::Guild,
    me: Option<permissions::Me>,
    opt: &Opt,
    query: &str,
) -> Vec<Choice> {
    let query = query.trim().to_lowercase();
    let keep = |label: &str| query.is_empty() || label.to_lowercase().contains(&query);
    let mut channels: Vec<&Channel> = guild
        .channels
        .iter()
        .filter(|channel| {
            if opt.channel_types.is_empty() {
                channel.kind != ChannelKind::Category
            } else {
                opt.channel_types.contains(&channel.kind.as_u64())
            }
        })
        .filter(|channel| {
            me.is_none_or(|me| permissions::can_in_channel(guild, channel, me, permissions::VIEW_CHANNEL))
        })
        .filter(|channel| keep(&channel.name))
        .collect();
    channels.sort_by_key(|channel| channel.position);
    channels
        .into_iter()
        .take(25)
        .map(|channel| Choice {
            label: channel.name.clone(),
            value: json!(channel.id.to_string()),
        })
        .collect()
}

/// The body of `POST /interactions` for a chat-input command (modules 545152 and 870801).
pub(super) fn interaction_body(
    cmd: &Cmd,
    filled: &[Filled],
    guild: Option<Id>,
    channel: Id,
    session: &str,
    nonce: &str,
) -> Value {
    let mut data = json!({
        "version": cmd.raw["version"],
        "id": cmd.id,
        "name": cmd.name,
        "type": cmd.raw["type"].as_u64().unwrap_or(1),
        "options": nested_options(filled),
        "application_command": cmd.raw,
        "attachments": [],
    });
    if let Some(cmd_guild) = cmd.raw["guild_id"].as_str() {
        data["guild_id"] = json!(cmd_guild);
    }
    let mut body = json!({
        "type": 2,
        "application_id": cmd.app_id,
        "channel_id": channel.to_string(),
        "session_id": session,
        "data": data,
        "nonce": nonce,
        "analytics_location": "slash_ui",
    });
    if let Some(guild) = guild {
        body["guild_id"] = json!(guild.to_string());
    }
    body
}

/// The body of `POST /interactions` for dynamic option autocomplete (type 4, modules 545152 and 721768 `WL`).
pub(super) fn autocomplete_body(
    cmd: &Cmd,
    options: Vec<Value>,
    guild: Option<Id>,
    channel: Id,
    session: &str,
    nonce: &str,
) -> Value {
    let mut data = json!({
        "version": cmd.raw["version"],
        "id": cmd.id,
        "name": cmd.name,
        "type": cmd.raw["type"].as_u64().unwrap_or(1),
        "options": options,
        "application_command": cmd.raw,
    });
    if let Some(cmd_guild) = cmd.raw["guild_id"].as_str() {
        data["guild_id"] = json!(cmd_guild);
    }
    let mut body = json!({
        "type": 4,
        "application_id": cmd.app_id,
        "channel_id": channel.to_string(),
        "session_id": session,
        "data": data,
        "nonce": nonce,
    });
    if let Some(guild) = guild {
        body["guild_id"] = json!(guild.to_string());
    }
    body
}

pub(in crate::ui) fn string_value(filled: &[Filled], name: &str) -> String {
    filled
        .iter()
        .find(|step| step.opt.name == name)
        .and_then(|step| step.value.as_str().map(str::to_owned))
        .unwrap_or_default()
}

/// The message a text built-in sends (`execute` of shrug, tableflip, unflip, me and spoiler).
pub(super) fn text_content(which: Builtin, message: &str) -> Option<String> {
    let text = match which {
        Builtin::Shrug => format!("{message} ¯\\_(ツ)_/¯"),
        Builtin::Tableflip => format!("{message} (╯°□°)╯︵ ┻━┻"),
        Builtin::Unflip => format!("{message} ┬─┬ノ( º _ ºノ)"),
        Builtin::Me => format!("_{message}_"),
        Builtin::Spoiler => format!("||{message}||"),
        _ => return None,
    };
    Some(text.trim().to_owned())
}

/// What is typed into an option, as the value it stands for; `Err` is a reason shown to the person.
pub(super) fn parse_value(opt: &Opt, text: &str) -> Result<(Value, String), &'static str> {
    let text = text.trim();
    if text.is_empty() && opt.required {
        return Err("This field is required");
    }
    match opt.kind {
        STRING => {
            if let Some(max) = opt.max_length
                && text.chars().count() > max
            {
                return Err("Too long");
            }
            Ok((json!(text), text.to_owned()))
        }
        INTEGER => text
            .parse::<i64>()
            .map(|n| (json!(n), n.to_string()))
            .map_err(|_| "Enter a whole number"),
        NUMBER => text
            .parse::<f64>()
            .map(|n| (json!(n), n.to_string()))
            .map_err(|_| "Enter a number"),
        ATTACHMENT => Err("Files cannot be given to a command here yet"),
        _ => Err("Choose one from the list"),
    }
}

/// One line the option list offers while an option is being chosen.
#[derive(Clone, Debug)]
pub(super) struct Choice {
    pub label: String,
    pub value: Value,
}

pub(super) struct List {
    pub commands: Vec<Cmd>,
    pub selected: usize,
    pub scroll: ScrollHandle,
    pub query: String,
}

pub(super) struct Launcher {
    pub search: Entity<Editor>,
    /// The pages opened over the home (`pushHistory` of module 621377): the back button pops one.
    pub pages: Vec<super::launcher_home::LauncherPage>,
}

#[derive(Default)]
pub(super) struct State {
    pub list: Option<List>,
    pub pending: Option<Pending>,
    pub launcher: Option<Launcher>,
    /// Applications whose commands were used, newest first (the launcher's Recents).
    pub recents: Vec<(String, Option<String>, String)>,
    /// A reason the last Enter did not run the command.
    pub notice: Option<String>,
    /// `/gif` ran: the key handler opens the picker on its GIF tab, which needs the window.
    pub open_gif: bool,
    pub autocomplete_nonce: Option<String>,
    pub autocomplete_key: Option<(String, String, String)>,
    pub autocomplete_choices: Vec<Choice>,
}

/// Whether leaving an empty composer should skip `opt` (true only for non-required options).
pub(super) fn should_skip_optional(opt: &Opt, text: &str) -> bool {
    text.trim().is_empty() && !opt.required
}

/// Whether Tab or Enter leaves an optional option empty (skips it) instead of taking the highlighted choice of its
/// list. With a list on screen, Tab takes the highlighted choice, as the official autocomplete does, and so does Enter
/// once the arrows moved the highlight; Enter alone still skips the empty option so the command can be sent.
pub(super) fn skips_option(
    opt: &Opt,
    text: &str,
    has_choices: bool,
    tab: bool,
    navigated: bool,
) -> bool {
    should_skip_optional(opt, text) && !(has_choices && (tab || navigated))
}

impl Root {
    fn slash_context(&self) -> CommandScope {
        let guild = self.current_guild();
        let channel = self.current_channel().cloned();
        let me = self.stores.me();
        let can = |permission: u64| match (guild, &channel, me) {
            (Some(guild), Some(channel), Some(me)) => {
                permissions::can_in_channel(guild, channel, me, permission)
            }
            _ => false,
        };
        CommandScope {
            in_guild: guild.is_some(),
            group_dm: self.current_dm().is_some_and(|dm| dm.kind == 3),
            can_kick: can(permissions::KICK_MEMBERS),
            can_ban: can(permissions::BAN_MEMBERS),
            can_moderate: can(permissions::MODERATE_MEMBERS),
            can_nick: can(permissions::CHANGE_NICKNAME) || can(permissions::MANAGE_NICKNAMES),
            can_thread: channel.as_ref().is_some_and(|channel| {
                matches!(channel.kind, ChannelKind::Text | ChannelKind::Other(5))
            }),
        }
    }

    /// Everything the `/` list can offer here: the index's app commands, then the built-ins.
    pub(super) fn all_commands(&self) -> Vec<Cmd> {
        let me = self.stores.current_user.as_ref().map(|user| user.id);
        let mut commands = self
            .command_index_body()
            .map(|index| index_commands_for(&index, me))
            .unwrap_or_default();
        commands.extend(built_in_commands(self.slash_context()));
        // Not in the pinned client: the plugins' commands (`plugin_hooks/plugin_commands.rs`).
        commands.extend(self.plugin_commands());
        commands
    }

    /// Rebuilds the `/` list for what is typed. Called by the autocomplete refresh with the text after the slash.
    pub(super) fn refresh_slash(&mut self, query: Option<&str>, cx: &mut Context<Self>) {
        let query = query.filter(|_| self.slash.pending.is_none());
        let Some(query) = query else {
            if self.slash.list.take().is_some() {
                self.redraw_composer(cx);
            }
            return;
        };
        self.request_command_index();
        let commands = matching(&self.all_commands(), query);
        for command in &commands {
            self.request_command_icon(command);
        }
        if commands.is_empty() {
            self.slash.list = None;
            self.redraw_composer(cx);
            return;
        }
        let (selected, scroll) = match self.slash.list.take() {
            Some(old) if old.query == query => (old.selected.min(commands.len() - 1), old.scroll),
            _ => (0, ScrollHandle::new()),
        };
        self.slash.list = Some(List {
            commands,
            selected,
            scroll,
            query: query.to_owned(),
        });
        self.redraw_composer(cx);
    }

    fn request_command_icon(&mut self, command: &Cmd) {
        if let Some(hash) = &command.icon {
            let key = format!("app-icon:{}:{hash}", command.app_id);
            self.request_image(
                key,
                format!(
                    "https://cdn.discordapp.com/app-icons/{}/{hash}.png?size=64",
                    command.app_id
                ),
            );
        }
    }

    /// `/name ` typed out in full becomes the command's chip, as in the official editor.
    pub(super) fn slash_convert(&mut self, text: &str, cx: &mut Context<Self>) -> bool {
        if self.slash.pending.is_some() {
            return false;
        }
        let Some(rest) = text.strip_prefix('/') else {
            return false;
        };
        let Some((name, remainder)) = rest.split_once(' ') else {
            return false;
        };
        let commands = self.all_commands();
        let Some(found) = commands.into_iter().find(|command| {
            command.name.eq_ignore_ascii_case(name)
                || command.display_name().eq_ignore_ascii_case(name)
        }) else {
            return false;
        };
        self.begin_command(found, remainder, cx);
        true
    }

    /// Puts the command's chip in the composer; `text` is what already stands for its first option.
    pub(super) fn begin_command(&mut self, cmd: Cmd, text: &str, cx: &mut Context<Self>) {
        self.slash.list = None;
        self.slash.notice = None;
        self.clear_slash_autocomplete();
        self.slash.pending = Some(Pending {
            cmd,
            filled: Vec::new(),
            selected: 0,
            navigated: false,
        });
        self.autocomplete.open = None;
        let text = text.to_owned();
        self.composer
            .update(cx, |composer, _| composer.set_text(&text));
        self.request_slash_autocomplete(cx);
        cx.notify();
    }

    fn clear_slash_autocomplete(&mut self) {
        self.slash.autocomplete_nonce = None;
        self.slash.autocomplete_key = None;
        self.slash.autocomplete_choices.clear();
    }

    /// Queries Discord (`POST /interactions` type 4, modules 721768 & 166862) when the active command option
    /// supports dynamic autocomplete.
    pub(super) fn request_slash_autocomplete(&mut self, cx: &mut Context<Self>) {
        let Some(pending) = &self.slash.pending else {
            self.clear_slash_autocomplete();
            return;
        };
        if pending.cmd.built_in.is_some() {
            self.clear_slash_autocomplete();
            return;
        }
        let Some(opt) = current_option(&pending.cmd, &pending.filled) else {
            self.clear_slash_autocomplete();
            return;
        };
        if !opt.autocomplete {
            self.clear_slash_autocomplete();
            return;
        }
        let query = self.composer.read(cx).text().to_owned();
        let key = (pending.cmd.id.clone(), opt.name.clone(), query.clone());
        if self.slash.autocomplete_key.as_ref() == Some(&key) {
            return;
        }
        if self
            .slash
            .autocomplete_key
            .as_ref()
            .is_some_and(|(cid, oname, _)| cid != &pending.cmd.id || oname != &opt.name)
        {
            self.slash.autocomplete_choices.clear();
        }
        self.slash.autocomplete_key = Some(key);
        let Some(channel) = self.channel else {
            return;
        };
        let session = self.stores.session_id.clone().unwrap_or_default();
        let options = autocomplete_options(&pending.filled, &opt, &query);
        let nonce = crate::net::nonce();
        self.slash.autocomplete_nonce = Some(nonce.clone());
        let body = autocomplete_body(&pending.cmd, options, self.guild, channel, &session, &nonce);
        let _ = self.requests.send(Request::Rest {
            key: None,
            method: reqwest::Method::POST,
            route: "/interactions".to_owned(),
            body: Some(body),
        });
    }

    pub(super) fn slash_autocomplete_response(&mut self, data: &Value, cx: &mut Context<Self>) {
        let Some(nonce) = data["nonce"].as_str() else {
            return;
        };
        if self.slash.autocomplete_nonce.as_deref() != Some(nonce) {
            return;
        }
        let option_kind = self
            .slash
            .pending
            .as_ref()
            .and_then(|p| current_option(&p.cmd, &p.filled))
            .map_or(STRING, |opt| opt.kind);
        let choices = data["choices"]
            .as_array()
            .map(|list| parse_autocomplete_choices(list, option_kind))
            .unwrap_or_default();
        self.slash.autocomplete_choices = choices;
        if let Some(pending) = self.slash.pending.as_mut() {
            pending.selected = 0;
            pending.navigated = false;
        }
        cx.notify();
    }

    /// The people, channels, roles and fixed answers the current option can take, filtered by what is typed.
    pub(super) fn option_choices(&self, opt: &Opt, query: &str) -> Vec<Choice> {
        if opt.autocomplete {
            return self
                .slash
                .autocomplete_choices
                .iter()
                .take(25)
                .cloned()
                .collect();
        }
        let query = query.trim().to_lowercase();
        let keep = |label: &str| query.is_empty() || label.to_lowercase().contains(&query);
        let mut out: Vec<Choice> = Vec::new();
        if !opt.choices.is_empty() {
            out.extend(opt.choices.iter().filter(|(label, _)| keep(label)).map(
                |(label, value)| Choice {
                    label: label.clone(),
                    value: value.clone(),
                },
            ));
            return out;
        }
        match opt.kind {
            BOOLEAN => {
                for (label, value) in [("true", true), ("false", false)] {
                    if keep(label) {
                        out.push(Choice {
                            label: label.to_owned(),
                            value: json!(value),
                        });
                    }
                }
            }
            USER | MENTIONABLE => {
                for (user, nick) in self.mention_candidates().iter() {
                    let label = nick
                        .clone()
                        .unwrap_or_else(|| user.display_name().to_owned());
                    if keep(&label) || keep(&user.username) {
                        out.push(Choice {
                            label,
                            value: json!(user.id.to_string()),
                        });
                    }
                }
                if opt.kind == MENTIONABLE {
                    out.extend(self.role_choices(&query));
                }
            }
            ROLE => out.extend(self.role_choices(&query)),
            CHANNEL => {
                if let Some(guild) = self.current_guild() {
                    out.extend(filter_channel_choices(
                        guild,
                        self.stores.me(),
                        opt,
                        &query,
                    ));
                }
            }
            _ => {}
        }
        out.truncate(25);
        out
    }

    fn role_choices(&self, query: &str) -> Vec<Choice> {
        let Some(guild) = self.current_guild() else {
            return Vec::new();
        };
        let mut roles: Vec<(&Id, &String)> = guild
            .roles
            .iter()
            .filter(|(id, name)| **id != guild.id && name.to_lowercase().contains(query))
            .collect();
        roles.sort_by(|a, b| a.1.cmp(b.1));
        roles
            .into_iter()
            .map(|(id, name)| Choice {
                label: name.clone(),
                value: json!(id.to_string()),
            })
            .collect()
    }

    /// The choices of the option being asked now, for the popup and the keys.
    pub(super) fn pending_choices(&self, cx: &Context<Self>) -> Vec<Choice> {
        let Some(pending) = &self.slash.pending else {
            return Vec::new();
        };
        let Some(opt) = current_option(&pending.cmd, &pending.filled) else {
            return Vec::new();
        };
        self.option_choices(&opt, self.composer.read(cx).text())
    }

    /// Fills the current option with `value` and asks the next one, or runs the command when nothing required is left
    /// and `run` is set.
    fn fill_option(&mut self, value: Value, shown: String, run: bool, cx: &mut Context<Self>) {
        let Some(pending) = self.slash.pending.as_mut() else {
            return;
        };
        let Some(opt) = current_option(&pending.cmd, &pending.filled) else {
            return;
        };
        // A chosen sub-command (or group) is recorded as the option it names.
        let opt = if opt.kind == SUB_COMMAND && opt.name == "subcommand" {
            let chosen = value.as_str().unwrap_or_default();
            active_options(&pending.cmd, &pending.filled)
                .iter()
                .find(|option| option.name == chosen)
                .cloned()
                .unwrap_or(opt)
        } else {
            opt
        };
        pending.filled.push(Filled { opt, value, shown });
        pending.selected = 0;
        pending.navigated = false;
        self.slash.notice = None;
        self.composer
            .update(cx, |composer, _| composer.set_text(""));
        if run
            && let Some(pending) = &self.slash.pending
            && missing_required(&pending.cmd, &pending.filled).is_none()
        {
            self.run_pending(cx);
        } else {
            self.request_slash_autocomplete(cx);
        }
        cx.notify();
    }

    /// Enter and Tab: accept the highlighted choice, or the text typed for a free option. `run` is Enter.
    pub(super) fn advance_pending(&mut self, run: bool, cx: &mut Context<Self>) {
        let Some(pending) = self.slash.pending.as_ref() else {
            return;
        };
        let text = self.composer.read(cx).text().to_owned();
        let current = current_option(&pending.cmd, &pending.filled);
        let Some(opt) = current else {
            if run {
                self.run_pending(cx);
            }
            return;
        };
        let needs_pick = matches!(
            opt.kind,
            SUB_COMMAND | USER | CHANNEL | ROLE | MENTIONABLE | BOOLEAN
        ) || !opt.choices.is_empty();
        let has_choices =
            (needs_pick || opt.autocomplete) && !self.option_choices(&opt, &text).is_empty();
        if skips_option(&opt, &text, has_choices, !run, pending.navigated) {
            // An optional option left empty is skipped before auto-selecting fixed/entity choices.
            if let Some(pending) = self.slash.pending.as_mut() {
                pending.filled.push(Filled {
                    opt,
                    value: Value::Null,
                    shown: String::new(),
                });
                pending.selected = 0;
                pending.navigated = false;
            }
            if run {
                self.finish_if_ready(cx);
            } else {
                self.request_slash_autocomplete(cx);
            }
            cx.notify();
            return;
        }
        if needs_pick {
            let choices = self.option_choices(&opt, &text);
            let at = pending.selected.min(choices.len().saturating_sub(1));
            if let Some(choice) = choices.get(at) {
                let (value, shown) = (choice.value.clone(), choice.label.clone());
                self.fill_option(value, shown, run, cx);
            } else {
                self.slash.notice = Some("No match".to_owned());
                cx.notify();
            }
            return;
        }
        if opt.autocomplete {
            let choices = self.option_choices(&opt, &text);
            if !choices.is_empty() {
                let at = pending.selected.min(choices.len() - 1);
                if let Some(choice) = choices.get(at) {
                    let (value, shown) = (choice.value.clone(), choice.label.clone());
                    self.fill_option(value, shown, run, cx);
                    return;
                }
            }
        }
        match parse_value(&opt, &text) {
            Ok((value, shown)) => self.fill_option(value, shown, run, cx),
            Err(reason) => {
                self.slash.notice = Some(reason.to_owned());
                cx.notify();
            }
        }
    }

    fn finish_if_ready(&mut self, cx: &mut Context<Self>) {
        if let Some(pending) = &self.slash.pending
            && missing_required(&pending.cmd, &pending.filled).is_none()
        {
            self.run_pending(cx);
        }
    }

    /// Enter with the command complete (the composer is empty or holds the last option's text).
    pub(super) fn submit_pending(&mut self, cx: &mut Context<Self>) {
        if self.screening_pending() {
            return;
        }
        self.advance_pending(true, cx);
        if self.slash.pending.is_some() {
            self.finish_if_ready(cx);
        }
    }

    /// Backspace on an empty composer takes the last chip back into the text, or drops the command.
    pub(super) fn back_pending(&mut self, cx: &mut Context<Self>) {
        let Some(pending) = self.slash.pending.as_mut() else {
            return;
        };
        match pending.filled.pop() {
            Some(step) => {
                let text = step.shown;
                self.composer
                    .update(cx, |composer, _| composer.set_text(&text));
            }
            None => self.slash.pending = None,
        }
        self.slash.notice = None;
        self.request_slash_autocomplete(cx);
        cx.notify();
    }

    pub(super) fn cancel_pending(&mut self, cx: &mut Context<Self>) {
        self.slash.pending = None;
        self.slash.notice = None;
        self.clear_slash_autocomplete();
        self.composer
            .update(cx, |composer, _| composer.set_text(""));
        cx.notify();
    }

    /// Sends the command: an interaction for an app's, the built-in's own effect otherwise.
    fn run_pending(&mut self, cx: &mut Context<Self>) {
        let Some(pending) = self.slash.pending.take() else {
            return;
        };
        self.clear_slash_autocomplete();
        let filled: Vec<Filled> = pending
            .filled
            .iter()
            .filter(|step| !step.value.is_null())
            .cloned()
            .collect();
        let cmd = pending.cmd;
        self.composer
            .update(cx, |composer, _| composer.set_text(""));
        self.slash.notice = None;
        let Some(channel) = self.channel else {
            return;
        };
        let entry = (cmd.app_id.clone(), cmd.icon.clone(), cmd.app_name.clone());
        self.slash.recents.retain(|known| known.0 != entry.0);
        self.slash.recents.insert(0, entry);
        self.slash.recents.truncate(8);
        match cmd.built_in {
            Some(which) => self.run_builtin(which, &filled, channel, cx),
            None => {
                let session = self.stores.session_id.clone().unwrap_or_default();
                let body = interaction_body(
                    &cmd,
                    &filled,
                    self.guild,
                    channel,
                    &session,
                    &crate::net::nonce(),
                );
                self.start_command_interaction(&cmd.name, &cmd.app_id, &cmd.app_name, body, cx);
            }
        }
        cx.notify();
    }

    fn run_builtin(
        &mut self,
        which: Builtin,
        filled: &[Filled],
        channel: Id,
        cx: &mut Context<Self>,
    ) {
        // Not in the pinned client: a plugin's command (`plugin_hooks/plugin_commands.rs`).
        if let Builtin::Plugin(index) = which {
            self.run_plugin_command(index, filled, channel, cx);
            return;
        }
        let message = string_value(filled, "message");
        if let Some(content) = text_content(which, &message) {
            self.last_typing_sent = None;
            self.send(content);
            return;
        }
        let guild = self.guild;
        let user = string_value(filled, "user");
        let reason = string_value(filled, "reason");
        let rest =
            |this: &mut Self, method, route: String, body: Option<Value>, key: Option<String>| {
                let _ = this.requests.send(Request::Rest {
                    key,
                    method,
                    route,
                    body,
                });
            };
        match (which, guild) {
            (Builtin::Nick, Some(guild)) => {
                let nick = string_value(filled, "new_nick");
                rest(
                    self,
                    reqwest::Method::PATCH,
                    format!("/guilds/{guild}/members/@me"),
                    Some(json!({"nick": if nick.is_empty() { Value::Null } else { json!(nick) }})),
                    None,
                );
            }
            (Builtin::Kick, Some(guild)) => {
                rest(
                    self,
                    reqwest::Method::DELETE,
                    format!("/guilds/{guild}/members/{user}"),
                    None,
                    Some(format!("{ANSWER}kick:{channel}")),
                );
                let _ = reason;
            }
            (Builtin::Ban, Some(guild)) => {
                let seconds = filled
                    .iter()
                    .find(|step| step.opt.name == "delete_messages")
                    .and_then(|step| step.value.as_i64())
                    .unwrap_or(0);
                rest(
                    self,
                    reqwest::Method::PUT,
                    format!("/guilds/{guild}/bans/{user}"),
                    Some(json!({"delete_message_seconds": seconds})),
                    Some(format!("{ANSWER}ban:{channel}")),
                );
            }
            (Builtin::Timeout, Some(guild)) => {
                let seconds = filled
                    .iter()
                    .find(|step| step.opt.name == "duration")
                    .and_then(|step| step.value.as_i64())
                    .unwrap_or(60);
                let until = chrono::Utc::now() + chrono::Duration::seconds(seconds);
                rest(
                    self,
                    reqwest::Method::PATCH,
                    format!("/guilds/{guild}/members/{user}"),
                    Some(json!({
                        "communication_disabled_until":
                            until.to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
                    })),
                    Some(format!("{ANSWER}timeout:{channel}")),
                );
            }
            (Builtin::Thread, Some(_)) => {
                let name = string_value(filled, "name");
                rest(
                    self,
                    reqwest::Method::POST,
                    format!("/channels/{channel}/threads"),
                    Some(json!({
                        "name": name,
                        "type": 11,
                        "auto_archive_duration": 1440,
                        "location": "Slash Command",
                    })),
                    Some(format!("{ANSWER}thread:{message}")),
                );
            }
            (Builtin::Msg, _) => {
                rest(
                    self,
                    reqwest::Method::POST,
                    "/users/@me/channels".to_owned(),
                    Some(json!({"recipients": [user]})),
                    Some(format!("{ANSWER}msg:{message}")),
                );
            }
            (Builtin::Leave, _) => {
                if self
                    .stores
                    .private_channels
                    .iter()
                    .any(|known| known.id == channel && known.kind == 3)
                {
                    self.open_group_leave(channel, false, cx);
                } else {
                    self.close_dm(channel, cx);
                }
            }
            (Builtin::Gif, _) => self.slash.open_gif = true,
            _ => {}
        }
    }

    /// Answers to the REST calls of the built-ins: a toast where the official posts a local bot message.
    pub(super) fn slash_fetched(
        &mut self,
        key: &str,
        report: &Value,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(rest) = key.strip_prefix(ANSWER) else {
            return false;
        };
        let ok = report["ok"].as_bool().unwrap_or(false);
        let (what, extra) = rest.split_once(':').unwrap_or((rest, ""));
        match (what, ok) {
            ("kick", true) => {
                self.show_success_toast("User was kicked from the server.".to_owned(), cx)
            }
            ("kick", false) => self.show_app_toast(
                "Oops! We encountered an error when trying to kick that user.",
                cx,
            ),
            ("ban", true) => {
                self.show_success_toast("User was banned from the server.".to_owned(), cx)
            }
            ("ban", false) => self.show_app_toast(
                "Oops! We encountered an error when trying to ban that user.",
                cx,
            ),
            ("timeout", true) => self.show_success_toast("User timed out.".to_owned(), cx),
            ("timeout", false) => self.show_app_toast(
                "Oops! We encountered an error when trying to timeout that user.",
                cx,
            ),
            ("thread", true) => {
                let thread = report["body"]["id"]
                    .as_str()
                    .and_then(|id| id.parse::<u64>().ok());
                if let Some(thread) = thread {
                    let _ = self.requests.send(Request::Send {
                        channel: thread,
                        content: extra.to_owned(),
                        files: Vec::new(),
                        reply: None,
                        context: None,
                    });
                }
            }
            ("thread", false) => self.show_app_toast(
                "Oops! We encountered an error when trying to start that thread.",
                cx,
            ),
            ("msg", true) => {
                let dm = report["body"]["id"]
                    .as_str()
                    .and_then(|id| id.parse::<u64>().ok());
                if let Some(dm) = dm {
                    self.stores.add_private_channel(&report["body"]);
                    let _ = self.requests.send(Request::Send {
                        channel: dm,
                        content: extra.to_owned(),
                        files: Vec::new(),
                        reply: None,
                        context: None,
                    });
                }
            }
            ("msg", false) => self.show_app_toast(
                "Oops! We encountered an error when trying to message that user.",
                cx,
            ),
            _ => {}
        }
        true
    }

    /// Keys while a `/` list, an option list or a command's chips are on: the arrows move, Tab and Enter accept,
    /// Escape closes, Backspace on nothing takes a chip back.
    pub(super) fn slash_key(
        &mut self,
        keys: &gpui::Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let plain = !(keys.modifiers.control || keys.modifiers.alt || keys.modifiers.platform);
        if !plain {
            return false;
        }
        if let Some(list) = self.slash.list.as_mut() {
            let count = list.commands.len();
            match keys.key.as_str() {
                "up" if !keys.modifiers.shift => {
                    list.selected = (list.selected + count - 1) % count;
                    list.scroll.scroll_to_item(list.selected);
                }
                "down" if !keys.modifiers.shift => {
                    list.selected = (list.selected + 1) % count;
                    list.scroll.scroll_to_item(list.selected);
                }
                "tab" | "enter" if !keys.modifiers.shift => {
                    let at = list.selected;
                    self.accept_command(at, window, cx);
                    return true;
                }
                "escape" => {
                    self.slash.list = None;
                    self.autocomplete.hidden = Some(self.composer.read(cx).text().to_owned());
                }
                _ => return false,
            }
            cx.notify();
            return true;
        }
        if self.slash.pending.is_none() {
            return false;
        }
        match keys.key.as_str() {
            "up" | "down" => {
                let count = self.pending_choices(cx).len();
                if count == 0 {
                    return false;
                }
                if let Some(pending) = self.slash.pending.as_mut() {
                    pending.selected = if keys.key == "up" {
                        (pending.selected + count - 1) % count
                    } else {
                        (pending.selected + 1) % count
                    };
                    pending.navigated = true;
                }
            }
            "tab" if !keys.modifiers.shift => self.advance_pending(false, cx),
            "enter" if !keys.modifiers.shift => {
                self.submit_pending(cx);
                if std::mem::take(&mut self.slash.open_gif) {
                    let anchor = self.tip_anchors.borrow().get("composer-box").copied();
                    if let Some(bounds) = anchor {
                        self.open_picker_tab(
                            super::picker::Tab::Gifs,
                            gpui::point(bounds.left(), bounds.top() - px(9.)),
                            window,
                            cx,
                        );
                    }
                }
            }
            "escape" => self.cancel_pending(cx),
            "backspace" if self.composer.read(cx).text().is_empty() => self.back_pending(cx),
            _ => {
                if let Some(pending) = self.slash.pending.as_mut() {
                    pending.selected = 0;
                    pending.navigated = false;
                }
                return false;
            }
        }
        cx.notify();
        true
    }

    /// Picks a command from the list: the command's chip goes into the composer.
    pub(super) fn accept_command(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(list) = self.slash.list.take() else {
            return;
        };
        let Some(command) = list.commands.get(index).cloned() else {
            return;
        };
        self.begin_command(command, "", cx);
        window.focus(&self.composer.read(cx).focus_handle(cx), cx);
    }

    pub(super) fn command_index_body(&self) -> Option<Value> {
        self.command_index_value().cloned()
    }

    /// Whether a painted command mention is a link: read from [`Self::refresh_command_mentions`]'s list.
    pub(super) fn command_mention_usable(&self, name: &str, id: u64) -> bool {
        self.command_mentions
            .iter()
            .any(|(known, known_name)| *known == id && known_name == name)
    }

    /// The command mentions of the open channel's loaded messages that are links, worked out again when the messages
    /// or the command index change.
    pub(super) fn refresh_command_mentions(&mut self) {
        let mentions: Vec<(u64, String)> = self
            .channel
            .and_then(|channel| self.stores.messages.get(&channel))
            .into_iter()
            .flatten()
            .filter(|message| message.content.contains("</"))
            .flat_map(|message| dc_markdown::parse(&message.content))
            .flat_map(|block| super::block_spans(&block).to_vec())
            .filter_map(|span| match span.kind {
                dc_markdown::Kind::Command { name, id } => Some((id, name)),
                _ => None,
            })
            .collect();
        self.command_mentions = mentions
            .into_iter()
            .filter(|(id, name)| self.mention_usable_now(name, *id))
            .collect();
    }

    /// Module 990474 `E`: a command mention is a link when the loaded index has its command and the command may be
    /// used here: always in a DM, else with Send Messages and Use Application Commands, never in an archived and
    /// locked thread without Manage Threads. Otherwise it is plain "/name". GAP: the legacy chat input setting, which
    /// also turns it plain, is not kept, and media threads are not told apart; mentions outside the open channel's
    /// messages (search results, pins) stay plain.
    fn mention_usable_now(&self, name: &str, id: u64) -> bool {
        let known = self
            .command_index_value()
            .and_then(|index| index["application_commands"].as_array())
            .is_some_and(|commands| {
                commands
                    .iter()
                    .any(|command| answers_mention(command, name, id))
            });
        if !known {
            return false;
        }
        let Some(guild) = self.current_guild() else {
            return self.channel.is_some();
        };
        let (Some(me), Some(channel)) = (self.stores.me(), self.channel) else {
            return false;
        };
        let can = |permission: u64| match self.current_channel() {
            Some(known) => permissions::can_in_channel(guild, known, me, permission),
            None => permissions::can_in_guild(guild, me, permission),
        };
        let locked = guild
            .threads
            .iter()
            .any(|thread| thread.id == channel && thread.archived && thread.locked);
        !(locked && !can(permissions::MANAGE_THREADS))
            && can(permissions::SEND_MESSAGES)
            && can(USE_APPLICATION_COMMANDS)
    }

    /// A press on a command mention (`C` of module 990474): with a draft in the composer, "Clear message?" first;
    /// then the command's chip, with the mention's sub-command chosen.
    pub(super) fn press_command_mention(
        &mut self,
        name: String,
        id: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.composer.read(cx).text().is_empty() {
            self.use_command_mention(&name, id, window, cx);
        } else {
            self.chat_extra.alert = Some(super::chat_notices::clear_for_command_alert(name, id));
            cx.notify();
        }
    }

    /// The mention's command takes the composer (`Gf` of module 721768 with the command and its section).
    pub(super) fn use_command_mention(
        &mut self,
        name: &str,
        id: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id_text = id.to_string();
        let Some(command) = self
            .all_commands()
            .into_iter()
            .find(|command| command.id == id_text && answers_mention(&command.raw, name, id))
        else {
            return;
        };
        self.begin_command(command, "", cx);
        for word in name.split(' ').skip(1) {
            self.fill_option(json!(word), word.to_owned(), false, cx);
        }
        window.focus(&self.composer.read(cx).focus_handle(cx), cx);
    }

    /// The launcher the composer's Apps button opens.
    pub(super) fn open_launcher(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.slash.launcher.take().is_some() {
            cx.notify();
            return;
        }
        self.request_command_index();
        self.request_launcher_home();
        let search = cx.new(|cx| Editor::new(editor_style(), cx));
        search.update(cx, |editor, _| {
            editor.set_placeholder("Search Apps & Commands".to_owned())
        });
        cx.observe(&search, |_, _, cx| cx.notify()).detach();
        cx.subscribe(&search, |this, _, event, cx| match event {
            EditorEvent::Submit(_) => {
                let query = this
                    .slash
                    .launcher
                    .as_ref()
                    .map(|launcher| launcher.search.read(cx).text().to_owned())
                    .unwrap_or_default();
                if let Some(first) = matching(&this.all_commands(), &query).into_iter().next() {
                    this.slash.launcher = None;
                    this.begin_command(first, "", cx);
                }
            }
            EditorEvent::Cancel => {
                this.slash.launcher = None;
                cx.notify();
            }
            EditorEvent::Edited => {}
        })
        .detach();
        window.focus(&search.read(cx).focus_handle(cx), cx);
        self.slash.launcher = Some(Launcher {
            search,
            pages: Vec::new(),
        });
        cx.notify();
    }
}

const ANSWER: &str = "slash-answer:";

fn group_key(command: &Cmd) -> &str {
    &command.app_id
}

impl Root {
    fn command_icon(&self, command: &Cmd, size: f32) -> AnyElement {
        let picture = command.icon.as_ref().and_then(|hash| {
            self.images
                .get(&format!("app-icon:{}:{hash}", command.app_id))
                .cloned()
        });
        match picture {
            Some(picture) => img(picture)
                .size(px(size))
                .rounded(px(size / 4.))
                .flex_none()
                .into_any_element(),
            None => div()
                .size(px(size))
                .flex_none()
                .rounded(px(size / 4.))
                .bg(color("--white"))
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(size * 0.6))
                .font_weight(FontWeight(700.))
                .text_color(color("--black"))
                .child("/")
                .into_any_element(),
        }
    }

    /// The `/` list: the rail of applications on the left, the commands by application on the right.
    pub(super) fn slash_popup(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let list = self.slash.list.as_ref()?;
        let mut rail: Vec<AnyElement> = Vec::new();
        let mut rows: Vec<AnyElement> = Vec::new();
        let mut last: Option<&str> = None;
        for (index, command) in list.commands.iter().enumerate() {
            if last != Some(group_key(command)) {
                last = Some(group_key(command));
                rail.push(
                    div()
                        .size(px(32.))
                        .mb(px(8.))
                        .child(self.command_icon(command, 32.))
                        .into_any_element(),
                );
                rows.push(
                    div()
                        .h(px(32.))
                        .px(px(8.))
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(self.command_icon(command, 16.))
                        .child(
                            div()
                                .text_size(px(14.))
                                .line_height(px(18.))
                                .font_weight(FontWeight(600.))
                                .text_color(color("--text-default"))
                                .child(command.app_name.clone()),
                        )
                        .into_any_element(),
                );
            }
            let selected = index == list.selected;
            rows.push(
                div()
                    .id(("slash-row", index))
                    .h(px(56.))
                    .px(px(8.))
                    .pt(px(8.))
                    .rounded(px(3.))
                    .cursor_pointer()
                    .when(selected, |row| row.bg(color("--background-mod-subtle")))
                    .hover(|row| row.bg(color("--background-mod-subtle")))
                    .flex()
                    .justify_between()
                    .child(
                        div()
                            .min_w(px(0.))
                            .child(
                                div()
                                    .text_size(px(16.))
                                    .line_height(px(20.))
                                    .font_weight(FontWeight(500.))
                                    .text_color(color("--text-strong"))
                                    .child(format!("/{}", command.display_name())),
                            )
                            .child(
                                div()
                                    .mt(px(4.))
                                    .text_size(px(12.))
                                    .line_height(px(16.))
                                    .text_color(color("--text-muted"))
                                    .overflow_hidden()
                                    .child(command.description.clone()),
                            ),
                    )
                    .child(
                        div()
                            .flex_none()
                            .ml(px(16.))
                            .mt(px(12.))
                            .text_size(px(12.))
                            .line_height(px(16.))
                            .text_color(color("--text-muted"))
                            .child(command.app_name.clone()),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, window, cx| {
                            this.accept_command(index, window, cx);
                            cx.stop_propagation();
                        }),
                    )
                    .into_any_element(),
            );
        }
        Some(
            div()
                .id("slash-popup")
                .absolute()
                .left(px(0.))
                .right(px(8.))
                .bottom(relative(1.))
                .mb(px(8.))
                .max_h(px(LIST_HEIGHT))
                .occlude()
                .rounded(px(5.))
                .overflow_hidden()
                .bg(color("--background-surface-high"))
                .flex()
                .child(
                    div()
                        .w(px(48.))
                        .flex_none()
                        .bg(color("--background-base-lowest"))
                        .p(px(8.))
                        .pt(px(16.))
                        .children(rail),
                )
                .child(
                    div()
                        .id("slash-scroll")
                        .flex_1()
                        .min_w(px(0.))
                        .overflow_y_scroll()
                        .track_scroll(&list.scroll)
                        .py(px(8.))
                        .pl(px(8.))
                        .pr(px(16.))
                        .children(rows),
                )
                .into_any_element(),
        )
    }

    /// The chips in front of the editor: the command, then each option as `name value`.
    pub(super) fn pending_chips(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let pending = self.slash.pending.as_ref()?;
        let chip = |text: String, strong: bool| {
            div()
                .h(px(22.))
                .px(px(6.))
                .mr(px(4.))
                .rounded(px(3.))
                .flex()
                .items_center()
                .text_size(px(14.))
                .when(strong, |chip| {
                    chip.bg(color("--background-mod-strong"))
                        .font_weight(FontWeight(600.))
                        .text_color(color("--text-strong"))
                })
                .when(!strong, |chip| {
                    chip.bg(color("--background-mod-subtle"))
                        .text_color(color("--text-default"))
                })
                .child(text)
        };
        let mut chips =
            vec![chip(format!("/{}", pending.cmd.display_name()), true).into_any_element()];
        for step in &pending.filled {
            if matches!(step.opt.kind, SUB_COMMAND | SUB_COMMAND_GROUP) {
                chips.push(chip(step.opt.name.clone(), true).into_any_element());
                continue;
            }
            if step.value.is_null() {
                continue;
            }
            chips.push(
                div()
                    .flex()
                    .items_center()
                    .child(
                        div()
                            .mr(px(4.))
                            .text_size(px(14.))
                            .text_color(color("--text-muted"))
                            .child(step.opt.name.clone()),
                    )
                    .child(chip(step.shown.clone(), false))
                    .into_any_element(),
            );
        }
        if let Some(opt) = current_option(&pending.cmd, &pending.filled)
            && !matches!(opt.kind, SUB_COMMAND)
        {
            chips.push(
                div()
                    .mr(px(4.))
                    .text_size(px(14.))
                    .text_color(color("--text-muted"))
                    .child(opt.name.clone())
                    .into_any_element(),
            );
        }
        let _ = cx;
        Some(
            div()
                .flex()
                .items_center()
                .h(px(22.))
                .children(chips)
                .into_any_element(),
        )
    }

    /// The list under the chips while an option takes a pick, with the option's description and any notice.
    pub(super) fn option_popup(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let pending = self.slash.pending.as_ref()?;
        let opt = current_option(&pending.cmd, &pending.filled)?;
        let choices = self.option_choices(&opt, self.composer.read(cx).text());
        let hint = if self.slash.notice.is_some() {
            self.slash.notice.clone()
        } else if opt.description.is_empty() {
            None
        } else {
            Some(opt.description.clone())
        };
        if choices.is_empty() && hint.is_none() {
            return None;
        }
        let rows: Vec<AnyElement> = choices
            .into_iter()
            .enumerate()
            .map(|(index, choice)| {
                let selected = index == pending.selected;
                let value = choice.value.clone();
                let shown = choice.label.clone();
                div()
                    .id(("slash-choice", index))
                    .h(px(32.))
                    .px(px(8.))
                    .rounded(px(3.))
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .text_size(px(14.))
                    .text_color(color("--text-default"))
                    .when(selected, |row| row.bg(color("--background-mod-subtle")))
                    .hover(|row| row.bg(color("--background-mod-subtle")))
                    .child(choice.label)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.fill_option(value.clone(), shown.clone(), false, cx);
                            cx.stop_propagation();
                        }),
                    )
                    .into_any_element()
            })
            .collect();
        Some(
            div()
                .id("slash-options")
                .absolute()
                .left(px(0.))
                .right(px(8.))
                .bottom(relative(1.))
                .mb(px(8.))
                .max_h(px(LIST_HEIGHT))
                .occlude()
                .rounded(px(5.))
                .bg(color("--background-surface-high"))
                .p(px(8.))
                .child(
                    div()
                        .h(px(32.))
                        .px(px(8.))
                        .flex()
                        .items_center()
                        .text_size(px(14.))
                        .font_weight(FontWeight(600.))
                        .text_color(color("--text-default"))
                        .child(opt.name.clone()),
                )
                .children(hint.map(|hint| {
                    div()
                        .px(px(8.))
                        .pb(px(8.))
                        .text_size(px(12.))
                        .line_height(px(16.))
                        .text_color(color("--text-muted"))
                        .child(hint)
                }))
                .child(
                    div()
                        .id("slash-options-scroll")
                        .max_h(px(300.))
                        .overflow_y_scroll()
                        .children(rows),
                )
                .into_any_element(),
        )
    }

    /// The Apps button's launcher: a search field, the apps used lately, and the apps with commands here.
    pub(super) fn launcher_popup(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let launcher = self.slash.launcher.as_ref()?;
        if let Some(page) = launcher.pages.last() {
            return Some(self.launcher_layer(self.launcher_page(page, cx), cx));
        }
        let query = launcher.search.read(cx).text().to_owned();
        let commands = matching(&self.all_commands(), &query);
        let mut body: Vec<AnyElement> = Vec::new();
        let heading = |text: &str| {
            div()
                .pt(px(16.))
                .pb(px(8.))
                .text_size(px(16.))
                .line_height(px(20.))
                .font_weight(FontWeight(500.))
                .text_color(color("--text-strong"))
                .child(text.to_owned())
        };
        if query.is_empty() {
            let recent_activities = self
                .launcher_recent_activities(8usize.saturating_sub(self.slash.recents.len()), cx);
            if !self.slash.recents.is_empty() || !recent_activities.is_empty() {
                // `frecentList_OfZRPz`: 48px icons 12px apart, under the section header like every collection.
                body.push(self.launcher_header("Recents".to_owned(), None, cx));
                body.push(
                    div()
                        .mt(px(8.))
                        .mb(px(32.))
                        .flex()
                        .gap(px(12.))
                        .children(self.slash.recents.iter().map(|(app, icon, name)| {
                            let command = Cmd {
                                id: String::new(),
                                name: String::new(),
                                description: String::new(),
                                app_id: app.clone(),
                                app_name: name.clone(),
                                icon: icon.clone(),
                                built_in: None,
                                options: Vec::new(),
                                raw: Value::Null,
                            };
                            self.command_icon(&command, 48.)
                        }))
                        .children(recent_activities)
                        .into_any_element(),
                );
            }
            body.extend(self.launcher_collections(cx));
            let mut seen: Vec<&str> = Vec::new();
            let mut apps: Vec<AnyElement> = Vec::new();
            for command in commands.iter().filter(|command| command.built_in.is_none()) {
                if seen.contains(&command.app_id.as_str()) {
                    continue;
                }
                seen.push(&command.app_id);
                let count = commands
                    .iter()
                    .filter(|other| other.app_id == command.app_id)
                    .count();
                let name = command.app_name.clone();
                let first = commands
                    .iter()
                    .position(|other| other.app_id == command.app_id)
                    .unwrap_or(0);
                let target = commands[first].clone();
                apps.push(
                    div()
                        .id(("launcher-app", apps.len()))
                        .w(px(224.))
                        .h(px(56.))
                        .rounded(px(8.))
                        .bg(color("--background-surface-high"))
                        .p(px(8.))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .cursor_pointer()
                        .child(self.command_icon(command, 40.))
                        .child(
                            div()
                                .min_w(px(0.))
                                .child(
                                    div()
                                        .text_size(px(16.))
                                        .line_height(px(20.))
                                        .font_weight(FontWeight(600.))
                                        .text_color(color("--text-strong"))
                                        .child(name),
                                )
                                .child(
                                    div()
                                        .text_size(px(14.))
                                        .line_height(px(18.))
                                        .text_color(color("--text-muted"))
                                        .child(format!(
                                            "{count} command{}",
                                            if count == 1 { "" } else { "s" }
                                        )),
                                ),
                        )
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.slash.launcher = None;
                            this.composer
                                .update(cx, |composer, _| composer.set_text("/"));
                            window.focus(&this.composer.read(cx).focus_handle(cx), cx);
                            let _ = &target;
                            cx.notify();
                        }))
                        .into_any_element(),
                );
            }
            if !apps.is_empty() {
                body.push(heading("Apps").into_any_element());
                body.push(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(px(8.))
                        .children(apps)
                        .into_any_element(),
                );
            }
        } else {
            for (index, command) in commands.iter().enumerate().take(60) {
                let target = command.clone();
                body.push(
                    div()
                        .id(("launcher-command", index))
                        .h(px(56.))
                        .px(px(8.))
                        .pt(px(8.))
                        .rounded(px(3.))
                        .cursor_pointer()
                        .hover(|row| row.bg(color("--background-mod-subtle")))
                        .child(
                            div()
                                .text_size(px(16.))
                                .line_height(px(20.))
                                .font_weight(FontWeight(500.))
                                .text_color(color("--text-strong"))
                                .child(format!("/{}", command.display_name())),
                        )
                        .child(
                            div()
                                .mt(px(4.))
                                .text_size(px(12.))
                                .line_height(px(16.))
                                .text_color(color("--text-muted"))
                                .child(format!("{} - {}", command.app_name, command.description)),
                        )
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.slash.launcher = None;
                            this.begin_command(target.clone(), "", cx);
                            window.focus(&this.composer.read(cx).focus_handle(cx), cx);
                        }))
                        .into_any_element(),
                );
            }
            if commands.is_empty() {
                body.push(
                    div()
                        .pt(px(24.))
                        .text_size(px(14.))
                        .text_color(color("--text-muted"))
                        .child("No results")
                        .into_any_element(),
                );
            }
        }
        let home = div()
            .size_full()
            .flex()
            .flex_col()
            .child(
                div().p(px(16.)).child(
                    div()
                        .h(px(40.))
                        .px(px(12.))
                        .rounded(px(8.))
                        .bg(gpui::hsla(0., 0., 0., 0.12))
                        .border_1()
                        .border_color(color("--border-focus"))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(icon("search", 16., "--interactive-text-default"))
                        .child(div().flex_1().child(launcher.search.clone())),
                ),
            )
            .child(
                div()
                    .id("launcher-scroll")
                    .flex_1()
                    .overflow_y_scroll()
                    // `scrollbarGutterStable`: the 460px content keeps 8px for the scrollbar beside the 16px pad.
                    .pl(px(16.))
                    .pr(px(24.))
                    .pb(px(16.))
                    .children(body),
            )
            .into_any_element();
        Some(self.launcher_layer(home, cx))
    }

    /// `layer_VVADeK`: the launcher is a layer above the app, the title bar included, that a press outside closes.
    fn launcher_layer(&self, content: AnyElement, cx: &mut Context<Self>) -> AnyElement {
        gpui::deferred(
            div()
                .id("launcher")
                .absolute()
                // The 1px ring is drawn outside the box: the box itself starts one pixel further in.
                .right(px(12.))
                .bottom(px(31.))
                .w(px(500_f32.min((self.viewport.0 - 24.).max(320.))))
                .h(px(680_f32.min((self.viewport.1 - 48.).max(260.))))
                .occlude()
                .rounded(px(8.))
                .overflow_hidden()
                .bg(color("--background-base-lower"))
                // `contentWrapper_Z0Mo0M`: a 1px ring outside the box (a shadow, no border), over `--shadow-high`.
                .shadow(vec![super::shadow_border(), super::shadow_high()])
                .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                    this.slash.launcher = None;
                    cx.notify();
                }))
                .child(content),
        )
        .with_priority(1)
        .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn everything() -> CommandScope {
        CommandScope {
            in_guild: true,
            group_dm: false,
            can_kick: true,
            can_ban: true,
            can_moderate: true,
            can_nick: true,
            can_thread: true,
        }
    }

    fn names(commands: &[Cmd]) -> Vec<&str> {
        commands
            .iter()
            .map(|command| command.name.as_str())
            .collect()
    }

    fn index() -> Value {
        json!({
            "applications": [{"id": "5", "name": "Wordle", "icon": "abc"}],
            "application_commands": [
                {"id": "10", "application_id": "5", "name": "wordle", "type": 1, "version": "99",
                 "description": "Play the official Wordle from New York Times Games", "options": []},
                {"id": "11", "application_id": "5", "name": "poke", "type": 3, "description": "message command"},
                {"id": "12", "application_id": "5", "name": "stats", "type": 1, "description": "x", "options": [
                    {"type": 1, "name": "show", "description": "s", "options": [
                        {"type": 3, "name": "who", "description": "w", "required": true}]},
                    {"type": 1, "name": "reset", "description": "r"}]}
            ]
        })
    }

    #[test]
    fn the_built_ins_follow_the_account_permissions() {
        let all = built_in_commands(everything());
        assert_eq!(
            names(&all),
            [
                "ban",
                "gif",
                "kick",
                "me",
                "msg",
                "nick",
                "shrug",
                "spoiler",
                "tableflip",
                "thread",
                "timeout",
                "unflip"
            ]
        );
        let plain = built_in_commands(CommandScope {
            in_guild: true,
            ..CommandScope::default()
        });
        assert_eq!(
            names(&plain),
            [
                "gif",
                "me",
                "msg",
                "shrug",
                "spoiler",
                "tableflip",
                "unflip"
            ]
        );
        let group = built_in_commands(CommandScope {
            group_dm: true,
            ..CommandScope::default()
        });
        assert!(names(&group).contains(&"leave"));
    }

    #[test]
    fn only_chat_input_commands_of_the_index_are_listed_with_their_app() {
        let commands = index_commands(&index());
        assert_eq!(names(&commands), ["wordle", "stats"]);
        assert_eq!(commands[0].app_name, "Wordle");
        assert_eq!(commands[0].icon.as_deref(), Some("abc"));
    }

    #[test]
    fn apps_come_first_the_built_ins_last_and_prefixes_beat_substrings() {
        let mut commands = index_commands(&index());
        commands.extend(built_in_commands(everything()));
        let all = matching(&commands, "");
        assert_eq!(all.first().unwrap().name, "stats");
        assert_eq!(all.last().unwrap().name, "unflip");
        let found = matching(&commands, "me");
        assert_eq!(names(&found)[0], "me");
        assert!(names(&found).iter().position(|n| *n == "timeout") > Some(0));
        let by_app = matching(&commands, "wordl");
        assert_eq!(names(&by_app), ["wordle", "stats"]);
    }

    #[test]
    fn text_built_ins_compose_the_official_message() {
        assert_eq!(
            text_content(Builtin::Shrug, "hi").unwrap(),
            "hi ¯\\_(ツ)_/¯"
        );
        assert_eq!(text_content(Builtin::Shrug, "").unwrap(), "¯\\_(ツ)_/¯");
        assert_eq!(text_content(Builtin::Me, "waves").unwrap(), "_waves_");
        assert_eq!(text_content(Builtin::Spoiler, "x").unwrap(), "||x||");
        assert_eq!(
            text_content(Builtin::Tableflip, "").unwrap(),
            "(╯°□°)╯︵ ┻━┻"
        );
        assert!(text_content(Builtin::Kick, "x").is_none());
    }

    #[test]
    fn typed_values_become_the_option_types() {
        let integer = Opt::new("n", INTEGER, "", true);
        assert_eq!(parse_value(&integer, " 7 ").unwrap().0, json!(7));
        assert!(parse_value(&integer, "x").is_err());
        let mut text = Opt::new("s", STRING, "", true);
        text.max_length = Some(3);
        assert!(parse_value(&text, "abcd").is_err());
        assert_eq!(parse_value(&text, "abc").unwrap().0, json!("abc"));
    }

    #[test]
    fn sub_commands_are_chosen_first_and_nest_their_options() {
        let commands = index_commands(&index());
        let stats = commands[1].clone();
        let first = current_option(&stats, &[]).unwrap();
        assert_eq!(first.choices.len(), 2);
        let show = stats.options[0].clone();
        let mut filled = vec![Filled {
            opt: show,
            value: json!("show"),
            shown: "show".to_owned(),
        }];
        assert_eq!(current_option(&stats, &filled).unwrap().name, "who");
        assert!(missing_required(&stats, &filled).is_some());
        filled.push(Filled {
            opt: Opt::new("who", STRING, "", true),
            value: json!("me"),
            shown: "me".to_owned(),
        });
        assert!(missing_required(&stats, &filled).is_none());
        assert_eq!(
            nested_options(&filled),
            vec![
                json!({"type": 1, "name": "show", "options": [{"type": 3, "name": "who", "value": "me"}]})
            ]
        );
    }

    /// Module 990474: a mention answers to the command with its id and name, and to its sub-command path.
    #[test]
    fn a_command_mention_names_the_command_and_its_sub_commands() {
        let command = json!({"id": "7", "name": "role", "type": 1, "options": [
            {"name": "add", "type": 1, "options": [{"name": "who", "type": 6}]},
            {"name": "admin", "type": 2, "options": [{"name": "grant", "type": 1}]}
        ]});
        assert!(answers_mention(&command, "role", 7));
        assert!(answers_mention(&command, "role add", 7));
        assert!(answers_mention(&command, "role admin grant", 7));
        assert!(!answers_mention(&command, "role add who", 7));
        assert!(!answers_mention(&command, "role remove", 7));
        assert!(!answers_mention(&command, "role", 8));
        assert!(!answers_mention(&command, "rolex", 7));
        let user_command = json!({"id": "7", "name": "role", "type": 2});
        assert!(!answers_mention(&user_command, "role", 7));
    }

    #[test]
    fn the_interaction_has_the_official_body() {
        let commands = index_commands(&index());
        let body = interaction_body(&commands[0], &[], Some(1), 2, "sess", "nonce");
        assert_eq!(body["type"], 2);
        assert_eq!(body["application_id"], "5");
        assert_eq!(body["guild_id"], "1");
        assert_eq!(body["channel_id"], "2");
        assert_eq!(body["session_id"], "sess");
        assert_eq!(body["data"]["id"], "10");
        assert_eq!(body["data"]["version"], "99");
        assert_eq!(body["data"]["type"], 1);
        assert_eq!(body["data"]["options"], json!([]));
        assert_eq!(body["data"]["application_command"]["name"], "wordle");
        assert_eq!(body["analytics_location"], "slash_ui");
    }

    #[test]
    fn tab_or_arrows_take_the_highlighted_choice_of_an_empty_optional_option() {
        let cleanup = Opt::from_value(&json!({
            "name": "cleanup",
            "description": "Also delete roles",
            "type": BOOLEAN,
            "required": false
        }));
        // Its true / false list is on screen: Tab takes the highlighted choice.
        assert!(!skips_option(&cleanup, "", true, true, false));
        // Enter alone leaves the empty option out, so the command can be sent; after the arrows it takes the choice.
        assert!(skips_option(&cleanup, "", true, false, false));
        assert!(!skips_option(&cleanup, "", true, false, true));
        // No list: an empty optional option is skipped by either key.
        assert!(skips_option(&cleanup, "", false, true, true));
        // A required option is never skipped; typed text is taken as before.
        let required = Opt::from_value(&json!({
            "name": "name", "description": "d", "type": BOOLEAN, "required": true
        }));
        assert!(!skips_option(&required, "", true, false, false));
        assert!(!skips_option(&cleanup, "tr", true, false, false));
    }

    #[test]
    fn optional_choice_or_entity_option_skips_when_empty_and_from_value_reads_extras() {
        let opt = Opt::from_value(&json!({
            "name": "target",
            "description": "pick",
            "type": CHANNEL,
            "required": false,
            "channel_types": [0, 5],
            "autocomplete": true,
            "choices": [{"name": "First", "value": "1"}]
        }));
        assert_eq!(opt.channel_types, vec![0, 5]);
        assert!(opt.autocomplete);
        assert!(should_skip_optional(&opt, ""));
        assert!(should_skip_optional(&opt, "   "));
        assert!(!should_skip_optional(&opt, "general"));
        let required = Opt::new("req", BOOLEAN, "", true);
        assert!(!should_skip_optional(&required, ""));
    }

    #[test]
    fn channel_choices_respect_channel_types_and_view_permission() {
        let mut stores = dc_state::Stores::default();
        stores.dispatch(
            "READY",
            &json!({
                "user": {"id": "10", "username": "me"},
                "guilds": [{
                    "id": "1",
                    "name": "g",
                    "owner_id": "99",
                    "roles": [{"id": "1", "name": "@everyone", "permissions": (permissions::VIEW_CHANNEL).to_string()}],
                    "members": [{"user": {"id": "10", "username": "me"}, "roles": []}],
                    "channels": [
                        {"id": "100", "name": "general", "type": 0, "position": 1},
                        {"id": "101", "name": "voice-chat", "type": 2, "position": 2},
                        {"id": "102", "name": "hidden", "type": 0, "position": 3, "permission_overwrites": [
                            {"id": "1", "type": 0, "allow": "0", "deny": (permissions::VIEW_CHANNEL).to_string()}
                        ]},
                        {"id": "103", "name": "group-cat", "type": 4, "position": 0}
                    ]
                }]
            }),
        );
        let guild = stores.guild(1).unwrap();
        let mut opt_any = Opt::new("ch", CHANNEL, "", false);
        let list_any = filter_channel_choices(guild, stores.me(), &opt_any, "");
        assert_eq!(
            list_any.iter().map(|c| c.label.as_str()).collect::<Vec<_>>(),
            vec!["general", "voice-chat"]
        );
        opt_any.channel_types = vec![2];
        let list_voice = filter_channel_choices(guild, stores.me(), &opt_any, "");
        assert_eq!(
            list_voice.iter().map(|c| c.label.as_str()).collect::<Vec<_>>(),
            vec!["voice-chat"]
        );
    }

    #[test]
    fn autocomplete_payload_and_response_parse_correctly() {
        let sub = Opt::new("sub", SUB_COMMAND, "", true);
        let filled = vec![
            Filled {
                opt: sub,
                value: json!("sub"),
                shown: "sub".to_owned(),
            },
            Filled {
                opt: Opt::new("mode", STRING, "", false),
                value: Value::Null,
                shown: String::new(),
            },
        ];
        let focused = Opt::new("query", STRING, "", true);
        assert_eq!(
            autocomplete_options(&filled, &focused, "hel"),
            vec![json!({
                "type": SUB_COMMAND,
                "name": "sub",
                "options": [{"type": STRING, "name": "query", "value": "hel", "focused": true}]
            })]
        );
        let parsed = parse_autocomplete_choices(
            &[
                json!({"name": "raw", "name_localized": "Localized", "value": "42"}),
                json!({"name": "two", "value": "7"}),
            ],
            INTEGER,
        );
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].label, "Localized");
        assert_eq!(parsed[0].value, json!(42));
        assert_eq!(parsed[1].label, "two");
        assert_eq!(parsed[1].value, json!(7));
    }

    #[test]
    fn index_commands_normalize_permissions_localizations_and_defaults_per_module_264322() {
        let index = json!({
            "applications": [{"id": "55", "name": "Bot"}],
            "application_commands": [{
                "id": "100",
                "application_id": "55",
                "guild_id": "777",
                "version": "200",
                "type": 1,
                "name": "hj\u{00e6}lp",
                "name_default": "help",
                "description": "Vis hj\u{00e6}lp",
                "description_default": "Show help",
                "permissions": {
                    "user": true,
                    "channels": {"300": false},
                    "roles": {"400": true}
                },
                "options": [{
                    "type": 3,
                    "name": "emne",
                    "name_default": "topic",
                    "description": "V\u{00e6}lg emne",
                    "description_default": "Pick topic",
                    "required": true,
                    "choices": [{
                        "name": "Generel",
                        "name_default": "General",
                        "value": "general"
                    }]
                }]
            }, {
                "id": "101",
                "application_id": "55",
                "version": "201",
                "type": 1,
                "name": "ping",
                "description": "Pong!",
                "permissions": null
            }]
        });
        let commands = index_commands_for(&index, Some(999));
        let help = &commands[0];
        assert_eq!(help.name, "help");
        assert_eq!(help.display_name(), "hj\u{00e6}lp");
        assert_eq!(help.description, "Vis hj\u{00e6}lp");
        assert_eq!(help.options[0].name, "topic");
        assert_eq!(help.options[0].choices[0].0, "Generel");
        assert_eq!(help.raw["name"], "help");
        assert_eq!(help.raw["name_localized"], "hj\u{00e6}lp");
        assert_eq!(help.raw["description"], "Show help");
        assert_eq!(help.raw["description_localized"], "Vis hj\u{00e6}lp");
        assert_eq!(help.raw["options"][0]["name"], "topic");
        assert_eq!(help.raw["options"][0]["name_localized"], "emne");
        assert_eq!(help.raw["options"][0]["choices"][0]["name"], "General");
        assert_eq!(
            help.raw["options"][0]["choices"][0]["name_localized"],
            "Generel"
        );
        assert_eq!(
            help.raw["permissions"],
            json!([
                {"type": 2, "id": "999", "permission": true},
                {"type": 3, "id": "300", "permission": false},
                {"type": 1, "id": "400", "permission": true},
            ])
        );
        // Searching matches both localized and canonical names.
        assert_eq!(matching(&commands, "hj\u{00e6}").len(), 1);
        assert_eq!(matching(&commands, "help").len(), 1);
        // Guild-scoped command includes data.guild_id and canonical option names.
        let filled = vec![Filled {
            opt: help.options[0].clone(),
            value: json!("general"),
            shown: "Generel".to_owned(),
        }];
        let body = interaction_body(help, &filled, Some(777), 888, "sess", "nonce");
        assert_eq!(body["guild_id"], "777");
        assert_eq!(body["data"]["guild_id"], "777");
        assert_eq!(body["data"]["name"], "help");
        assert_eq!(body["data"]["options"][0]["name"], "topic");
        assert!(body["data"]["application_command"]["permissions"].is_array());
        // DM command omits top-level guild_id (never null), omits data.guild_id for global commands,
        // removes null permissions, and defaults options to [].
        let ping = &commands[1];
        assert_eq!(ping.raw["options"], json!([]));
        assert!(ping.raw.get("permissions").is_none());
        let dm_body = interaction_body(ping, &[], None, 888, "sess", "nonce");
        assert!(dm_body.get("guild_id").is_none());
        assert!(dm_body["data"].get("guild_id").is_none());
        // Autocomplete includes application_command, guild_id on guild commands, and omits top-level guild_id in DMs.
        let ac_dm = autocomplete_body(ping, vec![], None, 888, "sess", "n2");
        assert!(ac_dm.get("guild_id").is_none());
        assert_eq!(ac_dm["data"]["application_command"]["name"], "ping");
        let ac_guild = autocomplete_body(help, vec![], Some(777), 888, "sess", "n3");
        assert_eq!(ac_guild["guild_id"], "777");
        assert_eq!(ac_guild["data"]["guild_id"], "777");
        assert_eq!(ac_guild["data"]["application_command"]["name"], "help");
        // Re-normalizing an already-normalized command is idempotent.
        assert_eq!(normalize_index_command(&help.raw, Some(999)), help.raw);
    }

    #[test]
    fn subcommand_option_sharing_parent_subcommand_name_is_not_skipped() {
        let index = json!({
            "applications": [{"id": "5", "name": "Tags"}],
            "application_commands": [{
                "id": "10",
                "application_id": "5",
                "version": "1",
                "type": 1,
                "name": "tag",
                "description": "Manage tags",
                "options": [{
                    "type": 1,
                    "name": "tag",
                    "description": "Show a tag",
                    "options": [{
                        "type": 3,
                        "name": "tag",
                        "description": "Tag name",
                        "required": true
                    }]
                }]
            }]
        });
        let cmd = &index_commands(&index)[0];
        let filled = vec![Filled {
            opt: cmd.options[0].clone(),
            value: json!("tag"),
            shown: "tag".to_owned(),
        }];
        assert_eq!(current_option(cmd, &filled).unwrap().name, "tag");
        assert!(missing_required(cmd, &filled).is_some());
    }
}
