//! Husk (`src/equicordplugins/husk/index.tsx`, GPL-3.0-or-later):
//! resolves the configured custom emoji (optionally looking up by name in the active server first).

/// Resolves `(name, id)` for the reaction emoji given optional guild emoji matches.
pub(crate) fn resolve_emoji(
    find_in_server: bool,
    emoji_name: &str,
    emoji_id: &str,
    guild_emojis: &[(String, u64)],
) -> Option<(String, u64)> {
    let target_name = emoji_name.trim();
    if find_in_server
        && !target_name.is_empty()
        && let Some((name, id)) = guild_emojis
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(target_name))
    {
        return Some((name.clone(), *id));
    }
    let clean_id = emoji_id.trim().trim_end_matches('n');
    let parsed_id = clean_id.parse::<u64>().ok()?;
    let resolved_name = if target_name.is_empty() {
        "husk"
    } else {
        target_name
    };
    Some((resolved_name.to_owned(), parsed_id))
}

/// Formats `name:id` for Discord's custom-emoji reaction route path segment.
pub(crate) fn reaction_path_token(name: &str, id: u64) -> String {
    format!("{name}:{id}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_server_match_then_fallback_id() {
        let guild = vec![("Husk".to_owned(), 999)];
        assert_eq!(
            resolve_emoji(true, "husk", "1026532993923293184n", &guild),
            Some(("Husk".to_owned(), 999))
        );
        assert_eq!(
            resolve_emoji(false, "husk", "1026532993923293184n", &guild),
            Some(("husk".to_owned(), 1026532993923293184))
        );
        assert_eq!(
            reaction_path_token("husk", 1026532993923293184),
            "husk:1026532993923293184"
        );
    }
}
