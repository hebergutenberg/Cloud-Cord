//! ShowMeYourName (Vencord/Equicord `src/plugins/showMeYourName`, GPL-3.0-or-later):
//! formats custom combinations of custom nick, friend nick, server nick, display name, and username.

use super::super::{Root, color, name_styles, role_gradient};
use super::action_chip;
use crate::editor::{Editor, EditorEvent};
use crate::plugins::State;
use crate::plugins::show_me_your_name::{
    DEFAULT_COLOR, DEFAULT_TEMPLATE, FormatOptions, NameInputs, NameKey, ResolvedPart,
    all_custom_nicknames, custom_nickname, format_names, parse_template, remove_custom_nickname,
    resolve_color, set_custom_nickname,
};
use dc_state::{Id, User};
use gpui::{
    AnyElement, AppContext as _, Context, Entity, FontWeight, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, Subscription, div,
    prelude::FluentBuilder as _, px,
};
use serde_json::Value;
use std::cell::RefCell;

const ID: &str = "ShowMeYourName";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::ui) enum Place {
    Messages,
    Replies,
    Mentions,
    TypingIndicator,
    MemberList,
    SearchAutocomplete,
    ProfilePopout,
    VoiceChannels,
    Reactions,
}

#[derive(Clone, Debug)]
pub(in crate::ui) struct Settings {
    pub messages: bool,
    pub replies: bool,
    pub mentions: bool,
    pub typing_indicator: bool,
    pub member_list: bool,
    pub search_autocomplete: bool,
    pub profile_popout: bool,
    pub voice_channels: bool,
    pub reactions: bool,
    pub style_dm_list: bool,
    pub style_dm_messages: bool,
    pub style_friends_list: bool,
    pub style_active_now: bool,
    pub discriminators: bool,
    pub hide_default_at_sign: bool,
    pub truncate_all_in_streamer_mode: bool,
    pub remove_duplicates: bool,
    pub ignore_fonts: bool,
    pub ignore_effects: bool,
    pub animate_effects: bool,
    pub always_animate_effects: bool,
    pub gradient_glow: bool,
    pub name_separator: String,
    pub friend_only_in_dms: bool,
    pub custom_only_in_dms: bool,
    pub included_names: String,
    pub custom_name_color: String,
    pub friend_name_color: String,
    pub nickname_color: String,
    pub display_name_color: String,
    pub username_color: String,
    pub trigger_name_rerender: bool,
}

pub(in crate::ui) fn read_in(state: &State) -> Option<Settings> {
    if crate::plugins::bypassed() || !state.is_on(ID) {
        return None;
    }
    let text = |value: Value, default: &str| -> String {
        match value {
            Value::String(s) => s,
            _ => default.to_owned(),
        }
    };
    Some(Settings {
        messages: state.value(ID, "messages") == Value::Bool(true),
        replies: state.value(ID, "replies") == Value::Bool(true),
        mentions: state.value(ID, "mentions") == Value::Bool(true),
        typing_indicator: state.value(ID, "typingIndicator") == Value::Bool(true),
        member_list: state.value(ID, "memberList") == Value::Bool(true),
        search_autocomplete: state.value(ID, "searchAutocomplete") == Value::Bool(true),
        profile_popout: state.value(ID, "profilePopout") == Value::Bool(true),
        voice_channels: state.value(ID, "voiceChannels") == Value::Bool(true),
        reactions: state.value(ID, "reactions") == Value::Bool(true),
        style_dm_list: state.value(ID, "styleDirectMessagesList") == Value::Bool(true),
        style_dm_messages: state.value(ID, "styleDirectMessagesMessages") == Value::Bool(true),
        style_friends_list: state.value(ID, "styleFriendsList") == Value::Bool(true),
        style_active_now: state.value(ID, "styleActiveNow") == Value::Bool(true),
        discriminators: state.value(ID, "discriminators") == Value::Bool(true),
        hide_default_at_sign: state.value(ID, "hideDefaultAtSign") == Value::Bool(true),
        truncate_all_in_streamer_mode: state.value(ID, "truncateAllNamesWithStreamerMode")
            == Value::Bool(true),
        remove_duplicates: state.value(ID, "removeDuplicates") == Value::Bool(true),
        ignore_fonts: state.value(ID, "ignoreFonts") == Value::Bool(true),
        ignore_effects: state.value(ID, "ignoreEffects") == Value::Bool(true),
        animate_effects: state.value(ID, "animateEffects") == Value::Bool(true),
        always_animate_effects: state.value(ID, "alwaysAnimateEffects") == Value::Bool(true),
        gradient_glow: state.value(ID, "gradientGlow") == Value::Bool(true),
        name_separator: text(state.value(ID, "nameSeparator"), " "),
        friend_only_in_dms: state.value(ID, "friendNameOnlyInDirectMessages") == Value::Bool(true),
        custom_only_in_dms: state.value(ID, "customNameOnlyInDirectMessages") == Value::Bool(true),
        included_names: {
            let tpl = text(state.value(ID, "includedNames"), DEFAULT_TEMPLATE);
            if parse_template(&tpl).is_some() {
                tpl
            } else {
                DEFAULT_TEMPLATE.to_owned()
            }
        },
        custom_name_color: text(state.value(ID, "customNameColor"), DEFAULT_COLOR),
        friend_name_color: text(state.value(ID, "friendNameColor"), DEFAULT_COLOR),
        nickname_color: text(state.value(ID, "nicknameColor"), DEFAULT_COLOR),
        display_name_color: text(state.value(ID, "displayNameColor"), DEFAULT_COLOR),
        username_color: text(state.value(ID, "usernameColor"), DEFAULT_COLOR),
        trigger_name_rerender: state.value(ID, "triggerNameRerender") == Value::Bool(true),
    })
}

impl Settings {
    pub(in crate::ui) fn allows(&self, place: Place) -> bool {
        match place {
            Place::Messages => self.messages,
            Place::Replies => self.replies,
            Place::Mentions => self.mentions,
            Place::TypingIndicator => self.typing_indicator,
            Place::MemberList => self.member_list,
            Place::SearchAutocomplete => self.search_autocomplete,
            Place::ProfilePopout => self.profile_popout,
            Place::VoiceChannels => self.voice_channels,
            Place::Reactions => self.reactions,
        }
    }

    pub(in crate::ui) fn color_setting_for(&self, key: NameKey) -> &str {
        match key {
            NameKey::Custom => &self.custom_name_color,
            NameKey::Friend => &self.friend_name_color,
            NameKey::Nick => &self.nickname_color,
            NameKey::Display => &self.display_name_color,
            NameKey::User => &self.username_color,
        }
    }
}

pub(in crate::ui) fn current_settings() -> Option<Settings> {
    crate::plugins::with(read_in)
}

/// Revision-cached check for `ShowMeYourName`'s `alwaysAnimateEffects` switch without allocating per frame.
pub(in crate::ui) fn always_animate_effects() -> bool {
    if crate::plugins::bypassed() {
        return false;
    }
    thread_local! {
        static CACHE: std::cell::Cell<Option<(u64, bool)>> = const { std::cell::Cell::new(None) };
    }
    let rev = crate::plugins::revision();
    if let Some((cached_rev, on)) = CACHE.get()
        && cached_rev == rev
    {
        return on;
    }
    let on = crate::plugins::with(|state| {
        state.is_on(ID) && state.value(ID, "alwaysAnimateEffects") == Value::Bool(true)
    });
    CACHE.set(Some((rev, on)));
    on
}

#[derive(Default)]
struct CardState {
    user_id: Option<(Entity<Editor>, Subscription)>,
    nickname: Option<(Entity<Editor>, Subscription)>,
}

thread_local! {
    static CARD: RefCell<CardState> = RefCell::new(CardState::default());
}

type CardEditorSlot = fn(&mut CardState) -> &mut Option<(Entity<Editor>, Subscription)>;

fn card_editor(
    slot: CardEditorSlot,
    placeholder: &'static str,
    cx: &mut Context<Root>,
) -> Entity<Editor> {
    if let Some(existing) = CARD.with(|c| {
        let mut st = c.borrow_mut();
        slot(&mut st).as_ref().map(|(e, _)| e.clone())
    }) {
        return existing;
    }
    let editor = cx.new(|cx| {
        let mut style = super::super::editor_style();
        style.line_height = 20.;
        style.placeholder = "--input-placeholder-text-default".into();
        let mut ed = Editor::new(style, cx);
        ed.set_single_line(true);
        ed.set_placeholder(placeholder.to_owned());
        ed
    });
    let sub = cx.subscribe(&editor, |_, _, event: &EditorEvent, cx| {
        if matches!(event, EditorEvent::Edited | EditorEvent::Submit(_)) {
            cx.notify();
        }
    });
    CARD.with(|c| {
        let mut st = c.borrow_mut();
        *slot(&mut st) = Some((editor.clone(), sub));
    });
    editor
}

#[cfg(feature = "capture")]
pub(in crate::ui) fn card_editors() -> Vec<Entity<Editor>> {
    CARD.with(|c| {
        let st = c.borrow();
        let mut out = Vec::new();
        if let Some((e, _)) = &st.user_id {
            out.push(e.clone());
        }
        if let Some((e, _)) = &st.nickname {
            out.push(e.clone());
        }
        out
    })
}

impl Root {
    pub(in crate::ui) fn smyn_format_for(
        &self,
        user: &User,
        guild_override: Option<Id>,
        place: Place,
    ) -> Option<(Settings, crate::plugins::show_me_your_name::FormattedName)> {
        let settings = current_settings()?;
        if !settings.allows(place) {
            return None;
        }
        let guild_id = guild_override.or(self.guild);
        let in_guild = guild_id.is_some();
        let nick = guild_id
            .and_then(|g| self.stores.members.get(g, user.id))
            .and_then(|m| m.nick.as_deref());
        let friend = self.stores.friend_nickname(user.id);
        let custom = custom_nickname(user.id);
        let streamer_mode = self.pref_on("streamer_mode", false);
        let inputs = NameInputs {
            username: Some(user.username.as_str()),
            discriminator: (!user.discriminator.is_empty()).then_some(user.discriminator.as_str()),
            is_bot: user.bot,
            display: user.global_name.as_deref(),
            nick,
            friend,
            custom: custom.as_deref(),
            in_guild,
            streamer_mode,
        };
        let opts = FormatOptions {
            template: &settings.included_names,
            separator: &settings.name_separator,
            remove_duplicates: settings.remove_duplicates,
            discriminators: settings.discriminators,
            truncate_all_in_streamer_mode: settings.truncate_all_in_streamer_mode,
            friend_only_in_dms: settings.friend_only_in_dms,
            custom_only_in_dms: settings.custom_only_in_dms,
        };
        let formatted = format_names(&inputs, &opts);
        if formatted.parts.is_empty() {
            return None;
        }
        crate::plugins::note(ID);
        Some((settings, formatted))
    }

    pub(in crate::ui) fn smyn_first_name(
        &self,
        user: &User,
        guild_override: Option<Id>,
        place: Place,
    ) -> Option<String> {
        let (_, formatted) = self.smyn_format_for(user, guild_override, place)?;
        formatted.primary
    }

    pub(in crate::ui) fn smyn_plain_name(
        &self,
        user: &User,
        guild_override: Option<Id>,
        place: Place,
    ) -> Option<String> {
        let (_, formatted) = self.smyn_format_for(user, guild_override, place)?;
        (!formatted.plain.is_empty()).then_some(formatted.plain)
    }

    pub(in crate::ui) fn smyn_hide_reply_at(&self) -> bool {
        let Some(settings) = current_settings() else {
            return false;
        };
        if settings.replies && settings.hide_default_at_sign {
            crate::plugins::note(ID);
            true
        } else {
            false
        }
    }

    pub(in crate::ui) fn smyn_mention_label(&self, user: Option<&User>) -> String {
        let Some(user) = user else {
            return "@unknown-user".to_owned();
        };
        // The name the server shows, a nickname first, as the official mention does (`getName` of the guild).
        let Some(settings) = current_settings() else {
            return format!("@{}", self.guild_display_name(user));
        };
        if !settings.mentions {
            return format!("@{}", self.guild_display_name(user));
        }
        let name = self
            .smyn_plain_name(user, self.guild, Place::Mentions)
            .unwrap_or_else(|| self.guild_display_name(user));
        if settings.hide_default_at_sign {
            name
        } else {
            format!("@{name}")
        }
    }

    /// Formats a DM row's `name_styles::Display` mode respecting `styleDirectMessagesList`.
    pub(in crate::ui) fn smyn_dm_display_mode(
        &self,
        default_mode: name_styles::Display,
        hovered: bool,
        selected: bool,
    ) -> name_styles::Display {
        let Some(settings) = current_settings() else {
            return default_mode;
        };
        if !settings.style_dm_list && !hovered && !selected {
            return name_styles::Display::Font;
        }
        if settings.style_dm_list && !settings.ignore_effects && settings.always_animate_effects {
            return name_styles::Display::Animated;
        }
        default_mode
    }

    /// Renders multi-part author names for message headers and replies when `ShowMeYourName` is active.
    pub(in crate::ui) fn smyn_author_element(
        &self,
        key: String,
        user: &User,
        place: Place,
    ) -> Option<AnyElement> {
        let (settings, formatted) = self.smyn_format_for(user, self.guild, place)?;
        let role_rgb = self.role_color_of(user.id);
        let in_dm = self.current_guild().is_none() && self.current_dm().is_some();
        let default_rgb = 0xDCDDDEu32;
        let irc_active = self.irc_color_for(user.id, role_rgb, false).is_some();
        let sep = if settings.name_separator.is_empty() {
            " "
        } else {
            settings.name_separator.as_str()
        };
        let mut row = div().flex().items_center().min_w(px(0.));
        for (idx, part) in formatted.parts.iter().enumerate() {
            if idx > 0 {
                row = row.child(sep.to_owned());
            }
            let part_el = self.render_smyn_part(
                &key,
                idx,
                part,
                user,
                &settings,
                role_rgb,
                default_rgb,
                in_dm,
                irc_active,
            );
            row = row.child(part_el);
        }
        Some(row.into_any_element())
    }

    #[allow(clippy::too_many_arguments)]
    fn render_smyn_part(
        &self,
        key: &str,
        idx: usize,
        part: &ResolvedPart,
        user: &User,
        settings: &Settings,
        role_rgb: Option<u32>,
        default_rgb: u32,
        in_dm: bool,
        irc_active: bool,
    ) -> AnyElement {
        let _ = (
            settings.trigger_name_rerender,
            settings.style_friends_list,
            settings.style_active_now,
        );
        let full = format!("{}{}{}", part.prefix, part.text, part.suffix);
        if part.is_primary {
            let allow_effects = !settings.ignore_effects && (!in_dm || settings.style_dm_messages);
            if !irc_active
                && allow_effects
                && let Some(colors) = self.role_gradient_of(user)
                && self.name_styles(user, self.guild).is_none()
            {
                let animate = settings.always_animate_effects
                    || (settings.gradient_glow
                        && crate::ui::plugin_hooks::always_animate(
                            crate::ui::plugin_hooks::AnimatePart::ChatAndMemberGradients,
                        ));
                return role_gradient::name(full, colors)
                    .animate(animate)
                    .into_any_element();
            }
            let styles = if !allow_effects && settings.ignore_fonts {
                None
            } else {
                self.name_styles(user, self.guild)
            };
            let display_mode = if !allow_effects {
                name_styles::Display::Font
            } else if settings.always_animate_effects {
                name_styles::Display::Animated
            } else if in_dm {
                name_styles::Display::FontOnHover
            } else {
                name_styles::Display::Font
            };
            return name_styles::name(
                format!("{key}-smyn-{idx}"),
                full,
                styles.as_ref(),
                display_mode,
            )
            .into_any_element();
        }

        let spec = settings.color_setting_for(part.key);
        let rgb = resolve_color(spec, role_rgb, default_rgb);
        let animate_non_primary = !settings.ignore_effects && settings.animate_effects;
        if !settings.ignore_effects
            && let Some(colors) = self.role_gradient_of(user)
            && spec.trim().eq_ignore_ascii_case("role")
        {
            return role_gradient::name(full, colors)
                .animate(animate_non_primary || settings.always_animate_effects)
                .into_any_element();
        }
        div()
            .text_color(gpui::rgb(rgb))
            .child(if settings.ignore_fonts {
                full.into_any_element()
            } else {
                name_styles::name(
                    format!("{key}-smyn-sub-{idx}"),
                    full,
                    self.name_styles(user, self.guild).as_ref(),
                    if animate_non_primary {
                        name_styles::Display::Animated
                    } else {
                        name_styles::Display::Font
                    },
                )
                .into_any_element()
            })
            .into_any_element()
    }

    pub(in crate::ui) fn show_me_your_name_settings(&self, cx: &mut Context<Self>) -> AnyElement {
        let uid_ed = card_editor(|s| &mut s.user_id, "User ID", cx);
        let nick_ed = card_editor(|s| &mut s.nickname, "Custom nickname", cx);
        let entries = all_custom_nicknames();
        let mut rows = Vec::new();
        for (uid, nick) in entries {
            let rm_uid = uid.clone();
            rows.push(
                div()
                    .px(px(10.))
                    .py(px(6.))
                    .rounded(px(6.))
                    .bg(color("--background-base-lower"))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .text_size(px(13.))
                            .text_color(color("--text-strong"))
                            .child(format!("{uid}: {nick}")),
                    )
                    .child(
                        action_chip(
                            SharedString::from(format!("smyn-rm-{uid}")),
                            "Remove",
                            false,
                            false,
                        )
                        .on_click(cx.listener(move |_, _, _, cx| {
                            remove_custom_nickname(&rm_uid);
                            cx.notify();
                        })),
                    )
                    .into_any_element(),
            );
        }
        let add_uid = uid_ed.clone();
        let add_nick = nick_ed.clone();
        div()
            .pt(px(6.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .text_size(px(13.))
                    .font_weight(FontWeight(600.))
                    .text_color(color("--text-strong"))
                    .child("Custom Nicknames ({custom})"),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .w(px(150.))
                            .h(px(34.))
                            .px(px(10.))
                            .rounded(px(6.))
                            .bg(color("--input-background-default"))
                            .border_1()
                            .border_color(color("--input-border-default"))
                            .flex()
                            .items_center()
                            .child(uid_ed),
                    )
                    .child(
                        div()
                            .flex_1()
                            .h(px(34.))
                            .px(px(10.))
                            .rounded(px(6.))
                            .bg(color("--input-background-default"))
                            .border_1()
                            .border_color(color("--input-border-default"))
                            .flex()
                            .items_center()
                            .child(nick_ed),
                    )
                    .child(action_chip("smyn-add-nick", "Save", true, false).on_click(
                        cx.listener(move |_, _, _, cx| {
                            let raw_id = add_uid.read(cx).text().trim().to_owned();
                            let nick = add_nick.read(cx).text().trim().to_owned();
                            if let Ok(uid) = raw_id.parse::<u64>()
                                && !nick.is_empty()
                            {
                                set_custom_nickname(uid, &nick);
                                add_uid.update(cx, |e, _| e.set_text(""));
                                add_nick.update(cx, |e, _| e.set_text(""));
                                cx.notify();
                            }
                        }),
                    )),
            )
            .when(!rows.is_empty(), |this| {
                this.child(div().flex().flex_col().gap(px(4.)).children(rows))
            })
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_state_disables_all_places_and_formatting() {
        assert!(read_in(&State::default()).is_none());
        let mut st = State::default();
        st.set_enabled(ID, true);
        let cfg = read_in(&st).expect("enabled");
        assert!(cfg.allows(Place::Messages));
        assert!(cfg.allows(Place::MemberList));
        assert!(!cfg.hide_default_at_sign);
        assert_eq!(cfg.included_names, DEFAULT_TEMPLATE);
    }
}
