//! EquiTweaks UI hooks: 19 toggles wired across camera mirror, activity cards, compact role icons,
//! downloads, bullets, modal animations, onboarding, badges, spellcheck auto-correct, and more
//! (Equicord `src/equicordplugins/equiTweaks`, GPL-3.0-or-later).

use crate::editor::Editor;
use crate::plugins::equi_tweaks::{
    ID, apply_suggestion_casing, is_word_boundary_char, trailing_word_range,
};
use gpui::Context;
use serde_json::Value;

pub(in crate::ui) fn on() -> bool {
    !crate::plugins::bypassed() && crate::plugins::with(|s| s.is_on(ID))
}

fn flag(key: &str) -> bool {
    on() && crate::plugins::with(|s| s.value(ID, key) == Value::Bool(true))
}

/// Our own camera is drawn unmirrored (`video_tiles::mirrored`).
pub(in crate::ui) fn no_mirrored_camera() -> bool {
    flag("noMirroredCamera")
}

pub(in crate::ui) fn remove_activity_section() -> bool {
    flag("removeActivitySection")
}

pub(in crate::ui) fn show_your_own_activity_buttons() -> bool {
    flag("showYourOwnActivityButtons")
}

pub(in crate::ui) fn refresh_slash_commands() -> bool {
    flag("refreshSlashCommands")
}

pub(in crate::ui) fn force_role_icon() -> bool {
    flag("forceRoleIcon")
}

pub(in crate::ui) fn account_standing_button() -> bool {
    flag("accountStandingButton")
}

pub(in crate::ui) fn restore_file_download_button() -> bool {
    flag("restoreFileDownloadButton")
}

pub(in crate::ui) fn no_bullet_points() -> bool {
    flag("noBulletPoints")
}

pub(in crate::ui) fn no_modal_animation() -> bool {
    flag("noModalAnimation")
}

#[allow(dead_code)] // CloudCord does not automatically display adopt-tag coachmarks.
pub(in crate::ui) fn disable_adopt_tag_prompt() -> bool {
    flag("disableAdoptTagPrompt")
}

pub(crate) fn disable_holiday_notifications() -> bool {
    flag("disableHolidayNotifications")
}

pub(crate) fn json_gateway() -> bool {
    flag("jsonGateway")
}

pub(in crate::ui) fn hide_voice_indicator_for_muted_channels() -> bool {
    flag("hideVoiceIndicatorForMutedChannels")
}

pub(in crate::ui) fn no_onboarding() -> bool {
    flag("noOnboarding")
}

pub(in crate::ui) fn remove_channel_suggestions() -> bool {
    flag("removeChannelSuggestions")
}

pub(in crate::ui) fn show_all_badges() -> bool {
    flag("showAllBadges")
}

pub(in crate::ui) fn gif_picker_typing() -> bool {
    flag("gifPickerTyping")
}

pub(in crate::ui) fn auto_correct_enabled() -> bool {
    flag("enableAutoCorrect") && flag("autoCorrect")
}

/// Runs automatic spellcheck correction right after typing a whitespace/punctuation boundary.
pub(crate) fn maybe_auto_correct_after_insert(
    editor: &mut Editor,
    inserted: &str,
    cx: &mut Context<Editor>,
) {
    if !auto_correct_enabled() || !crate::spellcheck::is_enabled() {
        return;
    }
    let Some(last) = inserted.chars().next_back() else {
        return;
    };
    if !is_word_boundary_char(last) || inserted.chars().count() > 2 {
        return;
    }
    let Some(caret) = editor.collapsed_caret() else {
        return;
    };
    let text = editor.text().to_owned();
    let word_end = caret.saturating_sub(last.len_utf8());
    let Some(range) = trailing_word_range(&text, word_end) else {
        return;
    };
    let word = text[range.clone()].to_owned();
    if crate::spellcheck::has_learned_word(&word) {
        return;
    }
    let expected = word.clone();
    cx.spawn(async move |this, cx| {
        let suggestions = cx
            .background_executor()
            .spawn(async move {
                crate::spellcheck::ensure_languages();
                let mut miss = crate::spellcheck::service()
                    .check(expected.clone())
                    .recv()
                    .ok()?;
                if miss.is_empty() {
                    return None;
                }
                let range = miss.swap_remove(0);
                if range.start != 0 || range.end != expected.len() {
                    return None;
                }
                crate::spellcheck::service().suggest(&expected).recv().ok()
            })
            .await;
        if let Some(list) = suggestions
            && let Some(first) = list.first()
        {
            let replacement = apply_suggestion_casing(&word, first);
            if replacement != word {
                let _ = this.update(cx, |editor, cx| {
                    let current = editor.text();
                    if current.get(range.clone()) == Some(word.as_str()) {
                        editor.replace_range(range, &replacement, cx);
                    }
                });
            }
        }
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_state_disables_all_equitweaks_flags() {
        assert!(!on());
        assert!(!no_mirrored_camera());
        assert!(!remove_activity_section());
        assert!(!show_your_own_activity_buttons());
        assert!(!refresh_slash_commands());
        assert!(!force_role_icon());
        assert!(!account_standing_button());
        assert!(!restore_file_download_button());
        assert!(!no_bullet_points());
        assert!(!no_modal_animation());
        assert!(!disable_adopt_tag_prompt());
        assert!(!disable_holiday_notifications());
        assert!(!json_gateway());
        assert!(!hide_voice_indicator_for_muted_channels());
        assert!(!no_onboarding());
        assert!(!remove_channel_suggestions());
        assert!(!show_all_badges());
        assert!(!gif_picker_typing());
        assert!(!auto_correct_enabled());
    }
}
