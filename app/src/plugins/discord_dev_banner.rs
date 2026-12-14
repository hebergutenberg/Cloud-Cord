//! DiscordDevBanner (`src/equicordplugins/discordDevBanner`, GPL-3.0-or-later):
//! formats the top developer build info banner from configurable template tokens.

use std::borrow::Cow;

pub(crate) struct BannerContext<'a> {
    pub build_channel: &'a str,
    pub build_number: &'a str,
    pub build_hash: &'a str,
    pub client_version: &'a str,
    pub client_hash: &'a str,
    pub platform: &'a str,
    pub client_name: &'a str,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum BannerPart {
    Icon(&'static str),
    Text(String),
    Newline,
}

fn replace_all(text: &str, ctx: &BannerContext<'_>) -> String {
    let hash_short: &str = ctx.build_hash.get(..9).unwrap_or(ctx.build_hash);
    let client_hash: &str = ctx.client_hash.get(..9).unwrap_or(ctx.client_hash);
    text.replace("{buildChannel}", ctx.build_channel)
        .replace("{buildNumber}", ctx.build_number)
        .replace("{buildHash}", hash_short)
        .replace("{equicordVersion}", ctx.client_version)
        .replace("{equicordHash}", client_hash)
        .replace("{equicordPlatform}", ctx.platform)
        .replace("{electronVersion}", "native")
        .replace("{chromiumVersion}", "native")
        .replace("{clientName}", ctx.client_name)
        .replace("{clientVersion}", &format!("v{}", ctx.client_version))
        .replace("{equibopHash}", client_hash)
        .replace("{equibopPlatform}", "Desktop")
        .replace("\\n", "\n")
        .replace("{newline}", "\n")
}

pub(crate) fn format_banner_parts(template: &str, ctx: &BannerContext<'_>) -> Vec<BannerPart> {
    let base: Cow<'_, str> = if template.trim().is_empty() {
        Cow::Borrowed("{equicordIcon} Equicord {equicordVersion} ({equicordHash})")
    } else {
        Cow::Borrowed(template)
    };
    let expanded = replace_all(&base, ctx);
    let mut parts = Vec::new();
    let mut cursor = 0usize;
    let bytes = expanded.as_bytes();
    let mut idx = 0usize;
    while idx < bytes.len() {
        if bytes[idx] == b'\n' {
            if idx > cursor {
                parts.push(BannerPart::Text(expanded[cursor..idx].to_owned()));
            }
            parts.push(BannerPart::Newline);
            idx += 1;
            cursor = idx;
            continue;
        }
        if bytes[idx] == b'{'
            && let Some(rel_end) = expanded[idx..].find('}')
        {
            let token = &expanded[idx..idx + rel_end + 1];
            let icon = match token {
                "{discordIcon}" => Some("discord"),
                "{equicordIcon}" => Some("equicord"),
                "{electronIcon}" => Some("electron"),
                "{chromiumIcon}" => Some("chromium"),
                "{devbannerIcon}" | "{clientIcon}" => Some("devbanner"),
                _ => None,
            };
            if let Some(name) = icon {
                if idx > cursor {
                    parts.push(BannerPart::Text(expanded[cursor..idx].to_owned()));
                }
                parts.push(BannerPart::Icon(name));
                idx += rel_end + 1;
                cursor = idx;
                continue;
            }
        }
        idx += expanded[idx..].chars().next().map_or(1, char::len_utf8);
    }
    if cursor < expanded.len() {
        parts.push(BannerPart::Text(expanded[cursor..].to_owned()));
    }
    parts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expands_variables_icons_and_newlines() {
        let ctx = BannerContext {
            build_channel: "Stable",
            build_number: "350000",
            build_hash: "abcdef1234567890",
            client_version: "0.3.0",
            client_hash: "deadbeef1234",
            platform: "Windows",
            client_name: "cloudcord",
        };
        let parts = format_banner_parts(
            "{devbannerIcon} {buildChannel} {buildNumber} ({buildHash})\\n{equicordIcon} {clientName}",
            &ctx,
        );
        assert_eq!(
            parts,
            vec![
                BannerPart::Icon("devbanner"),
                BannerPart::Text(" Stable 350000 (abcdef123)".to_owned()),
                BannerPart::Newline,
                BannerPart::Icon("equicord"),
                BannerPart::Text(" cloudcord".to_owned()),
            ]
        );
    }
}
