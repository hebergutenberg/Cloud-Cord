//! XSOverlay (`src/plugins/xsOverlay/{index.tsx,native.ts}`, GPL-3.0-or-later):
//! formats notification content with Unity TMP color/bold tags, computes timeout/height, and serializes JSON payloads.

use serde_json::json;

pub(crate) const DEFAULT_WS_PORT: u16 = 42070;
pub(crate) const SOURCE_APP: &str = "CloudCord";

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Settings {
    pub ws_port: u16,
    pub prefer_udp: bool,
    pub bot_notifications: bool,
    pub server_notifications: bool,
    pub dm_notifications: bool,
    pub group_dm_notifications: bool,
    pub call_notifications: bool,
    pub ping_color: String,
    pub channel_ping_color: String,
    pub sound_path: String,
    pub timeout_secs: f64,
    pub length_based_timeout: bool,
    pub opacity: f64,
    pub volume: f64,
}

pub(crate) fn normalize_hex_6(raw: &str, fallback: &str) -> String {
    let trimmed = raw.trim().trim_start_matches('#');
    if trimmed.len() == 6 && trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        trimmed.to_ascii_lowercase()
    } else {
        fallback.trim_start_matches('#').to_owned()
    }
}

/// Cleans Discord mentions and custom emoji tags using Unity rich-text color tags matching upstream XSOverlay.
pub(crate) fn format_content(
    raw: &str,
    ping_hex: &str,
    channel_hex: &str,
    resolve_user: &dyn Fn(u64) -> String,
    resolve_role: &dyn Fn(u64) -> String,
    resolve_channel: &dyn Fn(u64) -> String,
) -> String {
    let ping = normalize_hex_6(ping_hex, "7289da");
    let chan = normalize_hex_6(channel_hex, "8a2be2");
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(start) = rest.find('<') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        let Some(end) = after.find('>') else {
            out.push_str(&rest[start..]);
            rest = "";
            break;
        };
        let token = &after[..end];
        let replaced =
            if let Some(uid_str) = token.strip_prefix("@!").or_else(|| token.strip_prefix('@')) {
                if let Some(rid_str) = uid_str.strip_prefix('&') {
                    rid_str
                        .parse::<u64>()
                        .ok()
                        .map(|id| format!("<color=#{ping}><b>@{}</b></color>", resolve_role(id)))
                } else {
                    uid_str
                        .parse::<u64>()
                        .ok()
                        .map(|id| format!("<color=#{ping}><b>@{}</b></color>", resolve_user(id)))
                }
            } else if let Some(cid_str) = token.strip_prefix('#') {
                cid_str
                    .parse::<u64>()
                    .ok()
                    .map(|id| format!("<color=#{chan}><b>#{}</b></color>", resolve_channel(id)))
            } else if let Some(emoji_body) =
                token.strip_prefix("a:").or_else(|| token.strip_prefix(':'))
            {
                emoji_body
                    .split_once(':')
                    .map(|(name, _)| format!(":{name}:"))
            } else {
                None
            };
        match replaced {
            Some(rep) => out.push_str(&rep),
            None => {
                out.push('<');
                out.push_str(token);
                out.push('>');
            }
        }
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    out.trim().to_owned()
}

pub(crate) fn calculate_height(content: &str) -> i64 {
    let len = content.chars().count();
    if len <= 100 {
        100
    } else if len <= 200 {
        150
    } else if len <= 300 {
        200
    } else {
        250
    }
}

pub(crate) fn calculate_timeout(content: &str, base_timeout: f64, length_based: bool) -> f64 {
    let base = base_timeout.clamp(0.5, 30.0);
    if !length_based {
        return base;
    }
    let words = content.split_whitespace().count();
    let scaled = (words as f64) * 0.4;
    scaled.max(base).min(15.0)
}

pub(crate) fn build_notification_json(
    cfg: &Settings,
    title: &str,
    content: &str,
    icon_base64: Option<&str>,
) -> String {
    let has_icon = icon_base64.is_some_and(|s| !s.is_empty());
    let timeout = calculate_timeout(content, cfg.timeout_secs, cfg.length_based_timeout);
    let height = calculate_height(content);
    let audio_path = if cfg.sound_path.trim().is_empty() {
        "default"
    } else {
        cfg.sound_path.trim()
    };
    json!({
        "messageType": 1,
        "index": 0,
        "timeout": timeout,
        "height": height,
        "opacity": cfg.opacity.clamp(0.1, 1.0),
        "volume": cfg.volume.clamp(0.0, 1.0),
        "audioPath": audio_path,
        "title": title,
        "content": content,
        "useBase64Icon": has_icon,
        "icon": icon_base64.unwrap_or(""),
        "sourceApp": SOURCE_APP,
    })
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_mentions_emojis_and_heights() {
        let formatted = format_content(
            "Hi <@123> in <#456> with <:wave:789>",
            "#7289DA",
            "#8a2be2",
            &|_| "alice".to_owned(),
            &|_| "mod".to_owned(),
            &|_| "general".to_owned(),
        );
        assert_eq!(
            formatted,
            "Hi <color=#7289da><b>@alice</b></color> in <color=#8a2be2><b>#general</b></color> with :wave:"
        );
        assert_eq!(calculate_height(&formatted), 100);
        assert_eq!(calculate_height(&"a".repeat(250)), 200);
    }

    #[test]
    fn builds_valid_xsoverlay_json_payload() {
        let cfg = Settings {
            ws_port: DEFAULT_WS_PORT,
            prefer_udp: false,
            bot_notifications: false,
            server_notifications: true,
            dm_notifications: true,
            group_dm_notifications: true,
            call_notifications: true,
            ping_color: "#7289da".to_owned(),
            channel_ping_color: "#8a2be2".to_owned(),
            sound_path: "default".to_owned(),
            timeout_secs: 3.0,
            length_based_timeout: true,
            opacity: 1.0,
            volume: 0.2,
        };
        let raw = build_notification_json(&cfg, "alice (#general)", "Hello!", Some("QUJD"));
        let val: serde_json::Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(val["messageType"], 1);
        assert_eq!(val["sourceApp"], "CloudCord");
        assert_eq!(val["useBase64Icon"], true);
        assert_eq!(val["icon"], "QUJD");
    }
}
