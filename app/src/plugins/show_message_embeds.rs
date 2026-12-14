//! ShowMessageEmbeds (`src/equicordplugins/showMessageEmbeds/index.tsx`, GPL-3.0-or-later):
//! URL extraction, normalization (YouTube/X/TikTok), and embed presence checks for unfurling links.

/// Normalizes URLs before comparing against returned embeds or calling Discord's unfurl endpoint.
pub(crate) fn normalise_url(url: &str) -> String {
    let mut current = url.trim().to_owned();
    // Normalize YouTube links (`youtu.be/ID`, `/shorts/ID`, `/embed/ID`, `t=` -> `start=`).
    if let Some(video_id) = extract_youtube_id(&current) {
        let start = extract_youtube_start(&current);
        current = if start > 0 {
            format!("https://www.youtube.com/watch?v={video_id}&start={start}")
        } else {
            format!("https://www.youtube.com/watch?v={video_id}")
        };
        return current;
    }
    // `x.com` -> `twitter.com`
    for prefix in [
        "https://x.com",
        "https://www.x.com",
        "http://x.com",
        "http://www.x.com",
    ] {
        if let Some(rest) = current.strip_prefix(prefix)
            && (rest.is_empty() || rest.starts_with('/'))
        {
            let scheme = if prefix.starts_with("http://") {
                "http://"
            } else {
                "https://"
            };
            let www = if prefix.contains("www.") { "www." } else { "" };
            current = format!("{scheme}{www}twitter.com{rest}");
            return current;
        }
    }
    // `tiktok.com` appends `enable_tiktok_webview=true` if absent.
    let lower = current.to_ascii_lowercase();
    if (lower.starts_with("https://tiktok.com/")
        || lower.starts_with("https://www.tiktok.com/")
        || lower.starts_with("http://tiktok.com/")
        || lower.starts_with("http://www.tiktok.com/"))
        && !lower.contains("enable_tiktok_webview=")
    {
        if current.contains('?') {
            current.push_str("&enable_tiktok_webview=true");
        } else {
            current.push_str("?enable_tiktok_webview=true");
        }
    }
    current
}

fn extract_youtube_id(url: &str) -> Option<&str> {
    let stripped = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))?;
    let stripped = stripped
        .strip_prefix("www.")
        .or_else(|| stripped.strip_prefix("m."))
        .unwrap_or(stripped);
    let rest = if let Some(after) = stripped.strip_prefix("youtu.be/") {
        after
    } else {
        let after = stripped.strip_prefix("youtube.com/")?;
        if let Some(v) = after.strip_prefix("shorts/") {
            v
        } else if let Some(v) = after.strip_prefix("embed/") {
            v
        } else if let Some(v) = after.strip_prefix("v/") {
            v
        } else if let Some((_, query)) = after.split_once('?') {
            query.split('&').find_map(|pair| pair.strip_prefix("v="))?
        } else {
            return None;
        }
    };
    let id = rest.split(['?', '&', '#', '/']).next()?;
    (id.len() == 11
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'))
    .then_some(id)
}

fn extract_youtube_start(url: &str) -> u64 {
    let Some((_, query)) = url.split_once('?') else {
        return 0;
    };
    let val = query
        .split('&')
        .find_map(|p| p.strip_prefix("start=").or_else(|| p.strip_prefix("t=")));
    let Some(val) = val else {
        return 0;
    };
    let val = val.split('#').next().unwrap_or("");
    if let Ok(sec) = val.parse::<u64>() {
        return sec;
    }
    let mut total = 0u64;
    let mut num = 0u64;
    let mut any = false;
    for ch in val.chars() {
        if let Some(d) = ch.to_digit(10) {
            num = num * 10 + u64::from(d);
            any = true;
        } else {
            match ch {
                'h' | 'H' => total += num * 3600,
                'm' | 'M' => total += num * 60,
                's' | 'S' => total += num,
                _ => return 0,
            }
            num = 0;
        }
    }
    if any { total + num } else { 0 }
}

/// Extracts candidate `http(s)://` links from message content (excluding masked punctuation tails).
pub(crate) fn extract_urls(content: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut pos = 0;
    while let Some(rel) = content[pos..]
        .find("https://")
        .or_else(|| content[pos..].find("http://"))
    {
        let start = pos + rel;
        let rest = &content[start..];
        let end = rest
            .find(|c: char| c.is_whitespace() || matches!(c, '>' | ')' | ']' | '"' | '\''))
            .unwrap_or(rest.len());
        let candidate = rest[..end].trim_end_matches([',', '.', ';']);
        if candidate.len() > 10 && !out.iter().any(|u| u == candidate) {
            out.push(candidate.to_owned());
        }
        pos = start + end.max(1);
    }
    out
}

/// Checks whether a normalized or raw URL is already represented in the message's embeds.
pub(crate) fn has_embed_for(embeds: &[dc_state::Embed], url: &str) -> bool {
    let norm = normalise_url(url);
    embeds.iter().any(|embed| {
        embed.url.as_deref().is_some_and(|u| u == url || u == norm)
            || embed
                .description
                .as_deref()
                .is_some_and(|d| d.contains(url) || d.contains(&norm))
            || embed
                .fields
                .iter()
                .any(|f| f.value.contains(url) || f.value.contains(&norm))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalises_youtube_x_and_tiktok_links() {
        assert_eq!(
            normalise_url("https://youtu.be/dQw4w9WgXcQ?t=1m30s"),
            "https://www.youtube.com/watch?v=dQw4w9WgXcQ&start=90"
        );
        assert_eq!(
            normalise_url("https://x.com/rustlang/status/123"),
            "https://twitter.com/rustlang/status/123"
        );
        assert_eq!(
            normalise_url("https://www.tiktok.com/@a/video/1"),
            "https://www.tiktok.com/@a/video/1?enable_tiktok_webview=true"
        );
        assert_eq!(
            extract_urls("Check https://example.com/a and <https://example.org/b>."),
            vec!["https://example.com/a", "https://example.org/b"]
        );
    }
}
