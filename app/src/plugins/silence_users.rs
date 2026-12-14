//! SilenceUsers (Equicord `src/equicordplugins/silenceUsers`, GPL-3.0-or-later):
//! silences `@mention` pings and mention badge counts from comma-separated user IDs.

use dc_state::Id;

/// Parses comma-separated snowflake user IDs from `mutedUserIds`.
pub(crate) fn parse_muted_ids(raw: &str) -> Vec<Id> {
    raw.split(',')
        .filter_map(|part| part.trim().parse::<Id>().ok())
        .filter(|id| *id != 0)
        .collect()
}

pub(crate) fn is_user_silenced_in(raw: &str, user_id: Id) -> bool {
    parse_muted_ids(raw).contains(&user_id)
}

/// Adds or removes `user_id` from a comma-separated `mutedUserIds` list.
pub(crate) fn toggle_muted_id_in(raw: &str, user_id: Id) -> String {
    let mut ids = parse_muted_ids(raw);
    if let Some(pos) = ids.iter().position(|id| *id == user_id) {
        ids.remove(pos);
    } else if user_id != 0 {
        ids.push(user_id);
    }
    ids.into_iter()
        .map(|id| id.to_string())
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_comma_separated_user_ids_and_ignores_invalid() {
        let ids = parse_muted_ids(" 111 , abc, 222, , 0, 333 ");
        assert_eq!(ids, vec![111, 222, 333]);
        assert!(is_user_silenced_in("111, 222", 222));
        assert!(!is_user_silenced_in("111, 222", 999));
    }
}
