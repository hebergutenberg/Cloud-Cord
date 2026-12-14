//! ShowMeYourName core formatting, template parsing, color resolution, and custom nickname store
//! (Vencord/Equicord `src/plugins/showMeYourName`, GPL-3.0-or-later).

use serde_json::Value;
use std::collections::{BTreeMap, HashSet};
use std::sync::{LazyLock, Mutex};

const STORE_KEY: &str = "plugin-show-me-your-name";
pub const DEFAULT_TEMPLATE: &str = "{custom, friend, nick} [{display}] (@{user})";
pub const DEFAULT_COLOR: &str = "Role-25";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NameKey {
    Custom,
    Friend,
    Nick,
    Display,
    User,
}

impl NameKey {
    pub fn parse(token: &str) -> Option<Self> {
        match token.trim() {
            "custom" => Some(Self::Custom),
            "friend" => Some(Self::Friend),
            "nick" => Some(Self::Nick),
            "display" => Some(Self::Display),
            "user" => Some(Self::User),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TemplateItem {
    pub prefix: String,
    pub suffix: String,
    pub keys: Vec<NameKey>,
}

#[derive(Clone, Debug)]
pub struct NameInputs<'a> {
    pub username: Option<&'a str>,
    pub discriminator: Option<&'a str>,
    pub is_bot: bool,
    pub display: Option<&'a str>,
    pub nick: Option<&'a str>,
    pub friend: Option<&'a str>,
    pub custom: Option<&'a str>,
    pub in_guild: bool,
    pub streamer_mode: bool,
}

#[derive(Clone, Debug)]
pub struct FormatOptions<'a> {
    pub template: &'a str,
    pub separator: &'a str,
    pub remove_duplicates: bool,
    pub discriminators: bool,
    pub truncate_all_in_streamer_mode: bool,
    pub friend_only_in_dms: bool,
    pub custom_only_in_dms: bool,
}

impl<'a> Default for FormatOptions<'a> {
    fn default() -> Self {
        Self {
            template: DEFAULT_TEMPLATE,
            separator: " ",
            remove_duplicates: true,
            discriminators: true,
            truncate_all_in_streamer_mode: true,
            friend_only_in_dms: false,
            custom_only_in_dms: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedPart {
    pub prefix: String,
    pub text: String,
    pub suffix: String,
    pub key: NameKey,
    pub is_primary: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FormattedName {
    pub parts: Vec<ResolvedPart>,
    pub plain: String,
    pub primary: Option<String>,
}

fn store() -> &'static Mutex<BTreeMap<String, String>> {
    static CACHE: LazyLock<Mutex<BTreeMap<String, String>>> = LazyLock::new(|| {
        let initial = crate::storage::get(STORE_KEY)
            .and_then(|value| parse_nicknames_value(&value))
            .unwrap_or_default();
        Mutex::new(initial)
    });
    &CACHE
}

fn parse_nicknames_value(value: &Value) -> Option<BTreeMap<String, String>> {
    let obj = value.as_object()?;
    let mut out = BTreeMap::new();
    for (id, name) in obj {
        if let Some(text) = name.as_str().map(str::trim).filter(|s| !s.is_empty()) {
            out.insert(id.clone(), text.to_owned());
        }
    }
    Some(out)
}

fn persist(map: &BTreeMap<String, String>) {
    let value = serde_json::to_value(map).unwrap_or_else(|_| Value::Object(Default::default()));
    crate::storage::set(STORE_KEY, value);
}

pub fn custom_nickname(user_id: u64) -> Option<String> {
    let key = user_id.to_string();
    store().lock().ok().and_then(|m| m.get(&key).cloned())
}

pub fn all_custom_nicknames() -> Vec<(String, String)> {
    store()
        .lock()
        .map(|m| m.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
        .unwrap_or_default()
}

pub fn set_custom_nickname(user_id: u64, nickname: &str) {
    let key = user_id.to_string();
    let trimmed = nickname.trim();
    if let Ok(mut guard) = store().lock() {
        if trimmed.is_empty() {
            guard.remove(&key);
        } else {
            guard.insert(key, trimmed.to_owned());
        }
        persist(&guard);
    }
}

pub fn remove_custom_nickname(user_id: &str) {
    if let Ok(mut guard) = store().lock() {
        guard.remove(user_id);
        persist(&guard);
    }
}

/// Splits a template string on whitespace outside `{...}` groups.
pub fn split_template(template: &str) -> Vec<String> {
    let mut items = Vec::new();
    let mut current = String::new();
    let mut depth = 0usize;
    for ch in template.trim().chars() {
        match ch {
            '{' => {
                depth += 1;
                current.push(ch);
            }
            '}' => {
                depth = depth.saturating_sub(1);
                current.push(ch);
            }
            c if c.is_whitespace() && depth == 0 => {
                if !current.is_empty() {
                    items.push(std::mem::take(&mut current));
                }
            }
            _ => current.push(ch),
        }
    }
    if !current.is_empty() {
        items.push(current);
    }
    items
}

fn parse_template_item(entry: &str) -> Option<TemplateItem> {
    let open = entry.find('{')?;
    let close = entry[open..].find('}').map(|rel| open + rel)?;
    let prefix = entry[..open].trim().to_owned();
    let suffix = entry[close + 1..].trim().to_owned();
    if prefix.chars().count() > 3 || suffix.chars().count() > 3 {
        return None;
    }
    let body = &entry[open + 1..close];
    let mut keys = Vec::new();
    for raw in body.split(',') {
        let key = NameKey::parse(raw)?;
        keys.push(key);
    }
    if keys.is_empty() || keys.len() > 5 {
        return None;
    }
    Some(TemplateItem {
        prefix,
        suffix,
        keys,
    })
}

pub fn parse_template(template: &str) -> Option<Vec<TemplateItem>> {
    let raw_items = split_template(template);
    if raw_items.is_empty() || raw_items.len() > 4 {
        return None;
    }
    raw_items
        .into_iter()
        .map(|entry| parse_template_item(&entry))
        .collect()
}

fn truncate_streamer(name: &str) -> String {
    match name.chars().next() {
        Some(first) => format!("{first}..."),
        None => String::new(),
    }
}

fn should_truncate(name: &str, username: Option<&str>, opts: &FormatOptions<'_>) -> bool {
    opts.truncate_all_in_streamer_mode || username.is_some_and(|u| name.eq_ignore_ascii_case(u))
}

fn resolve_key(key: NameKey, inputs: &NameInputs<'_>, opts: &FormatOptions<'_>) -> Option<String> {
    let streamer = inputs.streamer_mode;
    match key {
        NameKey::User => {
            let u = inputs.username.filter(|s| !s.is_empty())?;
            if streamer {
                Some(truncate_streamer(u))
            } else if opts.discriminators
                && inputs.is_bot
                && let Some(disc) = inputs.discriminator
                && disc.parse::<u32>().is_ok_and(|n| n != 0)
            {
                Some(format!("{u}#{disc}"))
            } else {
                Some(u.to_owned())
            }
        }
        NameKey::Display => {
            let d = inputs.display.filter(|s| !s.is_empty())?;
            if streamer && should_truncate(d, inputs.username, opts) {
                Some(truncate_streamer(d))
            } else {
                Some(d.to_owned())
            }
        }
        NameKey::Nick => {
            let n = inputs.nick.filter(|s| !s.is_empty())?;
            if streamer && should_truncate(n, inputs.username, opts) {
                Some(truncate_streamer(n))
            } else {
                Some(n.to_owned())
            }
        }
        NameKey::Friend => {
            if inputs.in_guild && opts.friend_only_in_dms {
                return None;
            }
            let f = inputs.friend.filter(|s| !s.is_empty())?;
            if streamer && should_truncate(f, inputs.username, opts) {
                Some(truncate_streamer(f))
            } else {
                Some(f.to_owned())
            }
        }
        NameKey::Custom => {
            if inputs.in_guild && opts.custom_only_in_dms {
                return None;
            }
            let c = inputs.custom.filter(|s| !s.is_empty())?;
            if streamer && should_truncate(c, inputs.username, opts) {
                Some(truncate_streamer(c))
            } else {
                Some(c.to_owned())
            }
        }
    }
}

/// Formats names according to template rules, fallbacks, duplicate removal, and separator.
pub fn format_names(inputs: &NameInputs<'_>, opts: &FormatOptions<'_>) -> FormattedName {
    let items = parse_template(opts.template)
        .or_else(|| parse_template(DEFAULT_TEMPLATE))
        .unwrap_or_default();
    let mut seen: HashSet<String> = HashSet::new();
    let mut parts: Vec<ResolvedPart> = Vec::new();
    for item in items {
        for key in item.keys {
            let Some(text) = resolve_key(key, inputs, opts) else {
                continue;
            };
            let normalized = text.to_lowercase();
            if opts.remove_duplicates && seen.contains(&normalized) {
                continue;
            }
            seen.insert(normalized);
            let is_primary = parts.is_empty();
            parts.push(ResolvedPart {
                prefix: item.prefix,
                text,
                suffix: item.suffix,
                key,
                is_primary,
            });
            break;
        }
    }
    let sep = if opts.separator.is_empty() {
        " "
    } else {
        opts.separator
    };
    let primary = parts.first().map(|p| p.text.clone());
    let plain = parts
        .iter()
        .map(|p| format!("{}{}{}", p.prefix, p.text, p.suffix))
        .collect::<Vec<_>>()
        .join(sep);
    FormattedName {
        parts,
        plain,
        primary,
    }
}

/// Adjusts an RGB color's brightness by `percent` (positive brightens toward white, negative darkens).
pub fn adjust_brightness(rgb: u32, percent: i32) -> u32 {
    let clamped = percent.clamp(-100, 100) as f32 / 100.0;
    let shift = |channel: u32| -> u32 {
        let c = (channel & 0xFF) as f32;
        let next = if clamped >= 0.0 {
            c + (255.0 - c) * clamped
        } else {
            c * (1.0 + clamped)
        };
        (next.round().clamp(0.0, 255.0)) as u32
    };
    let r = shift(rgb >> 16);
    let g = shift(rgb >> 8);
    let b = shift(rgb);
    (r << 16) | (g << 8) | b
}

/// Parses `"Role"`, `"Role+15"`, `"Role-25"`, or `#RGB`/`#RRGGBB` into an optional concrete RGB color.
pub fn resolve_color(setting: &str, role_rgb: Option<u32>, default_rgb: u32) -> u32 {
    let trimmed = setting.trim();
    if trimmed.is_empty() {
        return default_rgb;
    }
    let lower = trimmed.to_ascii_lowercase();
    if let Some(rest) = lower.strip_prefix("role") {
        let base = role_rgb.unwrap_or(default_rgb);
        let rest = rest.trim();
        if rest.is_empty() {
            return base;
        }
        if let Ok(pct) = rest.parse::<i32>() {
            return adjust_brightness(base, pct);
        }
        return base;
    }
    if let Some(hex) = trimmed.strip_prefix('#') {
        if hex.len() == 6
            && let Ok(v) = u32::from_str_radix(hex, 16)
        {
            return v;
        }
        if hex.len() == 3
            && let Ok(v) = u32::from_str_radix(hex, 16)
        {
            let r = (v >> 8) & 0xF;
            let g = (v >> 4) & 0xF;
            let b = v & 0xF;
            return ((r * 17) << 16) | ((g * 17) << 8) | (b * 17);
        }
    }
    default_rgb
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn template_fallbacks_and_deduplication_match_upstream() {
        let inputs = NameInputs {
            username: Some("alex"),
            discriminator: None,
            is_bot: false,
            display: Some("Alex"),
            nick: Some("Mod Alex"),
            friend: None,
            custom: None,
            in_guild: true,
            streamer_mode: false,
        };
        let formatted = format_names(&inputs, &FormatOptions::default());
        assert_eq!(formatted.primary.as_deref(), Some("Mod Alex"));
        assert_eq!(formatted.plain, "Mod Alex [Alex]");
    }

    #[test]
    fn template_keeps_username_when_distinct() {
        let inputs = NameInputs {
            username: Some("alex_dev"),
            discriminator: Some("1234"),
            is_bot: true,
            display: Some("Helper"),
            nick: None,
            friend: Some("Bestie"),
            custom: Some("CustomMe"),
            in_guild: false,
            streamer_mode: false,
        };
        let formatted = format_names(&inputs, &FormatOptions::default());
        assert_eq!(formatted.primary.as_deref(), Some("CustomMe"));
        assert_eq!(formatted.plain, "CustomMe [Helper] (@alex_dev#1234)");
    }

    #[test]
    fn role_color_brightness_adjusts_cleanly() {
        assert_eq!(resolve_color("Role", Some(0x804020), 0xFFFFFF), 0x804020);
        assert_eq!(resolve_color("Role-50", Some(0x804020), 0xFFFFFF), 0x402010);
        assert_eq!(resolve_color("#3aF", Some(0), 0xFFFFFF), 0x33AAFF);
        assert_eq!(resolve_color("#123456", Some(0), 0xFFFFFF), 0x123456);
    }

    #[test]
    fn nickname_snapshot_roundtrip_drops_blanks() {
        let val = serde_json::json!({
            "10": "Alice",
            "20": "   ",
            "30": "  Bob "
        });
        let map = parse_nicknames_value(&val).unwrap();
        assert_eq!(map.get("10").map(String::as_str), Some("Alice"));
        assert!(!map.contains_key("20"));
        assert_eq!(map.get("30").map(String::as_str), Some("Bob"));
    }
}
