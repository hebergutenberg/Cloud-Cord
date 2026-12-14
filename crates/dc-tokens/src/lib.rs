//! Design tokens of the pinned build, resolved per theme by `tools/dump-tokens.mjs`.

mod emoji;
mod generated;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Theme {
    Dark,
    Light,
    Darker,
    Midnight,
}

impl Theme {
    fn table(self) -> &'static [(&'static str, u32)] {
        match self {
            Self::Dark => generated::DARK,
            Self::Light => generated::LIGHT,
            Self::Darker => generated::DARKER,
            Self::Midnight => generated::MIDNIGHT,
        }
    }

    /// Whether the palette has a token of this name (`color` falls back to transparent for one it has not).
    pub fn has(self, name: &str) -> bool {
        self.get(name).is_some()
    }

    /// `0xRRGGBBAA` of a token, if the palette has it.
    pub fn get(self, name: &str) -> Option<u32> {
        let table = self.table();
        let index = table.binary_search_by(|(key, _)| (*key).cmp(name)).ok()?;
        Some(table[index].1)
    }

    /// `0xRRGGBBAA` of a token. Unknown names are a programming error: they come from code, not from data, so a
    /// debug build stops on one. A release build warns once per name and draws it transparent, as CSS draws a
    /// background or border whose `var()` does not resolve, instead of taking the client down.
    pub fn color(self, name: &str) -> u32 {
        self.get(name).unwrap_or_else(|| {
            debug_assert!(false, "unknown design token {name}");
            unknown(name)
        })
    }
}

/// What an unknown token resolves to outside debug builds.
pub const UNKNOWN_TOKEN: u32 = 0x0000_0000;

/// The colour of an unknown token, warned about the first time the name is asked for.
fn unknown(name: &str) -> u32 {
    if first_unknown(name) {
        tracing::warn!(token = name, "unknown design token, drawn transparent");
    }
    UNKNOWN_TOKEN
}

fn first_unknown(name: &str) -> bool {
    use std::collections::HashSet;
    use std::sync::{Mutex, OnceLock};
    static WARNED: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    WARNED
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .insert(name.to_owned())
}

pub mod emoji_data;

/// A unicode emoji by any of its names (`nameToEmoji`).
pub fn emoji_by_name(name: &str) -> Option<&'static emoji_data::Emoji> {
    let index = emoji_data::NAMES
        .binary_search_by(|(known, _)| (*known).cmp(name))
        .ok()?;
    emoji_data::EMOJIS.get(usize::from(emoji_data::NAMES[index].1))
}

/// Drawn as text, never as a picture (`V` of module 673375).
const TEXT_ONLY_EMOJI: [&str; 6] = [
    "\u{2122}",
    "\u{2122}\u{fe0f}",
    "\u{a9}",
    "\u{a9}\u{fe0f}",
    "\u{ae}",
    "\u{ae}\u{fe0f}",
];

/// The asset file name of a unicode emoji (`getURL` of module 673375): without a zero width joiner the first
/// variation selector is dropped, a joined sequence is looked up as it is, and the code points are joined as lower
/// case hex with `-`. ™, © and ® have none.
fn emoji_asset_key(text: &str) -> Option<String> {
    if TEXT_ONLY_EMOJI.contains(&text) {
        return None;
    }
    let text = if text.contains('\u{200d}') {
        std::borrow::Cow::Borrowed(text)
    } else {
        std::borrow::Cow::Owned(text.replacen('\u{fe0f}', "", 1))
    };
    let codepoints: Vec<String> = text
        .chars()
        .map(|character| format!("{:x}", u32::from(character)))
        .collect();
    Some(codepoints.join("-"))
}

/// The asset file of a unicode emoji, by `emoji_asset_key`.
pub fn emoji_file(text: &str) -> Option<&'static str> {
    let key = emoji_asset_key(text)?;
    let index = emoji::EMOJI_FILES
        .binary_search_by(|(known, _)| (*known).cmp(key.as_str()))
        .ok()?;
    Some(emoji::EMOJI_FILES[index].1)
}

/// Whether `character` can begin an emoji of the table: the leading code points of `emoji::EMOJI_FILES` (checked
/// by a test) fall in these ranges.
fn may_begin_emoji(character: char) -> bool {
    matches!(
        u32::from(character),
        0xA9 | 0xAE | 0x203C..=0x3299 | 0xE50A | 0x1F000..=0x1FAFF
    )
}

/// The longest emoji at the start of `text`, with its length in bytes, a trailing variation selector included.
pub fn emoji_prefix(text: &str) -> Option<usize> {
    let first = text.chars().next()?;
    if first.is_ascii() && !matches!(first, '#' | '*' | '0'..='9') {
        return None;
    }
    // Every emoji of the table begins in one of these: anything else (accented letters, CJK, Hangul) is text, without
    // the lookups below.
    if !first.is_ascii() && !may_begin_emoji(first) {
        return None;
    }
    let mut best = None;
    for (index, character) in text.char_indices().take(12) {
        let end = index + character.len_utf8();
        if emoji_file(&text[..end]).is_some() {
            best = Some(end);
        }
    }
    best.filter(|_| !first.is_ascii())
}

#[cfg(test)]
mod tests {
    use super::{
        Theme, UNKNOWN_TOKEN, emoji_asset_key, emoji_file, emoji_prefix, first_unknown, unknown,
    };

    /// The release path of `color` for a name no palette has: transparent, and warned about only the first time.
    #[test]
    fn an_unknown_token_falls_back_to_transparent_and_warns_once() {
        assert_eq!(Theme::Dark.get("--bg-brand"), None);
        assert_eq!(unknown("--bg-brand"), UNKNOWN_TOKEN);
        assert_eq!(unknown("--bg-brand"), UNKNOWN_TOKEN);
        assert!(!first_unknown("--bg-brand"));
        assert!(first_unknown("--border-faint-test-only"));
        assert!(!first_unknown("--border-faint-test-only"));
    }

    #[test]
    fn get_and_color_agree_on_a_known_token() {
        let value = Theme::Light.get("--text-default").unwrap();
        assert_eq!(Theme::Light.color("--text-default"), value);
    }

    #[test]
    fn emoji_names_resolve() {
        assert!(
            super::emoji_data::NAMES
                .windows(2)
                .all(|pair| pair[0].0 < pair[1].0)
        );
        assert_eq!(
            super::emoji_by_name("joy").map(|emoji| emoji.surrogates),
            Some("\u{1f602}")
        );
        assert_eq!(
            super::emoji_by_name("+1").map(|emoji| emoji.names[0]),
            Some("thumbsup")
        );
        assert!(super::emoji_by_name("not_an_emoji").is_none());
    }

    #[test]
    fn every_emoji_begins_where_the_quick_check_looks() {
        for (key, _) in super::emoji::EMOJI_FILES {
            let first = u32::from_str_radix(key.split('-').next().unwrap(), 16).unwrap();
            let first = char::from_u32(first).unwrap();
            assert!(first.is_ascii() || super::may_begin_emoji(first), "{key}");
        }
        assert_eq!(emoji_prefix("\u{4e2d}\u{6587}"), None);
        assert_eq!(emoji_prefix("\u{e9}t\u{e9}"), None);
    }

    #[test]
    fn emoji_prefix_takes_the_longest_sequence() {
        assert_eq!(emoji_prefix("\u{1f600} hi"), Some(4));
        assert_eq!(emoji_prefix("\u{2764}\u{fe0f}x"), Some(6));
        assert_eq!(emoji_prefix("plain"), None);
        assert_eq!(emoji_prefix("\u{e7}\u{131}\u{11f}"), None);
    }

    #[test]
    fn emoji_map_to_the_captured_assets() {
        assert_eq!(emoji_file("\u{1f44d}"), Some("a4faf6864a96a042.svg"));
        assert_eq!(emoji_file("\u{1f525}"), Some("a7bd71d6389d0dfe.svg"));
        assert_eq!(emoji_file("not an emoji"), None);
    }

    #[test]
    fn a_lone_emoji_drops_its_first_variation_selector() {
        assert_eq!(emoji_file("\u{2764}\u{fe0f}"), emoji_file("\u{2764}"));
        assert_eq!(emoji_asset_key("\u{2764}\u{fe0f}").as_deref(), Some("2764"));
        assert_eq!(
            emoji_asset_key("\u{2764}\u{fe0f}\u{fe0f}").as_deref(),
            Some("2764-fe0f")
        );
    }

    /// Every emoji of the data table, each skin tone variant included, has a picture except the text-only ones.
    #[test]
    fn every_emoji_of_the_table_has_an_asset() {
        let mut text_only = Vec::new();
        let mut missing = Vec::new();
        for emoji in super::emoji_data::EMOJIS {
            if super::TEXT_ONLY_EMOJI.contains(&emoji.surrogates) {
                text_only.push(emoji.names[0]);
                assert_eq!(emoji_file(emoji.surrogates), None, "{}", emoji.names[0]);
            } else if emoji_file(emoji.surrogates).is_none() {
                missing.push((emoji.names[0], emoji_asset_key(emoji.surrogates)));
            }
        }
        assert_eq!(missing, Vec::new());
        text_only.sort_unstable();
        assert_eq!(text_only, ["copyright", "registered", "tm"]);
    }

    #[test]
    fn joined_sequences_keep_their_variation_selectors() {
        let cases = [
            // face_in_clouds
            (
                "\u{1f636}\u{200d}\u{1f32b}\u{fe0f}",
                "1f636-200d-1f32b-fe0f",
                "e154bbc7b0f83454.svg",
            ),
            // heart_on_fire
            (
                "\u{2764}\u{fe0f}\u{200d}\u{1f525}",
                "2764-fe0f-200d-1f525",
                "20e498f90ddfc95f.svg",
            ),
            // rainbow_flag
            (
                "\u{1f3f3}\u{fe0f}\u{200d}\u{1f308}",
                "1f3f3-fe0f-200d-1f308",
                "43c4377ffbafe2da.svg",
            ),
            // transgender_flag
            (
                "\u{1f3f3}\u{fe0f}\u{200d}\u{26a7}\u{fe0f}",
                "1f3f3-fe0f-200d-26a7-fe0f",
                "cee21e3523daa7c0.svg",
            ),
            // eye_in_speech_bubble, as the data table writes it
            (
                "\u{1f441}\u{200d}\u{1f5e8}",
                "1f441-200d-1f5e8",
                "339a006319d83b7f.svg",
            ),
            // one: no joiner, so the selector goes
            ("1\u{fe0f}\u{20e3}", "31-20e3", "83f7cb2c2f4230cd.svg"),
            // man_technologist_tone3
            (
                "\u{1f468}\u{1f3fd}\u{200d}\u{1f4bb}",
                "1f468-1f3fd-200d-1f4bb",
                "003b20501e13a062.svg",
            ),
            // woman_lifting_weights_tone2
            (
                "\u{1f3cb}\u{1f3fc}\u{200d}\u{2640}\u{fe0f}",
                "1f3cb-1f3fc-200d-2640-fe0f",
                "159127b418011d7f.svg",
            ),
            // handshake_tone1_tone2
            (
                "\u{1faf1}\u{1f3fb}\u{200d}\u{1faf2}\u{1f3fc}",
                "1faf1-1f3fb-200d-1faf2-1f3fc",
                "a4d2bd3be958c201.svg",
            ),
            // people_holding_hands_tone1_tone2
            (
                "\u{1f9d1}\u{1f3fb}\u{200d}\u{1f91d}\u{200d}\u{1f9d1}\u{1f3fc}",
                "1f9d1-1f3fb-200d-1f91d-200d-1f9d1-1f3fc",
                "d615dc174bd1b5e3.svg",
            ),
        ];
        for (text, key, file) in cases {
            assert_eq!(emoji_asset_key(text).as_deref(), Some(key));
            assert_eq!(emoji_file(text), Some(file), "{key}");
        }
        // A joined sequence is looked up verbatim: the fully qualified eye in speech bubble has no file of its own.
        assert_eq!(
            emoji_asset_key("\u{1f441}\u{fe0f}\u{200d}\u{1f5e8}\u{fe0f}").as_deref(),
            Some("1f441-fe0f-200d-1f5e8-fe0f")
        );
        assert_eq!(
            emoji_file("\u{1f441}\u{fe0f}\u{200d}\u{1f5e8}\u{fe0f}"),
            None
        );
        // Without its trailing selector face_in_clouds is not in the table either.
        assert_eq!(emoji_file("\u{1f636}\u{200d}\u{1f32b}"), None);
    }

    #[test]
    fn trade_mark_copyright_and_registered_are_text() {
        for text in super::TEXT_ONLY_EMOJI {
            assert_eq!(emoji_file(text), None, "{text}");
            assert_eq!(emoji_prefix(text), None, "{text}");
        }
    }

    /// The asset modules the bundle numbers in exponent form (`358e3`) are in the table.
    #[test]
    fn round_module_ids_are_in_the_table() {
        assert_eq!(
            emoji_file("\u{1f44a}\u{1f3ff}"),
            Some("0354c14d9ada71d5.svg")
        );
        assert_eq!(
            emoji_file("\u{1faf0}\u{1f3fd}"),
            Some("28ae0f2f2420b1f2.svg")
        );
    }

    #[test]
    fn emoji_prefix_takes_a_whole_joined_sequence() {
        let clouds = "\u{1f636}\u{200d}\u{1f32b}\u{fe0f}";
        assert_eq!(emoji_prefix(&format!("{clouds} hi")), Some(clouds.len()));
    }

    #[test]
    fn values_match_the_captured_dom() {
        assert_eq!(Theme::Darker.color("--background-base-lowest"), 0x121214ff);
        assert_eq!(Theme::Darker.color("--background-base-lower"), 0x1a1a1eff);
        assert_eq!(Theme::Darker.color("--text-default"), 0xefeff1ff);
    }

    #[test]
    fn themes_differ() {
        let name = "--background-base-lowest";
        assert_ne!(Theme::Light.color(name), Theme::Darker.color(name));
    }

    /// Debug builds stop on an unknown token; release builds fall back (`an_unknown_token_falls_back_...`).
    #[test]
    #[cfg(debug_assertions)]
    #[should_panic(expected = "unknown design token")]
    fn unknown_token_panics() {
        Theme::Dark.color("--nope");
    }
}
