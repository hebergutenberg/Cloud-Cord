//! Pure logic for Dearrow (`src/plugins/dearrow/index.tsx`, GPL-3.0-or-later):
//! extracts YouTube video IDs from embeds, builds DeArrow API URLs, and normalizes titles.

/// Extract the 11-character YouTube video ID from an embed video URL or watch URL.
pub(crate) fn youtube_video_id(url: &str) -> Option<&str> {
    if let Some(rest) = url
        .strip_prefix("https://www.youtube.com/embed/")
        .or_else(|| url.strip_prefix("https://youtube.com/embed/"))
        .or_else(|| url.strip_prefix("http://www.youtube.com/embed/"))
    {
        let id = rest.split(['?', '&', '/', '#']).next()?;
        if is_valid_video_id(id) {
            return Some(id);
        }
    }
    if let Some(idx) = url.find("v=") {
        let rest = &url[idx + 2..];
        let id = rest.split(['&', '#']).next()?;
        if is_valid_video_id(id) {
            return Some(id);
        }
    }
    if let Some(rest) = url
        .strip_prefix("https://youtu.be/")
        .or_else(|| url.strip_prefix("http://youtu.be/"))
    {
        let id = rest.split(['?', '&', '/', '#']).next()?;
        if is_valid_video_id(id) {
            return Some(id);
        }
    }
    None
}

fn is_valid_video_id(id: &str) -> bool {
    id.len() == 11
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// DeArrow branding API endpoint for a video ID.
pub(crate) fn branding_url(video_id: &str) -> String {
    format!("https://sponsor.ajay.app/api/branding?videoID={video_id}")
}

/// DeArrow thumbnail endpoint for a video ID and timestamp.
pub(crate) fn thumbnail_url(video_id: &str, timestamp: f64) -> String {
    format!(
        "https://dearrow-thumb.ajay.app/api/v1/getThumbnail?videoID={video_id}&time={timestamp}"
    )
}

/// Clean casual DeArrow formatting markers (`(^|\s)>(\S)` -> `$1$2`) matching upstream regex.
pub(crate) fn clean_title(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let chars: Vec<char> = raw.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let at_word_start = i == 0 || chars[i - 1].is_whitespace();
        if at_word_start && chars[i] == '>' && i + 1 < chars.len() && !chars[i + 1].is_whitespace()
        {
            i += 1;
            continue;
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct BrandingData {
    pub title: Option<String>,
    pub thumbnail_url: Option<String>,
}

/// Parse a `sponsor.ajay.app/api/branding` JSON response for top voted title & thumbnail.
pub(crate) fn parse_branding(video_id: &str, body: &serde_json::Value) -> Option<BrandingData> {
    let title = body["titles"]
        .as_array()
        .and_then(|arr| arr.first())
        .filter(|entry| entry["votes"].as_i64().unwrap_or(-1) >= 0)
        .and_then(|entry| entry["title"].as_str())
        .map(clean_title)
        .filter(|t| !t.is_empty());

    let thumbnail_url = body["thumbnails"]
        .as_array()
        .and_then(|arr| arr.first())
        .filter(|entry| entry["votes"].as_i64().unwrap_or(-1) >= 0)
        .and_then(|entry| entry["timestamp"].as_f64())
        .map(|ts| thumbnail_url(video_id, ts));

    if title.is_none() && thumbnail_url.is_none() {
        None
    } else {
        Some(BrandingData {
            title,
            thumbnail_url,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn extracts_youtube_id_and_cleans_title() {
        assert_eq!(
            youtube_video_id("https://www.youtube.com/embed/dQw4w9WgXcQ?feature=oembed"),
            Some("dQw4w9WgXcQ")
        );
        assert_eq!(youtube_video_id("https://example.com/embed/123"), None);
        assert_eq!(clean_title(">My >Video > Title"), "My Video > Title");
    }

    #[test]
    fn parses_branding_response_with_vote_threshold() {
        let data = parse_branding(
            "dQw4w9WgXcQ",
            &json!({
                "titles": [{"title": ">Actual Title", "votes": 2}],
                "thumbnails": [{"timestamp": 42.5, "votes": 0}]
            }),
        )
        .unwrap();
        assert_eq!(data.title.as_deref(), Some("Actual Title"));
        assert_eq!(
            data.thumbnail_url.as_deref(),
            Some(
                "https://dearrow-thumb.ajay.app/api/v1/getThumbnail?videoID=dQw4w9WgXcQ&time=42.5"
            )
        );
        assert!(
            parse_branding(
                "dQw4w9WgXcQ",
                &json!({
                    "titles": [{"title": "Downvoted", "votes": -2}],
                    "thumbnails": []
                })
            )
            .is_none()
        );
    }
}
