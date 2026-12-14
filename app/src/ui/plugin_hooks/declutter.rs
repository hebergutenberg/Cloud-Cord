//! Declutter (Equicord `src/equicordplugins/declutter`, GPL-3.0-or-later):
//! removes optional cosmetic and non-essential UI chrome when enabled.

use crate::plugins::State;
use serde_json::Value;

const ID: &str = "Declutter";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::ui) struct Settings {
    pub remove_avatar_decoration: bool,
    pub remove_nameplate: bool,
    pub remove_profile_effect: bool,
    pub remove_profile_frame: bool,
    pub remove_clan_tag: bool,
    pub remove_display_name_styles: bool,
    pub always_show_username: bool,
    pub remove_shop_above_dms: bool,
    pub remove_quests_above_dms: bool,
    pub remove_library_above_dms: bool,
    pub remove_family_center_above_dms: bool,
    pub remove_server_boost_info: bool,
    pub remove_billing_settings: bool,
    pub remove_gift_button: bool,
    pub remove_unavailable_emoji_picker: bool,
    pub remove_audio_menus: bool,
    pub remove_button_tooltips: bool,
    pub remove_account_popout_badges: bool,
    pub remove_account_popout_orbs: bool,
    pub remove_invisible_warning: bool,
}

pub(in crate::ui) fn read_in(state: &State) -> Option<Settings> {
    if crate::plugins::bypassed() || !state.is_on(ID) {
        return None;
    }
    Some(Settings {
        remove_avatar_decoration: state.value(ID, "removeAvatarDecoration") == Value::Bool(true),
        remove_nameplate: state.value(ID, "removeNameplate") == Value::Bool(true),
        remove_profile_effect: state.value(ID, "removeProfileEffect") == Value::Bool(true),
        remove_profile_frame: state.value(ID, "removeProfileFrame") == Value::Bool(true),
        remove_clan_tag: state.value(ID, "removeClanTag") == Value::Bool(true),
        remove_display_name_styles: state.value(ID, "removeDisplayNameStyles") == Value::Bool(true),
        always_show_username: state.value(ID, "alwaysShowUsername") == Value::Bool(true),
        remove_shop_above_dms: state.value(ID, "removeShopAboveDms") == Value::Bool(true),
        remove_quests_above_dms: state.value(ID, "removeQuestsAboveDms") == Value::Bool(true),
        remove_library_above_dms: state.value(ID, "removeLibraryAboveDms") == Value::Bool(true),
        remove_family_center_above_dms: state.value(ID, "removeFamilyCenterAboveDms")
            == Value::Bool(true),
        remove_server_boost_info: state.value(ID, "removeServerBoostInfo") == Value::Bool(true),
        remove_billing_settings: state.value(ID, "removeBillingSettings") == Value::Bool(true),
        remove_gift_button: state.value(ID, "removeGiftButton") == Value::Bool(true),
        remove_unavailable_emoji_picker: state.value(ID, "removeUnavailableEmojiPicker")
            == Value::Bool(true),
        remove_audio_menus: state.value(ID, "removeAudioMenus") == Value::Bool(true),
        remove_button_tooltips: state.value(ID, "removeButtonTooltips") == Value::Bool(true),
        remove_account_popout_badges: state.value(ID, "removeAccountPopoutBadges")
            == Value::Bool(true),
        remove_account_popout_orbs: state.value(ID, "removeAccountPopoutOrbs") == Value::Bool(true),
        remove_invisible_warning: state.value(ID, "removeInvisibleWarning") == Value::Bool(true),
    })
}

fn check(pred: impl FnOnce(Settings) -> bool) -> bool {
    let active = crate::plugins::with(read_in).is_some_and(pred);
    if active {
        crate::plugins::note(ID);
    }
    active
}

pub(in crate::ui) fn hides_avatar_decoration() -> bool {
    check(|s| s.remove_avatar_decoration)
}

pub(in crate::ui) fn hides_nameplate() -> bool {
    check(|s| s.remove_nameplate)
}

pub(in crate::ui) fn hides_profile_effect() -> bool {
    check(|s| s.remove_profile_effect)
}

pub(in crate::ui) fn hides_profile_frame() -> bool {
    check(|s| s.remove_profile_frame)
}

pub(in crate::ui) fn hides_clan_tag() -> bool {
    check(|s| s.remove_clan_tag)
}

pub(in crate::ui) fn hides_display_name_styles() -> bool {
    check(|s| s.remove_display_name_styles)
}

pub(in crate::ui) fn always_shows_username() -> bool {
    check(|s| s.always_show_username)
}

pub(in crate::ui) fn hides_home_link(link_id: &str) -> bool {
    check(|s| match link_id {
        "shop" => s.remove_shop_above_dms,
        "quests" => s.remove_quests_above_dms,
        "library" => s.remove_library_above_dms,
        "family-center" => s.remove_family_center_above_dms,
        _ => false,
    })
}

pub(in crate::ui) fn hides_server_boost_info() -> bool {
    check(|s| s.remove_server_boost_info)
}

pub(in crate::ui) fn hides_billing_settings() -> bool {
    check(|s| s.remove_billing_settings)
}

pub(in crate::ui) fn hides_gift_button() -> bool {
    check(|s| s.remove_gift_button)
}

pub(in crate::ui) fn hides_unavailable_emoji_picker() -> bool {
    check(|s| s.remove_unavailable_emoji_picker)
}

pub(in crate::ui) fn hides_audio_menus() -> bool {
    check(|s| s.remove_audio_menus)
}

pub(in crate::ui) fn hides_button_tooltips() -> bool {
    check(|s| s.remove_button_tooltips)
}

pub(in crate::ui) fn hides_account_badges() -> bool {
    check(|s| s.remove_account_popout_badges)
}

pub(in crate::ui) fn hides_account_orbs() -> bool {
    check(|s| s.remove_account_popout_orbs)
}

pub(in crate::ui) fn hides_invisible_warning() -> bool {
    check(|s| s.remove_invisible_warning)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_state_keeps_all_ui_elements_visible() {
        assert!(read_in(&State::default()).is_none());
        let mut st = State::default();
        st.set_enabled(ID, true);
        let settings = read_in(&st).expect("enabled");
        assert!(settings.remove_nameplate);
        assert!(settings.remove_gift_button);
        assert!(!settings.remove_avatar_decoration);
        assert!(!settings.remove_button_tooltips);
    }
}
