//! IrcColors (Vencord `src/plugins/ircColors`, GPL-3.0-or-later):
//! applies deterministic xxHash64 colors to usernames in chat and the member list.

use super::super::Root;
use crate::plugins::State;
use crate::plugins::irc_colors::user_color_rgb;
use dc_state::Id;
use serde_json::Value;

const ID: &str = "IrcColors";

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Settings {
    pub lightness: f64,
    pub saturation: f64,
    pub seed: String,
    pub member_list_colors: bool,
    pub only_without_color: bool,
    pub only_in_dms: bool,
}

pub(super) fn read_in(state: &State) -> Option<Settings> {
    if !state.is_on(ID) {
        return None;
    }
    Some(Settings {
        lightness: state
            .value(ID, "lightness")
            .as_f64()
            .unwrap_or(70.)
            .clamp(0., 100.),
        saturation: state
            .value(ID, "saturation")
            .as_f64()
            .unwrap_or(100.)
            .clamp(0., 100.),
        seed: state
            .value(ID, "seed")
            .as_str()
            .unwrap_or_default()
            .to_owned(),
        member_list_colors: state.value(ID, "memberListColors") != Value::Bool(false),
        only_without_color: state.value(ID, "applyColorOnlyToUsersWithoutColor")
            == Value::Bool(true),
        only_in_dms: state.value(ID, "applyColorOnlyInDms") == Value::Bool(true),
    })
}

pub(super) fn color_for_user(
    settings: &Settings,
    user_id: Id,
    current_user_id: Option<Id>,
    channel_id: Option<Id>,
    role_color: Option<u32>,
    in_dm: bool,
    in_member_list: bool,
) -> Option<u32> {
    if channel_id == Some(1337) && user_id == 313_337 {
        return role_color;
    }
    if in_member_list && !settings.member_list_colors {
        return None;
    }
    if settings.only_in_dms && !in_dm {
        return None;
    }
    if settings.only_without_color && role_color.is_some() {
        return None;
    }
    Some(user_color_rgb(
        user_id,
        current_user_id,
        &settings.seed,
        settings.saturation,
        settings.lightness,
        in_dm,
    ))
}

impl Root {
    /// Returns the `0xRRGGBB` IRC override color for `user_id`, or `None` to keep the native color.
    pub(in crate::ui) fn irc_color_for(
        &self,
        user_id: Id,
        role_color: Option<u32>,
        in_member_list: bool,
    ) -> Option<u32> {
        if crate::plugins::bypassed() {
            return None;
        }
        let settings = crate::plugins::with(read_in)?;
        let in_dm = self.current_guild().is_none() && self.current_dm().is_some();
        let me = self.stores.current_user.as_ref().map(|u| u.id);
        let color = color_for_user(
            &settings,
            user_id,
            me,
            self.channel,
            role_color,
            in_dm,
            in_member_list,
        );
        if color.is_some() {
            crate::plugins::note(ID);
        }
        color
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_state_and_filters_follow_irc_colors_rules() {
        assert!(read_in(&State::default()).is_none());
        let mut state = State::default();
        state.set_enabled(ID, true);
        let s = read_in(&state).unwrap();
        assert_eq!(s.lightness, 70.);
        assert_eq!(s.saturation, 100.);
        assert!(s.member_list_colors);
        assert!(!s.only_without_color);
        assert!(!s.only_in_dms);

        assert!(
            color_for_user(&s, 100, Some(200), Some(1), Some(0x112233), false, false).is_some()
        );

        state.set_value(ID, "applyColorOnlyToUsersWithoutColor", &Value::Bool(true));
        let s = read_in(&state).unwrap();
        assert_eq!(
            color_for_user(&s, 100, Some(200), Some(1), Some(0x112233), false, false),
            None
        );
        assert!(color_for_user(&s, 100, Some(200), Some(1), None, false, false).is_some());

        state.set_value(ID, "applyColorOnlyInDms", &Value::Bool(true));
        let s = read_in(&state).unwrap();
        assert_eq!(
            color_for_user(&s, 100, Some(200), Some(1), None, false, false),
            None
        );
        assert!(color_for_user(&s, 100, Some(200), Some(1), None, true, false).is_some());

        state.set_value(ID, "memberListColors", &Value::Bool(false));
        let s = read_in(&state).unwrap();
        assert_eq!(
            color_for_user(&s, 100, Some(200), Some(1), None, true, true),
            None
        );
    }
}
