//! Core helpers for `PictureInPicture` (`Vencord/src/plugins/pictureInPicture/index.tsx`).

pub const ID: &str = "PictureInPicture";

const VIDEO_EXTS: &[&str] = &[".mp4", ".webm", ".mov", ".m4v", ".ogv", ".avi"];

/// Matches Equicord/Vencord's `shouldShowButton(mimeType, downloadURL)`.
pub fn should_show_button(mime_type: Option<&str>, download_url: Option<&str>) -> bool {
    if let Some(mime) = mime_type {
        let lower = mime.trim().to_ascii_lowercase();
        if lower.starts_with("video/") {
            return true;
        }
    }
    let Some(url) = download_url else {
        return false;
    };
    let path = url.split(&['?', '#'][..]).next().unwrap_or(url);
    let lower = path.to_ascii_lowercase();
    VIDEO_EXTS.iter().any(|ext| lower.ends_with(ext))
}

#[cfg(test)]
mod tests {
    use super::should_show_button;

    #[test]
    fn should_show_button_matches_video_mime_and_extensions() {
        assert!(should_show_button(Some("video/mp4"), None));
        assert!(should_show_button(Some("VIDEO/WEBM"), None));
        assert!(!should_show_button(Some("image/png"), None));
        assert!(should_show_button(
            None,
            Some("https://cdn.discordapp.com/attachments/1/2/clip.mp4?ex=123")
        ));
        assert!(should_show_button(
            Some("application/octet-stream"),
            Some("https://cdn.example.com/demo.WEBM#t=1")
        ));
        assert!(!should_show_button(
            Some("application/pdf"),
            Some("https://cdn.example.com/doc.pdf")
        ));
        assert!(!should_show_button(None, None));
    }
}
