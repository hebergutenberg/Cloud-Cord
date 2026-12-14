//! CleanChannelName (`src/equicordplugins/cleanChannelName/index.tsx`): strips emoji and
//! fancy decoration from channel names while allowing per-channel opt-outs.

use dc_state::ChannelKind;
use dc_state::Id;
use unicode_normalization::UnicodeNormalization;

fn map_small_cap(ch: char) -> char {
    match ch {
        'ᴀ' => 'a',
        'ʙ' => 'b',
        'ᴄ' => 'c',
        'ᴅ' => 'd',
        'ᴇ' => 'e',
        'ꜰ' => 'f',
        'ɢ' => 'g',
        'ʜ' => 'h',
        'ɪ' => 'i',
        'ᴊ' => 'j',
        'ᴋ' => 'k',
        'ʟ' => 'l',
        'ᴍ' => 'm',
        'ɴ' => 'n',
        'ᴏ' => 'o',
        'ᴘ' => 'p',
        'ǫ' => 'q',
        'ʀ' => 'r',
        'ꜱ' => 's',
        'ᴛ' => 't',
        'ᴜ' => 'u',
        'ᴠ' => 'v',
        'ᴡ' => 'w',
        'ʏ' => 'y',
        'ᴢ' => 'z',
        other => other,
    }
}

fn is_emoji_or_modifier(ch: char) -> bool {
    let cp = ch as u32;
    matches!(
        cp,
        0x200D
            | 0x20E3
            | 0xFE0E
            | 0xFE0F
            | 0x2300..=0x27BF
            | 0x2B00..=0x2BFF
            | 0x1F000..=0x1FAFF
            | 0xE0020..=0xE007F
    )
}

fn push_separator(out: &mut String, sep: char) {
    if !out.ends_with(sep) && !out.is_empty() {
        out.push(sep);
    }
}

pub fn clean_name(name: &str, kind: ChannelKind) -> String {
    let sep = if matches!(
        kind,
        ChannelKind::Voice | ChannelKind::Category | ChannelKind::Other(13)
    ) {
        ' '
    } else {
        '-'
    };
    let normalized: String = name.nfkc().map(map_small_cap).collect();
    let chars: Vec<char> = normalized.chars().collect();
    let mut no_emoji = String::with_capacity(normalized.len());
    let mut i = 0;
    while i < chars.len() {
        if is_emoji_or_modifier(chars[i]) {
            if no_emoji.chars().last().is_some_and(|c| !c.is_ascii()) {
                no_emoji.pop();
            }
            while i < chars.len() && is_emoji_or_modifier(chars[i]) {
                i += 1;
            }
            if i < chars.len() && !chars[i].is_ascii() && !chars[i].is_alphanumeric() {
                i += 1;
            }
            continue;
        }
        no_emoji.push(chars[i]);
        i += 1;
    }

    let mut out = String::with_capacity(no_emoji.len());
    for ch in no_emoji.chars() {
        if ch == '|' {
            push_separator(&mut out, sep);
        } else if ch.is_alphabetic()
            || ch.is_ascii_graphic() && !matches!(ch, '`' | '~') && ch.is_ascii()
        {
            out.push(ch);
        } else if ch == ' ' {
            if sep == ' ' {
                push_separator(&mut out, ' ');
            } else {
                out.push(' ');
            }
        } else {
            push_separator(&mut out, sep);
        }
    }

    let mut collapsed = String::with_capacity(out.len());
    let mut prev_hyphen = false;
    for ch in out.chars() {
        if ch == '-' {
            if !prev_hyphen {
                collapsed.push('-');
                prev_hyphen = true;
            }
        } else {
            prev_hyphen = false;
            collapsed.push(ch);
        }
    }
    let trimmed = collapsed.trim_matches(|c: char| c == '-' || c.is_whitespace());
    if trimmed.is_empty() {
        name.to_owned()
    } else {
        trimmed.to_owned()
    }
}

pub fn parse_ignored_channels(raw: &str) -> Vec<Id> {
    raw.split(',')
        .filter_map(|s| s.trim().parse::<Id>().ok())
        .collect()
}

pub fn toggle_ignored_channel(raw: &str, channel_id: Id) -> String {
    let mut ids: Vec<String> = raw
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect();
    let needle = channel_id.to_string();
    if let Some(pos) = ids.iter().position(|id| id == &needle) {
        ids.remove(pos);
    } else {
        ids.push(needle);
    }
    ids.join(",")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleans_emojis_pipes_and_small_caps_like_original() {
        assert_eq!(
            clean_name("💬│general-chat", ChannelKind::Text),
            "general-chat"
        );
        assert_eq!(
            clean_name("🔊│ᴠᴏɪᴄᴇ lounge", ChannelKind::Voice),
            "voice lounge"
        );
        assert_eq!(clean_name("🎉🎉🎉", ChannelKind::Text), "🎉🎉🎉");
    }

    #[test]
    fn toggles_ignored_channels_csv_cleanly() {
        let csv = toggle_ignored_channel("10, 20", 30);
        assert_eq!(csv, "10,20,30");
        assert_eq!(parse_ignored_channels(&csv), vec![10, 20, 30]);
        assert_eq!(toggle_ignored_channel(&csv, 20), "10,30");
    }
}
