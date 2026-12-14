//! StickerBlocker (Equicord `src/equicordplugins/stickerBlocker`, GPL-3.0-or-later):
//! manages comma-separated blocked sticker IDs and toggle updates.

use dc_state::Id;

pub(crate) fn is_blocked_in(raw: &str, sticker_id: Id) -> bool {
    let needle = sticker_id.to_string();
    raw.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .any(|item| item == needle)
}

pub(crate) fn toggle_in(raw: &str, sticker_id: Id) -> String {
    let needle = sticker_id.to_string();
    let mut list: Vec<String> = raw
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect();
    if let Some(pos) = list.iter().position(|item| item == &needle) {
        list.remove(pos);
    } else {
        list.push(needle);
    }
    list.join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checks_and_toggles_blocked_stickers() {
        let once = toggle_in("", 42);
        assert_eq!(once, "42");
        assert!(is_blocked_in(&once, 42));

        let twice = toggle_in(&once, 99);
        assert_eq!(twice, "42, 99");
        assert!(is_blocked_in(&twice, 99));

        let unblocked = toggle_in(&twice, 42);
        assert_eq!(unblocked, "99");
        assert!(!is_blocked_in(&unblocked, 42));
    }
}
