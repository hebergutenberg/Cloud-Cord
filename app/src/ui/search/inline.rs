//! Inline completion changes only the filter at the caret.
use super::*;
use std::ops::Range;

struct Active<'a> {
    key: &'a str,
    needle: &'a str,
    range: Range<usize>,
}

fn active_at(text: &str, caret: usize) -> Option<Active<'_>> {
    let prefix = text.get(..caret)?;
    let colon = prefix.rfind(':')?;
    let start = prefix[..colon]
        .trim_end_matches(|c: char| !c.is_whitespace())
        .len();
    let key = &prefix[start..colon];
    if !matches!(key, "from" | "mentions" | "in" | "has") {
        return None;
    }
    let raw = &prefix[colon + 1..];
    if raw.trim_start().contains(char::is_whitespace) {
        return None;
    }
    let end = text[caret..]
        .find(char::is_whitespace)
        .map_or(text.len(), |offset| caret + offset);
    Some(Active {
        key,
        needle: raw.trim_start(),
        range: start..end,
    })
}

pub(super) fn insert_operator(editor: &mut Editor, operator: &str, cx: &mut Context<Editor>) {
    let caret = editor.collapsed_caret().unwrap_or(editor.text().len());
    let space = if editor.text()[..caret].ends_with(|c: char| !c.is_whitespace()) {
        " "
    } else {
        ""
    };
    editor.insert(&format!("{space}{operator}"), cx);
}

struct Choice {
    label: String,
    value: String,
    user: Option<Id>,
}

impl Root {
    pub(super) fn active_search_filter(&self, cx: &Context<Self>) -> Option<&'static str> {
        let field = self.search.as_ref()?.field.read(cx);
        match active_at(field.text(), field.collapsed_caret()?)?.key {
            "from" => Some("From"),
            "mentions" => Some("Mentions"),
            "in" => Some("In"),
            "has" => Some("Has"),
            _ => None,
        }
    }

    fn search_people(&self) -> impl Iterator<Item = &dc_state::User> {
        self.stores
            .current_user
            .iter()
            .chain(self.stores.users.values())
    }

    pub(in crate::ui) fn search_user_id(&self, value: &str) -> Option<Id> {
        let name = value.to_lowercase();
        value
            .parse::<Id>()
            .ok()
            .or_else(|| {
                self.search_people()
                    .find(|u| u.username.to_lowercase() == name)
                    .map(|u| u.id)
            })
            .or_else(|| {
                self.current_guild().and_then(|guild| {
                    self.stores
                        .members
                        .of(guild.id)
                        .iter()
                        .find(|m| {
                            m.user.username.eq_ignore_ascii_case(value)
                                || m.nick.as_ref().is_some_and(|n| n.to_lowercase() == name)
                        })
                        .map(|m| m.user.id)
                })
            })
            .or_else(|| {
                self.search_people()
                    .find(|u| u.display_name().to_lowercase() == name)
                    .map(|u| u.id)
            })
    }

    pub(in crate::ui) fn search_channel_id(&self, value: &str) -> Option<Id> {
        let name = value.to_lowercase();
        if let Some(guild) = self.current_guild() {
            // The name as Ctrl+F writes it (`general~1` for the second of a name), then any case, then a thread.
            return super::prefill::guild_channel_names(guild)
                .into_iter()
                .find(|(_, known)| known == value)
                .map(|(id, _)| id)
                .or_else(|| {
                    guild
                        .channels
                        .iter()
                        .find(|ch| ch.name.to_lowercase() == name || value.parse() == Ok(ch.id))
                        .map(|ch| ch.id)
                })
                .or_else(|| {
                    guild
                        .threads
                        .iter()
                        .find(|thread| thread.name == value || value.parse() == Ok(thread.id))
                        .map(|thread| thread.id)
                });
        }
        self.stores
            .private_channels
            .iter()
            .find(|dm| {
                value.parse() == Ok(dm.id)
                    || self
                        .stores
                        .dm_recipient(dm)
                        .is_some_and(|u| u.username.eq_ignore_ascii_case(value))
                    || self.private_channel_name(dm).to_lowercase() == name
            })
            .map(|dm| dm.id)
    }

    fn choices(&self, active: &Active) -> Vec<Choice> {
        let needle = active.needle.trim_start_matches('#').to_lowercase();
        let matches = |s: &str| s.to_lowercase().contains(&needle);
        let mut options = Vec::new();
        match active.key {
            "from" | "mentions" => {
                let dm = self.current_dm();
                let me = self.stores.current_user.as_ref().map(|u| u.id);
                let mut people = |u: &dc_state::User, label: &str| {
                    if matches(label) || matches(&u.username) || matches(u.display_name()) {
                        options.push(Choice {
                            label: label.to_owned(),
                            value: u.username.clone(),
                            user: Some(u.id),
                        });
                    }
                };
                if let Some(guild) = self.current_guild() {
                    for member in self.stores.members.of(guild.id) {
                        people(
                            &member.user,
                            member
                                .nick
                                .as_deref()
                                .unwrap_or_else(|| member.user.display_name()),
                        );
                    }
                } else if let Some(dm) = dm {
                    for u in dm
                        .recipients
                        .iter()
                        .filter_map(|id| self.stores.users.get(id))
                        .chain(self.stores.current_user.iter())
                    {
                        people(u, &self.dm_display_name(u));
                    }
                }
                if self.search_all_dms() {
                    for u in self.search_people() {
                        people(u, u.display_name());
                    }
                }
                options.sort_by_key(|c| {
                    (
                        !dm.is_some_and(|d| {
                            c.user
                                .is_some_and(|id| d.recipients.contains(&id) || Some(id) == me)
                        }),
                        c.value.to_lowercase() != needle,
                        c.label.to_lowercase(),
                        c.user,
                    )
                });
                let mut seen = std::collections::HashSet::new();
                options.retain(|c| seen.insert(c.user));
            }
            "in" => {
                if let Some(guild) = self.current_guild() {
                    options.extend(
                        guild
                            .channels
                            .iter()
                            .filter(|ch| !ch.name.is_empty() && matches(&ch.name))
                            .map(|ch| Choice {
                                label: format!("#{}", ch.name),
                                value: ch.name.clone(),
                                user: None,
                            }),
                    );
                } else {
                    options.extend(
                        self.stores
                            .private_channels
                            .iter()
                            .filter(|ch| self.search_all_dms() || Some(ch.id) == self.channel)
                            .filter_map(|ch| {
                                let label = self.private_channel_name(ch);
                                let user = self.stores.dm_recipient(ch);
                                (matches(&label) || user.is_some_and(|u| matches(&u.username)))
                                    .then(|| Choice {
                                        label,
                                        value: user.map_or_else(
                                            || ch.id.to_string(),
                                            |u| u.username.clone(),
                                        ),
                                        user: user.map(|u| u.id),
                                    })
                            }),
                    );
                }
            }
            "has" => options.extend(
                crate::ui::search_filters::HAS
                    .iter()
                    .filter(|v| matches(v))
                    .map(|v| Choice {
                        label: dc_intl::tr(v).to_owned(),
                        value: (*v).to_owned(),
                        user: None,
                    }),
            ),
            _ => {}
        }
        options.truncate(10);
        options
    }

    fn accept_inline_choice(
        &mut self,
        range: Range<usize>,
        token: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(search) = &self.search {
            search.field.update(cx, |f, cx| {
                // Consume an existing separator too, so Enter after a middle-of-query completion
                // starts the search instead of accepting the same suggestion again.
                let separator = f.text()[range.end..]
                    .chars()
                    .next()
                    .filter(|c| c.is_whitespace())
                    .map_or(0, char::len_utf8);
                f.replace_range(range.start..range.end + separator, &format!("{token} "), cx);
            });
        }
        self.focus_search(window, cx);
    }

    pub(in crate::ui) fn inline_search_key(
        &mut self,
        keys: &gpui::Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !matches!(keys.key.as_str(), "up" | "down" | "enter" | "tab")
            || keys.modifiers.modified()
        {
            return false;
        }
        let Some(search) = self.search.as_ref() else {
            return false;
        };
        let field = search.field.read(cx);
        if !search.focused || !gpui::Focusable::focus_handle(field, cx).is_focused(window) {
            return false;
        }
        let Some(active) = field
            .collapsed_caret()
            .and_then(|c| active_at(field.text(), c))
        else {
            return false;
        };
        let choices = self.choices(&active);
        if choices.is_empty() {
            return false;
        }
        let index = search.selected_option.min(choices.len() - 1);
        if keys.key == "up" || keys.key == "down" {
            self.search.as_mut().unwrap().selected_option = if keys.key == "up" {
                (index + choices.len() - 1) % choices.len()
            } else {
                (index + 1) % choices.len()
            };
            cx.notify();
        } else {
            self.accept_inline_choice(
                active.range,
                &format!("{}:{}", active.key, choices[index].value),
                window,
                cx,
            );
        }
        true
    }

    pub(super) fn inline_search_rows(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(search) = &self.search else {
            return vec![];
        };
        let field = search.field.read(cx);
        let text = field.text().to_owned();
        let row = |id: String| {
            div()
                .id(SharedString::from(id))
                .px(px(8.))
                .h(px(34.))
                .flex_none()
                .flex()
                .items_center()
                .gap(px(8.))
                .rounded(px(6.))
                .text_size(px(14.))
                .text_color(color("--text-strong"))
                .cursor_pointer()
                .hover(|s| s.bg(color("--interactive-background-hover")))
                .on_mouse_down(gpui::MouseButton::Left, |_, window, _| {
                    window.prevent_default()
                })
        };
        if let Some(active) = field.collapsed_caret().and_then(|c| active_at(&text, c)) {
            let options = self.choices(&active);
            let mut rows = vec![
                div()
                    .px(px(8.))
                    .text_size(px(12.))
                    .text_color(color("--text-subtle"))
                    .child(dc_intl::tr(
                        self.active_search_filter(cx).unwrap_or("Filters"),
                    ))
                    .into_any_element(),
            ];
            for (i, option) in options.into_iter().enumerate() {
                let range = active.range.clone();
                let token = format!("{}:{}", active.key, option.value);
                let avatar = option
                    .user
                    .and_then(|id| self.images.get(&avatar_source(&self.user_of(id)).0))
                    .cloned();
                rows.push(
                    row(format!("search-completion-{i}"))
                        .when(i == search.selected_option, |r| {
                            r.bg(color("--background-mod-normal"))
                        })
                        .children(avatar.map(|a| img(a).size(px(20.)).rounded_full()))
                        .child(option.label.clone())
                        .when(option.user.is_some() && option.value != option.label, |r| {
                            r.child(div().text_color(color("--text-subtle")).child(option.value))
                        })
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.accept_inline_choice(range.clone(), &token, window, cx)
                        }))
                        .into_any_element(),
                );
            }
            if rows.len() == 1 {
                rows.push(
                    div()
                        .px(px(8.))
                        .child(dc_intl::tr("No items to show"))
                        .into_any_element(),
                );
            }
            return rows;
        }
        let mut rows = Vec::new();
        if !text.trim().is_empty() {
            let query = text.clone();
            rows.push(
                row("search-current-query".into())
                    .child(icon("search", 18., "--text-subtle"))
                    // `rCnaoo`: the typed text in bold, without quotes (`WoiGrV` is the row's aria label).
                    .child({
                        let mut label = String::new();
                        let mut highlights = Vec::new();
                        for (part, tag) in dc_intl::format_runs("rCnaoo", &[("value", text.trim().into())]) {
                            let start = label.len();
                            label.push_str(&part);
                            if tag.as_deref() == Some("$b") {
                                highlights.push((
                                    start..label.len(),
                                    gpui::HighlightStyle {
                                        font_weight: Some(gpui::FontWeight::BOLD),
                                        ..Default::default()
                                    },
                                ));
                            }
                        }
                        gpui::StyledText::new(label).with_highlights(highlights)
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.run_search(query.clone(), cx);
                    }))
                    .into_any_element(),
            );
            if !self.search_all_dms() {
                return rows;
            }
        }
        rows.extend(self.current_dm().map(|dm| {
            let label = self.private_channel_name(dm);
            let token = format!(
                "in:{}",
                self.stores
                    .dm_recipient(dm)
                    .map_or_else(|| dm.id.to_string(), |u| u.username.clone())
            );
            row("search-current-dm".into())
                .child(icon("search", 18., "--text-subtle"))
                .child(dc_intl::t!("VGEH/0", channelName = label))
                .on_click(cx.listener(move |this, _, window, cx| {
                    if text.trim().is_empty() {
                        this.accept_inline_choice(0..0, &token, window, cx);
                    } else {
                        let query = format!("{token} {text}");
                        if let Some(search) = &this.search {
                            search.field.update(cx, |f, cx| {
                                f.set_text(&query);
                                cx.notify();
                            });
                        }
                        this.run_search(query, cx);
                    }
                }))
                .into_any_element()
        }));
        rows
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn completing_at_the_caret_keeps_surrounding_words_and_filters() {
        let q = "önce from:  löre has:image sonra";
        let a = active_at(q, q.find("re has").unwrap() + 2).unwrap();
        assert_eq!((a.key, a.needle), ("from", "löre"));
        let mut next = q.to_owned();
        next.replace_range(a.range, "from:lorean");
        assert_eq!(next, "önce from:lorean has:image sonra");
        assert!(active_at("from:lorean ", 12).is_none());
        assert!(active_at("https://test", 12).is_none());
    }
}
