//! SaveFavoriteGIFs (`src/equicordplugins/saveFavoriteGIFs/index.tsx`, GPL-3.0-or-later):
//! formats favorite GIF URLs for export and generates dated export filenames.

use std::collections::HashSet;

/// Collects unique non-empty GIF URLs in order and joins them with newlines for `.txt` export.
pub(crate) fn format_gif_urls<'a>(urls: impl IntoIterator<Item = &'a str>) -> String {
    let mut seen = HashSet::new();
    let mut lines = Vec::new();
    for url in urls {
        let trimmed = url.trim();
        if !trimmed.is_empty() && seen.insert(trimmed) {
            lines.push(trimmed);
        }
    }
    lines.join("\n")
}

/// Default filename suggested when saving favorite GIF URLs.
pub(crate) fn default_filename(working_only: bool) -> String {
    let date = chrono::Local::now().format("%Y-%m-%d");
    if working_only {
        format!("working-favorite-gifs-{date}.txt")
    } else {
        format!("favorite-gifs-{date}.txt")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deduplicates_urls_and_builds_filename() {
        let body = format_gif_urls(["https://a.gif", " ", "https://b.gif", "https://a.gif"]);
        assert_eq!(body, "https://a.gif\nhttps://b.gif");
        assert!(default_filename(false).starts_with("favorite-gifs-"));
        assert!(default_filename(true).ends_with(".txt"));
    }
}
