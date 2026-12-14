//! The CDN addresses of pictures, as the official client builds them.
//!
//! - Module 776231 `kr`: the `size=` a picture is asked for, the smallest step of its ladder at least the wanted
//!   size (or, when asked to, the step just below when the wanted size is at most a quarter over it).
//! - Module 486020: user and member avatars, application icons (`getApplicationIconURL`, `getGameAssetURL`), each
//!   at `kr(size * devicePixelRatio)`, `webp` (Electron can use WebP), `animated=true` only for an `a_` hash.
//! - Module 913659 `getAssetImage` (`uD`): a rich presence asset: `spotify:<id>` is Spotify's image CDN, `mp:<path>`
//!   the media proxy (`format=webp` for a GIF, `animated=true` for a GIF, WebP or AVIF), `twitch:` and `youtube:`
//!   their preview pictures, and a bare asset id the application's asset at `kr(size)` (no pixel ratio here).
//!
//! Everything here is pure string work, so it can be tested and called from a render without cost worth counting.

/// Module 776231 `I`: every `size=` the client asks for.
pub(super) const SIZES: [u32; 31] = [
    16, 20, 22, 24, 28, 32, 40, 44, 48, 56, 60, 64, 80, 96, 100, 128, 160, 240, 256, 300, 320, 480,
    512, 600, 640, 1024, 1280, 1536, 2048, 3072, 4096,
];

/// Module 776231 `kr(e, t)`: with `round_down`, the step below `size` when `size` is at most 1.25 times it; else the
/// first step at least `size`, and the largest step past the end of the ladder.
pub(super) fn size_step(size: f32, round_down: bool) -> u32 {
    if round_down
        && let Some(below) = SIZES.iter().rev().find(|step| **step as f32 <= size)
        && size / *below as f32 <= 1.25
    {
        return *below;
    }
    SIZES
        .iter()
        .copied()
        .find(|step| size <= *step as f32)
        .unwrap_or(SIZES[SIZES.len() - 1])
}

/// `kr(size * devicePixelRatio)`: the file side for a picture drawn `drawn` logical pixels wide in a window of this
/// scale factor (486020 `g`, `R`, `y`, `b`).
pub(crate) fn side_for(drawn: f32, scale: f32) -> u32 {
    size_step(drawn * scale.max(0.5), false)
}

pub(super) const CDN: &str = "https://cdn.discordapp.com";
const MEDIA_PROXY: &str = "https://media.discordapp.net/";
/// 913659 `p`: Spotify's image CDN.
pub(crate) const SPOTIFY_IMAGES: &str = "https://i.scdn.co/image/";
/// The largest side an activity card draws its picture at (`live_activity`'s large card).
pub(crate) const ACTIVITY_ART_DRAWN: f32 = 100.;

fn is_animated(hash: &str) -> bool {
    hash.starts_with("a_")
}

/// 486020 `C`/`g` (`getUserAvatarURL` with a hash): `avatars/{id}/{hash}.webp?size=..`, `&animated=true` when
/// `animate` and the hash is animated.
pub(super) fn user_avatar(user: u64, hash: &str, side: u32, animate: bool) -> String {
    let animated = if animate && is_animated(hash) {
        "&animated=true"
    } else {
        ""
    };
    format!("{CDN}/avatars/{user}/{hash}.webp?size={side}{animated}")
}

/// 486020 `R` (`getGuildMemberAvatarURLSimple`).
pub(super) fn member_avatar(guild: u64, user: u64, hash: &str, side: u32, animate: bool) -> String {
    let animated = if animate && is_animated(hash) {
        "&animated=true"
    } else {
        ""
    };
    format!("{CDN}/guilds/{guild}/users/{user}/avatars/{hash}.webp?size={side}{animated}")
}

/// 486020 `k` (`getGameAssetURL`, the icon of an application record, module 327891 `getIconURL`): a PNG, never
/// WebP (`canWebP: false`), `keep_aspect_ratio=false` unless asked.
pub(super) fn app_icon(application: &str, hash: &str, side: u32) -> String {
    format!("{CDN}/app-icons/{application}/{hash}.png?size={side}&keep_aspect_ratio=false")
}

/// `badge-icons/{icon}.png`: a profile badge (module 652215 `BADGE_ICON`), asked for without a size as the official
/// badge list does.
pub(super) fn badge_icon(icon: &str) -> String {
    format!("{CDN}/badge-icons/{icon}.png")
}

/// The part of a URL path a value takes: `encodeURIComponent`.
fn component(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z'
            | b'a'..=b'z'
            | b'0'..=b'9'
            | b'-'
            | b'_'
            | b'.'
            | b'!'
            | b'~'
            | b'*'
            | b'\''
            | b'('
            | b')' => out.push(byte as char),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// 913659 `g.mp.deserialize`: the path against the media proxy, `format=webp` for a GIF, `animated=true` for a
/// GIF, WebP or AVIF.
fn media_proxy(path: &str) -> Option<String> {
    let mut url = reqwest::Url::parse(MEDIA_PROXY).ok()?.join(path).ok()?;
    let lower = path.to_ascii_lowercase();
    let gif = lower.ends_with(".gif");
    if gif {
        url.query_pairs_mut().append_pair("format", "webp");
    }
    if gif || lower.ends_with(".webp") || lower.ends_with(".avif") {
        url.query_pairs_mut().append_pair("animated", "true");
    }
    Some(url.into())
}

/// 913659 `uD(application, asset, size, ext = "png")`: the picture of a rich presence asset. `size` is the largest
/// side the card asks for (`[160, 160]` for the large image of every activity card, 487887 `iu.LARGE`); a Twitch
/// preview needs both sides, so it is built at `size`x`size`.
pub(super) fn activity_asset(application: Option<&str>, asset: &str, size: u32) -> Option<String> {
    if asset.contains(':') {
        // `let [e, i] = t.split(":")`: the scheme and the part up to a second colon, as the official keeps it.
        let mut parts = asset.split(':');
        let scheme = parts.next()?;
        let value = parts.next().unwrap_or_default();
        return match scheme {
            "spotify" => Some(format!("{SPOTIFY_IMAGES}{}", component(value))),
            "twitch" => Some(format!(
                "https://static-cdn.jtvnw.net/previews-ttv/live_user_{}-{size}x{size}.jpg",
                component(value)
            )),
            "youtube" => Some(format!(
                "https://i.ytimg.com/vi/{}/hqdefault_live.jpg",
                component(value)
            )),
            "mp" => media_proxy(value),
            _ => None,
        };
    }
    let application = application.filter(|id| !id.is_empty())?;
    if asset.is_empty() {
        return None;
    }
    Some(format!(
        "{CDN}/app-assets/{application}/{asset}.png?size={}",
        size_step(size as f32, false)
    ))
}

/// Module 679164 `u`: the hosts whose signed links expire (`CDN_HOST`, `MEDIA_PROXY_ENDPOINT`).
const SIGNED_HOSTS: [&str; 2] = ["cdn.discordapp.com", "media.discordapp.net"];
/// Module 256964 `p`: the paths of attachments.
const ATTACHMENT_PATHS: [&str; 2] = ["/attachments/", "/ephemeral-attachments/"];

/// Module 679164 `_`: `host` is one of [`SIGNED_HOSTS`], a subdomain of one, or a numbered sibling of one
/// (`media-2.discordapp.net`: the first label begins with the host's first label and a dash).
fn signed_host(host: &str) -> bool {
    SIGNED_HOSTS.iter().any(|known| {
        if host == *known || host.ends_with(&format!(".{known}")) {
            return true;
        }
        let (Some((first, rest)), Some((known_first, known_rest))) =
            (host.split_once('.'), known.split_once('.'))
        else {
            return false;
        };
        let prefix = format!("{known_first}-");
        rest == known_rest && first.starts_with(&prefix) && first.len() > prefix.len()
    })
}

/// Module 679164 `A`: the link's `ex` (hex seconds) is gone, unreadable, or at most an hour from `now_ms`.
fn expires_within_the_hour(url: &url::Url, now_ms: u64) -> bool {
    let expiry = url
        .query_pairs()
        .find(|(name, _)| name == "ex")
        .and_then(|(_, value)| u64::from_str_radix(&value, 16).ok());
    expiry.is_none_or(|seconds| seconds.saturating_mul(1000) <= now_ms + 3_600_000)
}

/// Module 679164 `f`: an attachment's `url` that has expired or expires within the hour.
pub(crate) fn attachment_link_expiring(url: &str, now_ms: u64) -> bool {
    url::Url::parse(url).is_ok_and(|parsed| expires_within_the_hour(&parsed, now_ms))
}

/// Module 679164 `h`: an embed picture or video on a signed host (not the proxy's `/external/` copies) that carries
/// `ex` or is an attachment, and has expired or expires within the hour.
pub(crate) fn embed_link_expiring(url: &str, now_ms: u64) -> bool {
    let Ok(parsed) = url::Url::parse(url) else {
        return false;
    };
    let Some(host) = parsed.host_str() else {
        return false;
    };
    if !signed_host(host) || parsed.path().starts_with("/external/") {
        return false;
    }
    let signed = parsed.query_pairs().any(|(name, _)| name == "ex")
        || ATTACHMENT_PATHS
            .iter()
            .any(|path| parsed.path().starts_with(path));
    signed && expires_within_the_hour(&parsed, now_ms)
}

/// Module 679164 `$r`: a message holding a link that has expired or expires within the hour. The channel's messages
/// are cleared and fetched again on its select (module 123363), so its pictures come with fresh links.
pub(crate) fn message_links_expiring(message: &dc_state::Message, now_ms: u64) -> bool {
    let media = |media: &Option<dc_state::EmbedMedia>| {
        media
            .as_ref()
            .is_some_and(|media| embed_link_expiring(&media.url, now_ms))
    };
    message
        .attachments
        .iter()
        .any(|attachment| attachment_link_expiring(&attachment.url, now_ms))
        || message.embeds.iter().any(|embed| {
            media(&embed.image)
                || embed
                    .images
                    .iter()
                    .any(|image| embed_link_expiring(&image.url, now_ms))
                || media(&embed.video)
        })
}

/// `GLOBAL_ENV.IMAGE_PROXY_ENDPOINTS` of the pinned build's `index.html`: the hosts of the image proxy's `/external/`
/// copies.
const IMAGE_PROXY_HOSTS: [&str; 2] = ["images-ext-1.discordapp.net", "images-ext-2.discordapp.net"];

/// Module 534573 `o` (`v4`): a copy the image proxy made of an outside picture.
fn image_proxy_copy(url: &url::Url) -> bool {
    url.host_str()
        .is_some_and(|host| IMAGE_PROXY_HOSTS.contains(&host))
        && url.path().starts_with("/external/")
}

/// Module 679164 `E` (`i`): an attachment on a signed host.
fn signed_attachment(url: &url::Url) -> bool {
    url.host_str().is_some_and(signed_host)
        && ATTACHMENT_PATHS
            .iter()
            .any(|path| url.path().starts_with(path))
}

/// `URLSearchParams.set` on a query read as pairs: the value in place of the first pair of that name (the other pairs
/// of that name dropped), else a new pair at the end.
fn search_params_set(pairs: &mut Vec<(String, String)>, name: &str, value: &str) {
    match pairs.iter().position(|(known, _)| known == name) {
        Some(at) => {
            pairs[at].1 = value.to_owned();
            let mut seen = 0;
            pairs.retain(|(known, _)| {
                seen += usize::from(known == name);
                known != name || seen == 1
            });
        }
        None => pairs.push((name.to_owned(), value.to_owned())),
    }
}

fn query_pairs(url: &url::Url) -> Vec<(String, String)> {
    url.query_pairs()
        .map(|(name, value)| (name.into_owned(), value.into_owned()))
        .collect()
}

/// Module 884037 `b`: the address a GIF picker tile asks for. A GIF or an animated picture the image proxy serves (an
/// outside picture's copy, or an attachment) is asked for as an animated WebP: `format=webp` for a `.gif`, then
/// `animated=true`, set as `URLSearchParams.set` does (in place when present, else at the end). Anything else is asked
/// for as it is.
pub(crate) fn picker_picture_url(src: &str) -> String {
    let Ok(mut url) = url::Url::parse(src) else {
        return src.to_owned();
    };
    if !(image_proxy_copy(&url) || signed_attachment(&url)) {
        return src.to_owned();
    }
    let path = url.path().to_ascii_lowercase();
    let gif = path.ends_with(".gif");
    if !(gif || path.ends_with(".webp") || path.ends_with(".avif")) {
        return src.to_owned();
    }
    let mut pairs = query_pairs(&url);
    if gif {
        search_params_set(&mut pairs, "format", "webp");
    }
    search_params_set(&mut pairs, "animated", "true");
    url.query_pairs_mut().clear().extend_pairs(pairs);
    url.to_string()
}

/// Module 534573 `Ec` with only a size (`side`, already `kr(size * devicePixelRatio)`): an image proxy copy gets
/// `width` and `height`; a CDN address gets `size`, unless it already names a smaller one than `side`; any other
/// address (or one that does not parse) is used as it is.
pub(super) fn sized_picture(src: &str, side: u32) -> String {
    let Ok(mut url) = url::Url::parse(src) else {
        return src.to_owned();
    };
    let mut pairs = query_pairs(&url);
    if image_proxy_copy(&url) {
        search_params_set(&mut pairs, "width", &side.to_string());
        search_params_set(&mut pairs, "height", &side.to_string());
    } else if url.host_str() == CDN.strip_prefix("https://") {
        let current = pairs
            .iter()
            .find(|(name, _)| name == "size")
            .and_then(|(_, value)| value.parse::<f64>().ok())
            .unwrap_or(0.);
        if current > 0. && f64::from(side) > current {
            return src.to_owned();
        }
        search_params_set(&mut pairs, "size", &side.to_string());
    } else {
        return src.to_owned();
    }
    url.query_pairs_mut().clear().extend_pairs(pairs);
    url.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picker_pictures_of_the_image_proxy_are_asked_for_as_animated_webp() {
        // A category of `/gifs/trending`, as the official front page asks for it (gif-darker-cozy.json).
        let category = "https://images-ext-1.discordapp.net/external/iOT6c73iXIXX2v6-BI8gZIWtsjrDP20MV98YOgV9q4Q/https/static.klipy.com/ii/d7aec6f6f171607374b2065c836f92f4/ec/f3/OXB1QWhn.gif?keep_aspect_ratio=true&height=440&width=440";
        assert_eq!(
            picker_picture_url(category),
            format!("{category}&format=webp&animated=true")
        );
        // An animated WebP copy only gains `animated`; a value already there is replaced in place.
        assert_eq!(
            picker_picture_url(
                "https://images-ext-2.discordapp.net/external/s/https/static.klipy.com/a/b.webp?animated=false&width=200"
            ),
            "https://images-ext-2.discordapp.net/external/s/https/static.klipy.com/a/b.webp?animated=true&width=200"
        );
        assert_eq!(
            picker_picture_url("https://media.discordapp.net/attachments/1/2/cat.GIF"),
            "https://media.discordapp.net/attachments/1/2/cat.GIF?format=webp&animated=true"
        );
        for unchanged in [
            // Provider files and other hosts are asked for as they are.
            "https://static.klipy.com/ii/e293a233a303a98e471f78d04e13a1b0/13/d1/Sz4nTvkY.webp",
            "https://media.giphy.com/media/1TOSaJsWtnhe0/giphy.gif",
            // A clip, or a proxy path that is not a copy.
            "https://images-ext-1.discordapp.net/external/s/https/static.klipy.com/a/b.mp4",
            "https://images-ext-1.discordapp.net/avatars/a.gif",
            "https://media.discordapp.net/stickers/1.gif",
            "not a url",
        ] {
            assert_eq!(picker_picture_url(unchanged), unchanged);
        }
    }

    #[test]
    fn signed_links_expire_an_hour_early_as_module_679164_reads_them() {
        let now = 0x6afc_2ab2_u64 * 1000;
        let attachment = |ex: &str| {
            format!("https://cdn.discordapp.com/attachments/1/2/a.png?ex={ex}&is=6afad932&hm=00")
        };
        // Expired, at the hour mark, and well inside it.
        assert!(attachment_link_expiring(&attachment("6afc2ab2"), now));
        assert!(attachment_link_expiring(&attachment("6afc38c2"), now));
        assert!(!attachment_link_expiring(&attachment("6afc38c3"), now));
        // No `ex`, or one that is not hex: treated as expired (`null == n`).
        assert!(attachment_link_expiring(
            "https://cdn.discordapp.com/attachments/1/2/a.png",
            now
        ));
        assert!(attachment_link_expiring(&attachment("zz"), now));
        // An embed picture counts only on a signed host, outside `/external/`, and signed or under an attachment path.
        assert!(embed_link_expiring(
            "https://media.discordapp.net/attachments/1/2/a.png?ex=1&is=1&hm=1&format=webp",
            now
        ));
        assert!(embed_link_expiring(
            "https://media-2.discordapp.net/stickers/1.png?ex=1",
            now
        ));
        assert!(embed_link_expiring(
            "https://cdn.discordapp.com/ephemeral-attachments/1/2/a.png",
            now
        ));
        assert!(!embed_link_expiring(
            "https://images-ext-1.discordapp.net/external/x/https/example.com/a.png",
            now
        ));
        assert!(!embed_link_expiring(
            "https://media.discordapp.net/external/x/https/example.com/a.png?ex=1",
            now
        ));
        assert!(!embed_link_expiring(
            "https://cdn.discordapp.com/emojis/1.webp",
            now
        ));
        assert!(!embed_link_expiring(
            "https://example.com/attachments/a.png?ex=1",
            now
        ));
        assert!(!embed_link_expiring(
            &format!(
                "https://cdn.discordapp.com/attachments/1/2/a.png?ex={:x}",
                now / 1000 + 7200
            ),
            now
        ));
        assert!(!signed_host("media-.discordapp.net"));
        assert!(!signed_host("evilcdn.discordapp.com.example.net"));
    }

    #[test]
    fn a_message_with_an_expiring_attachment_or_embed_is_stale() {
        let now = 10_000_000_000_u64;
        let fresh = format!("{:x}", now / 1000 + 86_400);
        let mut message = dc_state::Message::from_value(&serde_json::json!({
            "id": "1", "channel_id": "2", "type": 0, "content": "",
            "author": {"id": "3", "username": "a"}, "attachments": [], "embeds": [],
            "timestamp": "2026-11-18T00:00:00+00:00"
        }))
        .unwrap();
        assert!(!message_links_expiring(&message, now));
        message.attachments.push(dc_state::Attachment {
            url: format!("https://cdn.discordapp.com/attachments/2/1/a.png?ex={fresh}"),
            ..Default::default()
        });
        assert!(!message_links_expiring(&message, now));
        message.attachments[0].url = "https://cdn.discordapp.com/attachments/2/1/a.png?ex=1".into();
        assert!(message_links_expiring(&message, now));
    }

    #[test]
    fn sizes_take_the_next_step_of_the_ladder() {
        assert_eq!(size_step(16., false), 16);
        assert_eq!(size_step(17., false), 20);
        assert_eq!(size_step(40., false), 40);
        assert_eq!(size_step(120., false), 128);
        assert_eq!(size_step(150., false), 160);
        assert_eq!(size_step(180., false), 240);
        assert_eq!(size_step(241., false), 256);
        assert_eq!(size_step(5000., false), 4096);
        // Round down only when the wanted size is at most a quarter over the step below.
        assert_eq!(size_step(50., true), 48);
        assert_eq!(size_step(70., true), 64);
        assert_eq!(size_step(78., true), 64);
        assert_eq!(size_step(90., true), 80);
        assert_eq!(size_step(110., true), 100);
    }

    #[test]
    fn the_side_follows_the_window_scale() {
        // The full profile's 120px avatar: 128 at 100%, 160 at 125%, 240 at 150% and 200%.
        assert_eq!(side_for(120., 1.), 128);
        assert_eq!(side_for(120., 1.25), 160);
        assert_eq!(side_for(120., 1.5), 240);
        assert_eq!(side_for(120., 2.), 240);
        // The popout's 80px avatar and a 32px member row.
        assert_eq!(side_for(80., 1.), 80);
        assert_eq!(side_for(80., 1.25), 100);
        assert_eq!(side_for(32., 1.), 32);
        assert_eq!(side_for(32., 1.5), 48);
    }

    #[test]
    fn avatars_are_webp_and_animate_only_an_animated_hash() {
        assert_eq!(
            user_avatar(7, "abc", 128, true),
            "https://cdn.discordapp.com/avatars/7/abc.webp?size=128"
        );
        assert_eq!(
            user_avatar(7, "a_abc", 160, true),
            "https://cdn.discordapp.com/avatars/7/a_abc.webp?size=160&animated=true"
        );
        assert_eq!(
            user_avatar(7, "a_abc", 160, false),
            "https://cdn.discordapp.com/avatars/7/a_abc.webp?size=160"
        );
        assert_eq!(
            member_avatar(1, 2, "h", 240, false),
            "https://cdn.discordapp.com/guilds/1/users/2/avatars/h.webp?size=240"
        );
    }

    #[test]
    fn application_icons_and_badges() {
        // As the captures show them (design/dom: `app-icons/{id}/{hash}.png?size=160&keep_aspect_ratio=false`).
        assert_eq!(
            app_icon("1124356208988532856", "e7bb", 160),
            "https://cdn.discordapp.com/app-icons/1124356208988532856/e7bb.png?size=160&keep_aspect_ratio=false"
        );
        assert_eq!(
            badge_icon("2ba85e8026a8614b640c2837bcdfe21b"),
            "https://cdn.discordapp.com/badge-icons/2ba85e8026a8614b640c2837bcdfe21b.png"
        );
    }

    #[test]
    fn activity_assets_resolve_as_get_asset_image() {
        assert_eq!(
            activity_asset(Some("1"), "spotify:ab67616d0000b273", 160).as_deref(),
            Some("https://i.scdn.co/image/ab67616d0000b273")
        );
        assert_eq!(
            activity_asset(None, "spotify:a b", 160).as_deref(),
            Some("https://i.scdn.co/image/a%20b")
        );
        assert_eq!(
            activity_asset(Some("1"), "mp:external/x/https/a.example/p.gif", 160).as_deref(),
            Some(
                "https://media.discordapp.net/external/x/https/a.example/p.gif?format=webp&animated=true"
            )
        );
        assert_eq!(
            activity_asset(Some("1"), "mp:external/x/p.png", 160).as_deref(),
            Some("https://media.discordapp.net/external/x/p.png")
        );
        assert_eq!(
            activity_asset(Some("1"), "mp:attachments/1/2/p.webp", 160).as_deref(),
            Some("https://media.discordapp.net/attachments/1/2/p.webp?animated=true")
        );
        assert_eq!(
            activity_asset(Some("383226320970055681"), "565945770067623946", 160).as_deref(),
            Some(
                "https://cdn.discordapp.com/app-assets/383226320970055681/565945770067623946.png?size=160"
            )
        );
        assert_eq!(
            activity_asset(Some("1"), "twitch:streamer", 160).as_deref(),
            Some("https://static-cdn.jtvnw.net/previews-ttv/live_user_streamer-160x160.jpg")
        );
        assert_eq!(
            activity_asset(Some("1"), "youtube:dQw4w9WgXcQ", 160).as_deref(),
            Some("https://i.ytimg.com/vi/dQw4w9WgXcQ/hqdefault_live.jpg")
        );
        // An unknown scheme, or an id with no application, has no picture.
        assert_eq!(activity_asset(Some("1"), "steam:1", 160), None);
        assert_eq!(activity_asset(None, "565945770067623946", 160), None);
    }

    #[test]
    fn sized_pictures_follow_module_534573() {
        // An image proxy copy: `width` and `height`, in place when present.
        assert_eq!(
            sized_picture(
                "https://images-ext-1.discordapp.net/external/x/https/images.igdb.com/i.jpg?width=10",
                48
            ),
            "https://images-ext-1.discordapp.net/external/x/https/images.igdb.com/i.jpg?width=48&height=48"
        );
        // A CDN address: `size`, unless it already asks for a smaller picture.
        assert_eq!(
            sized_picture("https://cdn.discordapp.com/app-icons/1/h.png", 48),
            "https://cdn.discordapp.com/app-icons/1/h.png?size=48"
        );
        assert_eq!(
            sized_picture("https://cdn.discordapp.com/app-icons/1/h.png?size=128", 48),
            "https://cdn.discordapp.com/app-icons/1/h.png?size=48"
        );
        assert_eq!(
            sized_picture("https://cdn.discordapp.com/app-icons/1/h.png?size=32", 48),
            "https://cdn.discordapp.com/app-icons/1/h.png?size=32"
        );
        // Anything else, as it is.
        assert_eq!(
            sized_picture("https://images.igdb.com/i.jpg", 48),
            "https://images.igdb.com/i.jpg"
        );
        assert_eq!(sized_picture("not a url", 48), "not a url");
    }
}
