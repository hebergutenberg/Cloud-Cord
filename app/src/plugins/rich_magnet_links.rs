//! RichMagnetLinks (`src/equicordplugins/richMagnetLinks/index.tsx`, GPL-3.0-or-later):
//! parses `magnet:?` links into structured torrent metadata and inline display chips.

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct MagnetInfo {
    pub raw: String,
    pub display_name: Option<String>,
    pub info_hash: Option<String>,
    pub tracker_count: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum MagnetSegment<'a> {
    Plain(&'a str),
    Magnet { raw: &'a str, label: String },
}

fn percent_decode(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                if let (Some(h), Some(l)) = (
                    (bytes[i + 1] as char).to_digit(16),
                    (bytes[i + 2] as char).to_digit(16),
                ) {
                    out.push(((h << 4) | l) as u8);
                    i += 3;
                    continue;
                }
                out.push(bytes[i]);
                i += 1;
            }
            other => {
                out.push(other);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Parses a `magnet:?...` URI into display name, info hash, and tracker count.
pub(crate) fn parse_magnet(uri: &str) -> Option<MagnetInfo> {
    let body = uri.strip_prefix("magnet:?")?;
    if body.is_empty() {
        return None;
    }
    let mut display_name = None;
    let mut info_hash = None;
    let mut tracker_count = 0usize;
    for pair in body.split('&') {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        match k {
            "dn" if !v.is_empty() && display_name.is_none() => {
                let decoded = percent_decode(v);
                if !decoded.trim().is_empty() {
                    display_name = Some(decoded);
                }
            }
            "xt" => {
                if let Some(hash) = v.strip_prefix("urn:btih:") {
                    info_hash = Some(hash.to_owned());
                } else if let Some(hash) = v.strip_prefix("urn:btmh:") {
                    info_hash = Some(hash.to_owned());
                }
            }
            "tr" if !v.is_empty() => tracker_count += 1,
            _ => {}
        }
    }
    if display_name.is_none() && info_hash.is_none() {
        return None;
    }
    Some(MagnetInfo {
        raw: uri.to_owned(),
        display_name,
        info_hash,
        tracker_count,
    })
}

/// Formats the chip label shown inline in messages (`dn` or short hash + tracker badge).
pub(crate) fn format_magnet_label(info: &MagnetInfo) -> String {
    let base = info
        .display_name
        .as_deref()
        .or_else(|| {
            info.info_hash
                .as_deref()
                .map(|h| if h.len() > 12 { &h[..12] } else { h })
        })
        .unwrap_or("magnet");
    if info.tracker_count > 0 {
        format!("{base} ({}t)", info.tracker_count)
    } else {
        base.to_owned()
    }
}

/// Splits plain text into regular text segments and parsed `magnet:?` chip segments.
pub(crate) fn split_magnet_segments(text: &str) -> Vec<MagnetSegment<'_>> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    let mut plain_start = 0usize;
    while let Some(rel) = text[pos..].find("magnet:?") {
        let start = pos + rel;
        let preceded_ok = start == 0
            || text[..start]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_whitespace() || matches!(c, '(' | '<' | '[' | '"' | '\''));
        let rest = &text[start..];
        let end_rel = rest
            .find(|c: char| c.is_whitespace() || matches!(c, '>' | ')' | ']' | '"' | '\''))
            .unwrap_or(rest.len());
        let raw = rest[..end_rel].trim_end_matches([',', '.', ';']);
        let actual_end = start + raw.len();
        if preceded_ok && let Some(info) = parse_magnet(raw) {
            if start > plain_start {
                out.push(MagnetSegment::Plain(&text[plain_start..start]));
            }
            out.push(MagnetSegment::Magnet {
                raw,
                label: format_magnet_label(&info),
            });
            plain_start = actual_end;
            pos = actual_end;
            continue;
        }
        pos = start + "magnet:?".len();
    }
    if plain_start < text.len() {
        out.push(MagnetSegment::Plain(&text[plain_start..]));
    }
    if out.is_empty() && !text.is_empty() {
        out.push(MagnetSegment::Plain(text));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_splits_magnet_links() {
        let uri = "magnet:?xt=urn:btih:0123456789abcdef&dn=Ubuntu+24.04%20Desktop.iso&tr=udp://a&tr=udp://b";
        let info = parse_magnet(uri).unwrap();
        assert_eq!(
            info.display_name.as_deref(),
            Some("Ubuntu 24.04 Desktop.iso")
        );
        assert_eq!(info.tracker_count, 2);
        assert_eq!(format_magnet_label(&info), "Ubuntu 24.04 Desktop.iso (2t)");

        let text = format!("Get {uri} here");
        let segs = split_magnet_segments(&text);
        assert_eq!(segs.len(), 3);
        assert!(matches!(segs[0], MagnetSegment::Plain("Get ")));
        assert!(matches!(
            &segs[1],
            MagnetSegment::Magnet { raw, label }
                if *raw == uri && label == "Ubuntu 24.04 Desktop.iso (2t)"
        ));
        assert!(matches!(segs[2], MagnetSegment::Plain(" here")));
    }
}
