//! Pure helpers for ToastNotifications (`src/equicordplugins/toastNotifications`, GPL-3.0-or-later):
//! comma-separated snowflake ID allow/ignore filters and corner anchor layout rules.

use dc_state::Id;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ToastPosition {
    BottomLeft,
    TopLeft,
    TopRight,
    BottomRight,
}

impl ToastPosition {
    pub(crate) fn parse(raw: &str) -> Self {
        match raw {
            "top-left" => Self::TopLeft,
            "top-right" => Self::TopRight,
            "bottom-right" => Self::BottomRight,
            _ => Self::BottomLeft,
        }
    }
}

/// Parse a comma-separated list of Discord snowflake IDs (17..=20 ASCII digits).
pub(crate) fn parse_id_list(raw: &str) -> Vec<Id> {
    raw.split(',')
        .map(str::trim)
        .filter(|tok| (17..=20).contains(&tok.len()) && tok.bytes().all(|b| b.is_ascii_digit()))
        .filter_map(|tok| tok.parse::<Id>().ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_snowflake_csv_lists_and_positions() {
        let ids = parse_id_list("12345678901234567, bad, 987654321098765432");
        assert_eq!(ids, vec![12345678901234567, 987654321098765432]);
        assert_eq!(ToastPosition::parse("top-right"), ToastPosition::TopRight);
        assert_eq!(ToastPosition::parse("other"), ToastPosition::BottomLeft);
    }
}
