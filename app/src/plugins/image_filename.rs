//! ImageFilename (Vencord `src/plugins/imageFilename`, GPL-3.0-or-later):
//! resolves hover tooltip labels (filename or full URL) for images and GIF hosts.

use url::Url;

const EXTENSIONS: [&str; 6] = ["png", "jpg", "jpeg", "gif", "webp", "avif"];

fn is_gif_host(host: &str) -> bool {
    let lower = host.to_ascii_lowercase();
    ["tenor.com", "giphy.com", "imgur.com"]
        .into_iter()
        .any(|domain| lower == domain || lower.ends_with(&format!(".{domain}")))
}

fn has_image_extension(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    EXTENSIONS
        .into_iter()
        .any(|ext| lower.ends_with(&format!(".{ext}")))
}

/// Returns the filename or full URL tooltip matching Equicord's `getTitle(src)`.
pub(crate) fn tooltip_for(src: &str, show_full_url: bool) -> Option<String> {
    let url = Url::parse(src).ok()?;
    let is_gif = url.host_str().is_some_and(is_gif_host);
    if !is_gif && !has_image_extension(url.path()) {
        return None;
    }
    if is_gif || show_full_url {
        Some(src.to_owned())
    } else {
        url.path()
            .rsplit('/')
            .next()
            .filter(|name| !name.is_empty())
            .map(str::to_owned)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_filenames_and_gif_host_urls_like_original() {
        let cdn = "https://cdn.discordapp.com/attachments/1/2/photo.WEBP?ex=abc";
        assert_eq!(tooltip_for(cdn, false).as_deref(), Some("photo.WEBP"));
        assert_eq!(tooltip_for(cdn, true).as_deref(), Some(cdn));

        let tenor = "https://media.tenor.com/12345/dance";
        assert_eq!(tooltip_for(tenor, false).as_deref(), Some(tenor));

        assert_eq!(
            tooltip_for("https://cdn.discordapp.com/attachments/1/2/clip.mp4", false),
            None
        );
        assert_eq!(tooltip_for("not a url", false), None);
    }
}
