//! FakeProfileThemes (`src/plugins/fakeProfileThemes/index.tsx`, GPL-3.0-or-later):
//! decodes `[#primary,#secondary]` hidden 3y3 colors from profile bios and provides an editor generator.

use super::super::Root;
use super::super::color;
use crate::editor::Editor;
use crate::plugins::State;
use crate::plugins::client_theme::hex_to_u32;
use crate::plugins::fake_profile_themes::{
    decode_bio_colors, encode_profile_colors, resolve_colors, strip_3y3,
};
use dc_state::Id;
use gpui::{
    AnyElement, ClipboardItem, Context, Entity, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, div, linear_color_stop, linear_gradient, prelude::*, px,
    rgba,
};
use serde_json::Value;
use std::cell::RefCell;

const ID: &str = "FakeProfileThemes";

struct CardInputs {
    primary: Entity<Editor>,
    secondary: Entity<Editor>,
}

thread_local! {
    static CARD_INPUTS: RefCell<Option<CardInputs>> = const { RefCell::new(None) };
}

fn read_in(state: &State) -> Option<bool> {
    if !state.is_on(ID) {
        return None;
    }
    Some(state.value(ID, "nitroFirst") != Value::Bool(false))
}

pub(in crate::ui) fn enabled_nitro_first() -> Option<bool> {
    if crate::plugins::bypassed() {
        return None;
    }
    crate::plugins::with(read_in)
}

fn bio_for_guild(body: &Value, guild: Option<Id>) -> Option<&str> {
    let for_guild = guild.is_some_and(|g| {
        body["guild_member_profile"]["guild_id"].as_str() == Some(g.to_string().as_str())
    });
    if for_guild
        && let Some(bio) = body["guild_member_profile"]["bio"].as_str()
        && decode_bio_colors(bio).is_some()
    {
        return Some(bio);
    }
    body["user_profile"]["bio"].as_str()
}

/// Applies FakeProfileThemes overrides over `nitro` colors returned by `profile_theme::profile_colours`.
pub(in crate::ui) fn profile_colors(
    body: &Value,
    nitro: Option<(u32, u32)>,
    guild: Option<Id>,
) -> Option<(u32, u32)> {
    let Some(nitro_first) = enabled_nitro_first() else {
        return nitro;
    };
    let bio_colors = bio_for_guild(body, guild).and_then(decode_bio_colors);
    resolve_colors(nitro, bio_colors, nitro_first)
}

/// Strips hidden 3y3 theme tags from displayed bio strings when the plugin is enabled.
pub(in crate::ui) fn visible_bio(bio: &str) -> std::borrow::Cow<'_, str> {
    if enabled_nitro_first().is_none() {
        return std::borrow::Cow::Borrowed(bio);
    }
    if bio.chars().any(|ch| matches!(ch as u32, 0xe0000..=0xe007f)) {
        std::borrow::Cow::Owned(strip_3y3(bio))
    } else {
        std::borrow::Cow::Borrowed(bio)
    }
}

impl Root {
    pub(in crate::ui) fn fake_profile_themes_settings(&self, cx: &mut Context<Self>) -> AnyElement {
        let (primary, secondary) = CARD_INPUTS.with(|cell| {
            let mut slot = cell.borrow_mut();
            if let Some(existing) = slot.as_ref() {
                return (existing.primary.clone(), existing.secondary.clone());
            }
            let primary = cx.new(|cx| {
                let mut e = Editor::new(super::super::editor_style(), cx);
                e.set_text("#5865F2");
                e
            });
            let secondary = cx.new(|cx| {
                let mut e = Editor::new(super::super::editor_style(), cx);
                e.set_text("#EB459E");
                e
            });
            *slot = Some(CardInputs {
                primary: primary.clone(),
                secondary: secondary.clone(),
            });
            (primary, secondary)
        });
        let p_hex = hex_to_u32(primary.read(cx).text()).unwrap_or(0x5865f2);
        let s_hex = hex_to_u32(secondary.read(cx).text()).unwrap_or(0xeb459e);
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .h(px(28.))
                    .w_full()
                    .rounded(px(8.))
                    .bg(linear_gradient(
                        90.,
                        linear_color_stop(rgba((p_hex << 8) | 0xff), 0.),
                        linear_color_stop(rgba((s_hex << 8) | 0xff), 1.),
                    )),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .w(px(110.))
                            .px(px(8.))
                            .py(px(4.))
                            .rounded(px(6.))
                            .bg(color("--input-background-default"))
                            .border_1()
                            .border_color(color("--input-border-default"))
                            .child(primary.clone()),
                    )
                    .child(
                        div()
                            .w(px(110.))
                            .px(px(8.))
                            .py(px(4.))
                            .rounded(px(6.))
                            .bg(color("--input-background-default"))
                            .border_1()
                            .border_color(color("--input-border-default"))
                            .child(secondary.clone()),
                    )
                    .child(
                        super::action_chip("fake-profile-themes-copy", "Copy 3y3", true, false)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let p = hex_to_u32(primary.read(cx).text()).unwrap_or(0x5865f2);
                                let s = hex_to_u32(secondary.read(cx).text()).unwrap_or(0xeb459e);
                                let payload = encode_profile_colors(p, s);
                                cx.write_to_clipboard(ClipboardItem::new_string(payload));
                                this.put_app_toast(
                                    "Copied 3y3 profile colors.".to_owned(),
                                    true,
                                    cx,
                                );
                            })),
                    ),
            )
            .into_any_element()
    }

    pub(in crate::ui) fn fake_profile_themes_copy_from_editor(
        &mut self,
        colors: [u32; 2],
        cx: &mut Context<Self>,
    ) {
        let encoded = encode_profile_colors(colors[0], colors[1]);
        cx.write_to_clipboard(ClipboardItem::new_string(encoded));
        self.put_app_toast("Copied 3y3 colors to clipboard.".to_owned(), true, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn off_state_and_priority_follow_fake_profile_themes() {
        let mut state = State::default();
        assert_eq!(read_in(&state), None);
        state.set_enabled(ID, true);
        assert_eq!(read_in(&state), Some(true));
        state.set_value(ID, "nitroFirst", &json!(false));
        assert_eq!(read_in(&state), Some(false));
    }
}
