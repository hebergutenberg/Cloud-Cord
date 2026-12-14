//! BannersEverywhere (`src/equicordplugins/bannersEverywhere/index.tsx`, GPL-3.0-or-later):
//! banner URL normalization and nameplate priority rules for member list and DM rows.

/// Chooses whether the member/DM row should render a banner instead of a native nameplate.
pub(crate) fn should_show_banner(
    has_banner: bool,
    has_nameplate: bool,
    prefer_nameplate: bool,
) -> bool {
    has_banner && !(has_nameplate && prefer_nameplate)
}

/// Returns the static image URL when animations are disabled, preserving CDN query parameters.
pub(crate) fn banner_url_for(url: &str, animate: bool) -> String {
    if animate {
        return url.to_owned();
    }
    if let Some((base, query)) = url.split_once('?') {
        let stripped = base
            .strip_suffix(".gif")
            .or_else(|| base.strip_suffix(".webp"))
            .map(|stem| format!("{stem}.png"));
        if let Some(stem) = stripped {
            return format!("{stem}?{query}");
        }
    } else if let Some(stem) = url
        .strip_suffix(".gif")
        .or_else(|| url.strip_suffix(".webp"))
    {
        return format!("{stem}.png");
    }
    url.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nameplate_priority_and_static_banner_url_match_upstream() {
        assert!(!should_show_banner(false, false, false));
        assert!(should_show_banner(true, false, false));
        assert!(should_show_banner(true, true, false));
        assert!(!should_show_banner(true, true, true));

        assert_eq!(
            banner_url_for(
                "https://cdn.discordapp.com/banners/1/a_abc.gif?size=300",
                false
            ),
            "https://cdn.discordapp.com/banners/1/a_abc.png?size=300"
        );
        assert_eq!(
            banner_url_for(
                "https://cdn.discordapp.com/banners/1/a_abc.webp?size=300",
                true
            ),
            "https://cdn.discordapp.com/banners/1/a_abc.webp?size=300"
        );
        assert_eq!(
            banner_url_for("https://example.com/banner.gif", false),
            "https://example.com/banner.png"
        );
    }
}
