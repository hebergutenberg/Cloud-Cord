//! "Dangerous Website Ahead" (module 443198): a link to a known abusive domain never opens. `Y` of module 889558 asks
//! `isBlockedDomain` (module 306173, libdiscore's BlockedDomainsStore) after the app's own routes and before any trust,
//! and shows this modal with only Go Back.
//!
//! The list is `https://cdn.discordapp.com/bad-domains/updated_hashes.json` (`q` of module 596339 and the libdiscore
//! strings): the SHA-256 of each domain, hex. Asked in the pinned client, `isBlockedDomain` lowercases the host, drops
//! the port, and answers the listed domain for the host or any of its parent domains (`free.discordgift.site` ->
//! `discordgift.site`), `null` otherwise. The list is read once a session; libdiscore's delta updates by
//! `current_revision.txt` are not ported.

use super::channel_status::{HEADER_WIDTH, MODAL_WIDTH, header_gradient};
use super::{Root, color, icon, links};
use crate::parity::Parity;
use gpui::{
    AnyElement, Context, FontWeight, IntoElement, StyledText, deferred, div, img, prelude::*, px,
    rgba,
};
use sha2::{Digest, Sha256};
use std::io::{BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, RwLock};

/// The key the list comes back under.
pub(super) const BAD_DOMAINS_KEY: &str = "bad-domains";
pub(super) const BAD_DOMAINS_URL: &str =
    "https://cdn.discordapp.com/bad-domains/updated_hashes.json";
/// Module 117816, the modal's graphic (288 by 162, at most 15vh: 192 by 108 in a 720 tall window).
const GRAPHIC: &str = "https://cdn.discordapp.com/assets/content/971d3a140aa11a3830346a83266ea28b2f4e586e9b4f02eed4315538f6a9ebbe.svg";
/// On-disk sorted 128-bit digest table header (`GVBDOM01` + little-endian `u32` entry count).
const DISK_MAGIC: &[u8; 8] = b"GVBDOM01";
const DISK_HEADER_LEN: usize = 12;
/// How long an existing `bad-domains.bin` cache stays fresh before re-fetching on startup.
const DISK_CACHE_TTL: std::time::Duration = std::time::Duration::from_secs(24 * 60 * 60);

enum HashStore {
    Memory(Arc<Hashes>),
    Disk { path: PathBuf, count: usize },
}

static HASHES: RwLock<Option<(u64, HashStore)>> = RwLock::new(None);
static GENERATION: AtomicU64 = AtomicU64::new(0);
/// The list was asked for this session.
static ASKED: AtomicBool = AtomicBool::new(false);

/// Truncated 128-bit prefixes of listed SHA-256 digests, sorted for binary search (halves memory while keeping
/// false-positive probability below 10^-33 for ~44k domains).
pub(super) struct Hashes(Box<[[u8; 16]]>);

impl Hashes {
    fn contains(&self, digest: &[u8; 16]) -> bool {
        self.0.binary_search(digest).is_ok()
    }

    fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    fn len(&self) -> usize {
        self.0.len()
    }
}

fn write_hashes_file(path: &Path, hashes: &Hashes, seq: u64) -> std::io::Result<usize> {
    let count = u32::try_from(hashes.len()).map_err(|_| {
        std::io::Error::new(std::io::ErrorKind::InvalidInput, "too many domain hashes")
    })?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let temp = path.with_extension(format!("bin.{}.{seq}.part", std::process::id()));
    let write_result = (|| -> std::io::Result<()> {
        let file = std::fs::File::create(&temp)?;
        let mut writer = BufWriter::new(file);
        writer.write_all(DISK_MAGIC)?;
        writer.write_all(&count.to_le_bytes())?;
        for digest in hashes.0.iter() {
            writer.write_all(digest)?;
        }
        writer.flush()?;
        Ok(())
    })();
    if let Err(err) = write_result {
        let _ = std::fs::remove_file(&temp);
        return Err(err);
    }
    if let Err(err) = std::fs::rename(&temp, path) {
        let _ = std::fs::remove_file(&temp);
        return Err(err);
    }
    Ok(hashes.len())
}

fn file_contains(file: &mut std::fs::File, count: usize, needle: &[u8; 16]) -> std::io::Result<bool> {
    let mut lo = 0usize;
    let mut hi = count;
    let mut slot = [0u8; 16];
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        file.seek(SeekFrom::Start((DISK_HEADER_LEN + mid * 16) as u64))?;
        file.read_exact(&mut slot)?;
        match slot.cmp(needle) {
            std::cmp::Ordering::Equal => return Ok(true),
            std::cmp::Ordering::Less => lo = mid + 1,
            std::cmp::Ordering::Greater => hi = mid,
        }
    }
    Ok(false)
}

fn blocked_domain_in_file(path: &Path, count: usize, url: &str) -> std::io::Result<Option<String>> {
    let Some(host) = checked_host(url) else {
        return Ok(None);
    };
    if host.is_empty() || count == 0 {
        return Ok(None);
    }
    let mut file = std::fs::File::open(path)?;
    let expected_len = (DISK_HEADER_LEN as u64)
        .checked_add((count as u64).saturating_mul(16))
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidData, "length overflow"))?;
    if file.metadata()?.len() != expected_len {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "unexpected bad-domains file length",
        ));
    }
    let mut header = [0u8; DISK_HEADER_LEN];
    file.read_exact(&mut header)?;
    let stored_count = u32::from_le_bytes([header[8], header[9], header[10], header[11]]) as usize;
    if &header[..8] != DISK_MAGIC || stored_count != count {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "corrupt bad-domains file header",
        ));
    }
    let labels: Vec<&str> = host.split('.').collect();
    for start in 0..labels.len() {
        let domain = labels[start..].join(".");
        let digest = Sha256::digest(domain.as_bytes());
        let mut prefix = [0u8; 16];
        prefix.copy_from_slice(&digest[..16]);
        if file_contains(&mut file, count, &prefix)? {
            return Ok(Some(domain));
        }
    }
    Ok(None)
}

fn open_fresh_hashes_file(path: &Path) -> Option<usize> {
    let meta = std::fs::metadata(path).ok()?;
    let modified = meta.modified().ok()?;
    let age = std::time::SystemTime::now().duration_since(modified).ok()?;
    if age >= DISK_CACHE_TTL {
        return None;
    }
    let mut file = std::fs::File::open(path).ok()?;
    let mut header = [0u8; DISK_HEADER_LEN];
    file.read_exact(&mut header).ok()?;
    if &header[..8] != DISK_MAGIC {
        return None;
    }
    let count = u32::from_le_bytes([header[8], header[9], header[10], header[11]]) as usize;
    let expected_len = (DISK_HEADER_LEN as u64).checked_add((count as u64).checked_mul(16)?)?;
    (count > 0 && meta.len() == expected_len).then_some(count)
}

fn parse_hex_prefix(hex: &str) -> Option<[u8; 16]> {
    if hex.len() != 64 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut out = [0u8; 16];
    for (index, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(hex.get(index * 2..index * 2 + 2)?, 16).ok()?;
    }
    Some(out)
}

/// Zero-AST streaming parser for `updated_hashes.json` (array of 64-char SHA-256 hex strings).
pub(super) fn parse_hashes_bytes(bytes: &[u8]) -> Hashes {
    use serde::de::{self, Deserializer, IgnoredAny, MapAccess, SeqAccess, Visitor};

    struct MaybeDigest(Option<[u8; 16]>);
    impl<'de> de::Deserialize<'de> for MaybeDigest {
        fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
            struct DigestVisitor;
            impl<'de> Visitor<'de> for DigestVisitor {
                type Value = MaybeDigest;

                fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                    f.write_str("a sha-256 hex digest string")
                }

                fn visit_str<E: de::Error>(self, value: &str) -> Result<MaybeDigest, E> {
                    Ok(MaybeDigest(parse_hex_prefix(value)))
                }

                fn visit_string<E: de::Error>(self, value: String) -> Result<MaybeDigest, E> {
                    Ok(MaybeDigest(parse_hex_prefix(&value)))
                }

                fn visit_bool<E: de::Error>(self, _: bool) -> Result<MaybeDigest, E> {
                    Ok(MaybeDigest(None))
                }

                fn visit_i64<E: de::Error>(self, _: i64) -> Result<MaybeDigest, E> {
                    Ok(MaybeDigest(None))
                }

                fn visit_u64<E: de::Error>(self, _: u64) -> Result<MaybeDigest, E> {
                    Ok(MaybeDigest(None))
                }

                fn visit_f64<E: de::Error>(self, _: f64) -> Result<MaybeDigest, E> {
                    Ok(MaybeDigest(None))
                }

                fn visit_unit<E: de::Error>(self) -> Result<MaybeDigest, E> {
                    Ok(MaybeDigest(None))
                }

                fn visit_none<E: de::Error>(self) -> Result<MaybeDigest, E> {
                    Ok(MaybeDigest(None))
                }

                fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<MaybeDigest, A::Error> {
                    while seq.next_element::<IgnoredAny>()?.is_some() {}
                    Ok(MaybeDigest(None))
                }

                fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<MaybeDigest, A::Error> {
                    while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
                    Ok(MaybeDigest(None))
                }
            }
            deserializer.deserialize_any(DigestVisitor)
        }
    }

    struct ListVisitor;
    impl<'de> Visitor<'de> for ListVisitor {
        type Value = Vec<[u8; 16]>;

        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("an array of sha-256 hex strings")
        }

        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Vec<[u8; 16]>, A::Error> {
            let mut hashes = Vec::new();
            while let Some(item) = seq.next_element::<MaybeDigest>()? {
                if let Some(prefix) = item.0 {
                    hashes.push(prefix);
                }
            }
            Ok(hashes)
        }
    }

    let mut de = serde_json::Deserializer::from_slice(bytes);
    let mut hashes = de.deserialize_seq(ListVisitor).unwrap_or_default();
    hashes.sort_unstable();
    hashes.dedup();
    Hashes(hashes.into_boxed_slice())
}

/// Parses raw HTTP bytes off the UI thread and spills directly to `cache_dir()/bad-domains.bin`.
pub(crate) fn ingest_bytes(bytes: &[u8]) -> bool {
    let hashes = parse_hashes_bytes(bytes);
    if hashes.is_empty() {
        return false;
    }
    let seq = GENERATION.fetch_add(1, Ordering::Relaxed) + 1;
    if let Some(cache_dir) = crate::storage::cache_dir() {
        let path = cache_dir.join("bad-domains.bin");
        if let Ok(count) = write_hashes_file(&path, &hashes, seq) {
            if let Ok(mut slot) = HASHES.write() {
                *slot = Some((seq, HashStore::Disk { path, count }));
            }
            return true;
        }
    }
    if let Ok(mut slot) = HASHES.write() {
        *slot = Some((seq, HashStore::Memory(Arc::new(hashes))));
    }
    true
}

/// The list as the CDN serves it: an array of hex digests.
pub(super) fn parse_hashes(body: &serde_json::Value) -> Hashes {
    let mut hashes: Vec<[u8; 16]> = body
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(serde_json::Value::as_str)
        .filter_map(parse_hex_prefix)
        .collect();
    hashes.sort_unstable();
    hashes.dedup();
    Hashes(hashes.into_boxed_slice())
}

/// The host libdiscore checks, as the pinned client answered over CDP: a lower-case `http://` or `https://` prefix or
/// none at all (any other scheme, or an upper-case one, is never checked); the host ends at `/`, `\`, `?` or `#`,
/// loses the credentials before the last `@` and the port, and is lower-cased; a trailing dot is kept (and so never
/// matches).
fn checked_host(url: &str) -> Option<String> {
    let rest = match url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
    {
        Some(rest) => rest,
        None if url.contains("://") => return None,
        None => url,
    };
    let authority = &rest[..rest.find(['/', '\\', '?', '#']).unwrap_or(rest.len())];
    let host = authority.rsplit('@').next().unwrap_or_default();
    let host = host.split(':').next().unwrap_or_default();
    Some(host.to_ascii_lowercase())
}

/// `isBlockedDomain`: the listed domain the URL's host is, or sits under.
pub(super) fn blocked_domain_in(hashes: &Hashes, url: &str) -> Option<String> {
    let host = checked_host(url)?;
    if host.is_empty() {
        return None;
    }
    let labels: Vec<&str> = host.split('.').collect();
    (0..labels.len()).find_map(|start| {
        let domain = labels[start..].join(".");
        let digest = Sha256::digest(domain.as_bytes());
        let prefix: [u8; 16] = digest[..16].try_into().ok()?;
        hashes.contains(&prefix).then_some(domain)
    })
}

/// The check against the list this session read; nothing is blocked before it arrived.
pub(super) fn blocked_domain(url: &str) -> Option<String> {
    let snapshot = {
        let guard = HASHES.read().ok()?;
        let (_, store) = guard.as_ref()?;
        match store {
            HashStore::Memory(hashes) => return blocked_domain_in(hashes, url),
            HashStore::Disk { path, count } => (path.clone(), *count),
        }
    };
    match blocked_domain_in_file(&snapshot.0, snapshot.1, url) {
        Ok(found) => found,
        Err(_) => {
            ASKED.store(false, Ordering::Relaxed);
            None
        }
    }
}

impl Root {
    /// `startFetchingBlockedDomains`: reuses a fresh on-disk table when present, else fetches once.
    pub(super) fn request_blocked_domains(&mut self) {
        if ASKED.swap(true, Ordering::Relaxed) {
            return;
        }
        if !cfg!(test)
            && let Some(cache_dir) = crate::storage::cache_dir()
        {
            let path = cache_dir.join("bad-domains.bin");
            if let Some(count) = open_fresh_hashes_file(&path) {
                let seq = GENERATION.fetch_add(1, Ordering::Relaxed) + 1;
                if let Ok(mut slot) = HASHES.write() {
                    *slot = Some((seq, HashStore::Disk { path, count }));
                }
                return;
            }
        }
        let _ = self.requests.send(crate::net::Request::FetchPublicJson {
            key: BAD_DOMAINS_KEY.to_owned(),
            url: BAD_DOMAINS_URL.to_owned(),
        });
    }

    /// The list arrived: streamed off-thread into `bad-domains.bin` (or parsed from `Value` in tests).
    pub(super) fn blocked_domains_fetched(
        &mut self,
        body: &serde_json::Value,
        cx: &mut Context<Self>,
    ) {
        if let Some(ok) = body.get("streamed").and_then(serde_json::Value::as_bool) {
            if !ok {
                ASKED.store(false, Ordering::Relaxed);
            }
            return;
        }
        let hashes = parse_hashes(body);
        if hashes.is_empty() {
            // A failed read is asked again at the next session start.
            ASKED.store(false, Ordering::Relaxed);
            return;
        }
        let seq = GENERATION.fetch_add(1, Ordering::Relaxed) + 1;
        let shared = Arc::new(hashes);
        if let Ok(mut slot) = HASHES.write() {
            *slot = Some((seq, HashStore::Memory(Arc::clone(&shared))));
        }
        if let Some(cache_dir) = crate::storage::cache_dir() {
            let path = cache_dir.join("bad-domains.bin");
            cx.background_executor()
                .spawn(async move {
                    if let Ok(count) = write_hashes_file(&path, &shared, seq)
                        && let Ok(mut slot) = HASHES.write()
                        && slot.as_ref().is_some_and(|(cur, _)| *cur == seq)
                    {
                        *slot = Some((seq, HashStore::Disk { path, count }));
                    }
                })
                .detach();
        }
    }

    /// Module 443198 on the design-system modal of 772707 (`size md`, blue gradient header): the graphic, "Dangerous
    /// Website Ahead", the warning with its bold phrase, the address in `linkCalloutContainer_Wv2eLj` (protocol and
    /// path muted, host semibold) and Go Back, primary and full width. Header geometry as the voice status modal's
    /// capture measured it, the subtitle on as many lines as it takes.
    pub(super) fn dangerous_link_modal(&self, url: &str, cx: &mut Context<Self>) -> AnyElement {
        let parts = links::split(url);
        let art = self.images.get(GRAPHIC).cloned();
        if art.is_none() {
            self.want_image(GRAPHIC.to_owned(), GRAPHIC.to_owned(), cx);
        }
        let gradient = header_gradient(
            color("--expressive-gradient-blue-start"),
            color("--expressive-gradient-blue-end"),
        );
        // `jnHyYU`: the `$b` part is "a known abusive domain" (in another language it is drawn without the bold).
        let bold = "a known abusive domain";
        let subtitle = dc_intl::t("jnHyYU").to_owned();
        let bold_at = subtitle.find(bold);
        let subtitle_text = match bold_at {
            Some(at) => StyledText::new(subtitle.clone()).with_highlights([(
                at..at + bold.len(),
                gpui::HighlightStyle {
                    font_weight: Some(FontWeight(600.)),
                    ..Default::default()
                },
            )]),
            None => StyledText::new(subtitle.clone()),
        };
        let header = div()
            .relative()
            .flex_none()
            .w(px(HEADER_WIDTH as f32))
            .pt(px(28.))
            .pb(px(16.))
            .px(px(32.))
            .flex()
            .flex_col()
            .items_center()
            .child(
                img(gradient)
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .object_fit(gpui::ObjectFit::Fill),
            )
            .child(
                div()
                    .h(px(108.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .children(art.map(|art| img(art).w(px(192.)).h(px(108.)))),
            )
            .child(
                div()
                    .mt(px(24.))
                    .w_full()
                    .flex()
                    .justify_center()
                    .text_size(px(24.))
                    .line_height(px(32.))
                    .font_weight(FontWeight(600.))
                    .text_color(color("--text-strong"))
                    .child(dc_intl::t("2B3wj8")),
            )
            .child(
                div()
                    .mt(px(8.))
                    .w_full()
                    .text_center()
                    .text_size(px(16.))
                    .line_height(px(20.))
                    .text_color(color("--text-subtle"))
                    .child(subtitle_text),
            );
        let callout = div()
            .mx(px(32.))
            .p(px(16.))
            .rounded(px(8.))
            .border_1()
            .border_color(color("--border-subtle"))
            .max_h(px(144.))
            .overflow_hidden()
            .flex()
            .flex_wrap()
            .text_size(px(16.))
            .line_height(px(20.))
            .child(
                div()
                    .text_color(color("--text-muted"))
                    .child(format!("{}//", parts.protocol)),
            )
            .child(
                div()
                    .font_weight(FontWeight(600.))
                    .text_color(color("--text-default"))
                    .child(parts.host.clone()),
            )
            .child(div().text_color(color("--text-muted")).child(parts.rest));
        let footer = div().flex_none().px(px(32.)).py(px(16.)).flex().child(
            div()
                .id("dangerous-go-back")
                .flex_1()
                .h(px(40.))
                .rounded(px(8.))
                .border_1()
                .border_color(color("--control-primary-border-default"))
                .bg(color("--control-primary-background-default"))
                .hover(|style| style.bg(color("--control-primary-background-hover")))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .text_size(px(16.))
                .line_height(px(20.))
                .font_weight(FontWeight(500.))
                .text_color(color("--white"))
                .child(dc_intl::t("/g10LC"))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.leaving = None;
                    cx.notify();
                })),
        );
        let pose = crate::ui::motion::modal_pose("dangerous-link");
        let panel = div()
            .parity_with_border("dangerous-link-modal", 1.)
            .id("dangerous-link-modal")
            .opacity(pose.opacity)
            .paint_scale(pose.scale, gpui::point(0.5, 0.5))
            .occlude()
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(gpui::MouseButton::Middle, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(gpui::MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .on_click(|_, _, cx| cx.stop_propagation())
            .relative()
            .w(px(MODAL_WIDTH))
            .pt(px(8.))
            .pb(px(16.))
            .rounded(px(12.))
            .border_1()
            .border_color(color("--border-subtle"))
            .bg(color("--background-surface-high"))
            .shadow(vec![gpui::BoxShadow {
                color: gpui::hsla(0., 0., 0., 0.24),
                offset: gpui::point(px(0.), px(12.)),
                blur_radius: px(24.),
                spread_radius: px(0.),
                inset: false,
            }])
            .flex()
            .flex_col()
            .child(header)
            .child(div().flex_none().h(px(16.)))
            .child(callout)
            .child(div().flex_none().h(px(16.)))
            .child(footer)
            .child(
                div()
                    .id("dangerous-link-close")
                    .absolute()
                    .top(px(8.))
                    .right(px(8.))
                    .size(px(38.))
                    .rounded(px(8.))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon("modal_close", 20., "--text-strong"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.leaving = None;
                        cx.notify();
                    })),
            );
        deferred(
            div()
                .id("dangerous-link-layer")
                .occlude()
                .absolute()
                .inset_0()
                .bg(pose.dim(rgba(0x000000b8)))
                .flex()
                .items_center()
                .justify_center()
                .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_mouse_down(gpui::MouseButton::Middle, |_, _, cx| cx.stop_propagation())
                .on_mouse_down(gpui::MouseButton::Right, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(|this, _, _, cx| {
                    this.leaving = None;
                    cx.notify();
                }))
                .child(panel),
        )
        .with_priority(120)
        .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(domains: &[&str]) -> Hashes {
        let hex: Vec<serde_json::Value> = domains
            .iter()
            .map(|domain| {
                let digest = Sha256::digest(domain.as_bytes());
                serde_json::Value::String(digest.iter().map(|byte| format!("{byte:02x}")).collect())
            })
            .collect();
        parse_hashes(&serde_json::Value::Array(hex))
    }

    #[test]
    fn a_listed_domain_and_its_subdomains_are_blocked_by_the_listed_name() {
        // As the pinned client answered for these addresses.
        let hashes = list(&["discordgift.site", "discord-gift.com"]);
        let blocked = |url: &str| blocked_domain_in(&hashes, url);
        assert_eq!(
            blocked("https://discordgift.site/x").as_deref(),
            Some("discordgift.site")
        );
        assert_eq!(
            blocked("https://free.discordgift.site/x").as_deref(),
            Some("discordgift.site")
        );
        assert_eq!(
            blocked("https://a.b.discordgift.site").as_deref(),
            Some("discordgift.site")
        );
        assert_eq!(
            blocked("https://www.discord-gift.com").as_deref(),
            Some("discord-gift.com")
        );
        assert_eq!(
            blocked("https://DiscordGift.SITE/").as_deref(),
            Some("discordgift.site")
        );
        assert_eq!(
            blocked("http://discordgift.site:8080/").as_deref(),
            Some("discordgift.site")
        );
        assert_eq!(blocked("https://discordgift.site.example.com"), None);
        // The edge cases asked of the pinned client.
        for (url, want) in [
            ("https://discordgift.site./x", None),
            (
                "https://user:pw@discordgift.site/x",
                Some("discordgift.site"),
            ),
            ("https://evil.com\\@discordgift.site/", None),
            (
                "https://example.com@discordgift.site/",
                Some("discordgift.site"),
            ),
            ("https://discordgift.site@example.com/", None),
            ("discordgift.site", Some("discordgift.site")),
            ("HTTPS://DISCORDGIFT.SITE", None),
            ("ftp://discordgift.site/", None),
            ("https://[::1]/", None),
            ("https://discordgift.site#frag", Some("discordgift.site")),
            ("https://discordgift.site?x=1", Some("discordgift.site")),
        ] {
            assert_eq!(blocked(url).as_deref(), want, "{url}");
        }
        assert_eq!(blocked("https://example.com"), None);
    }

    #[test]
    fn the_list_reads_hex_digests_and_skips_anything_else() {
        let body = serde_json::json!([
            "00002ab0c0d8389e287380567293a8662bd6400d65ed956711da2d4395c46179",
            "00002ab0c0d8389e287380567293a8662bd6400d65ed956711da2d4395c461zz",
            "short",
            12,
        ]);
        assert_eq!(parse_hashes(&body).len(), 1);
        let raw = serde_json::to_vec(&body).unwrap();
        assert_eq!(parse_hashes_bytes(&raw).len(), 1);
    }

    #[test]
    fn disk_table_binary_search_matches_in_memory_lookup() {
        let domains = [
            "alpha-phish.example",
            "discord-gift.com",
            "discordgift.site",
            "zeta-scam.test",
        ];
        let hashes = list(&domains);
        let dir = std::env::temp_dir().join(format!(
            "cloudcord-bad-domains-test-{}",
            std::process::id()
        ));
        let path = dir.join("bad-domains.bin");
        let count = write_hashes_file(&path, &hashes, 1).expect("writes disk table");
        assert_eq!(count, domains.len());
        for url in [
            "https://alpha-phish.example/login",
            "https://free.discordgift.site/nitro",
            "https://www.discord-gift.com:8443/claim",
            "http://sub.zeta-scam.test?x=1",
            "https://example.com/",
            "https://discordgift.site.example.com",
            "https://discordgift.site./x",
            "ftp://discordgift.site/",
        ] {
            assert_eq!(
                blocked_domain_in_file(&path, count, url).expect("reads disk table"),
                blocked_domain_in(&hashes, url),
                "{url}"
            );
        }
        // Corrupt header is rejected as an I/O error rather than returning false positives.
        std::fs::write(&path, b"BADMAGIC\x01\x00\x00\x00").unwrap();
        assert!(blocked_domain_in_file(&path, count, "https://discordgift.site").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
