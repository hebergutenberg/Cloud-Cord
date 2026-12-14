//! DraftNavigator (Equicord `src/equicordplugins/draftNavigator`, GPL-3.0-or-later):
//! searchable dialog listing unsent channel and DM drafts to preview and jump to them.

use super::super::modal::{self, Spec, Tone};
use super::super::tooltip::{Side, Tip};
use super::super::{Root, color};
use super::action_chip;
use crate::editor::{Editor, EditorEvent};
use crate::plugins::State;
use dc_state::Id;
use dc_state::draft::DraftType;
use gpui::{
    AnyElement, AppContext as _, Context, Entity, Focusable, FontWeight, InteractiveElement,
    IntoElement, ParentElement, SharedString, StatefulInteractiveElement, Styled, Subscription,
    Window, div, px, svg,
};
use std::cell::RefCell;

const ID: &str = "DraftNavigator";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::ui) struct DraftEntry {
    pub channel_id: Id,
    pub guild_id: Option<Id>,
    pub name: String,
    pub location: String,
    pub content: String,
    pub timestamp: i64,
    pub available: bool,
}

struct DialogState {
    search: Entity<Editor>,
    _sub: Subscription,
}

thread_local! {
    static DIALOG: RefCell<Option<DialogState>> = const { RefCell::new(None) };
}

pub(in crate::ui) fn on_in(state: &State) -> bool {
    !crate::plugins::bypassed() && state.is_on(ID)
}

pub(in crate::ui) fn on() -> bool {
    crate::plugins::with(on_in)
}

pub(in crate::ui) fn is_open() -> bool {
    DIALOG.with(|d| d.borrow().is_some())
}

pub(in crate::ui) fn close() {
    DIALOG.with(|d| *d.borrow_mut() = None);
}

#[cfg(feature = "capture")]
pub(in crate::ui) fn editors() -> Vec<Entity<Editor>> {
    DIALOG.with(|d| {
        d.borrow()
            .as_ref()
            .map(|st| vec![st.search.clone()])
            .unwrap_or_default()
    })
}

pub(in crate::ui) fn preview_text(content: &str) -> String {
    let mut chars = content.chars();
    let head: String = chars.by_ref().take(500).collect();
    if chars.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}

pub(in crate::ui) fn filter_drafts(entries: Vec<DraftEntry>, query: &str) -> Vec<DraftEntry> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return entries;
    }
    entries
        .into_iter()
        .filter(|entry| {
            entry.name.to_lowercase().contains(&q)
                || entry.location.to_lowercase().contains(&q)
                || entry.content.to_lowercase().contains(&q)
                || entry.channel_id.to_string().contains(&q)
        })
        .collect()
}

impl Root {
    pub(in crate::ui) fn draft_navigator_button(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !on() {
            return None;
        }
        crate::plugins::note(ID);
        let btn = div()
            .id("draft-navigator-button")
            .size(px(32.))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .rounded(px(8.))
            .text_color(color("--interactive-text-default"))
            .hover(|style| {
                style
                    .text_color(color("--interactive-text-active"))
                    .bg(color("--interactive-background-selected"))
            })
            .child(
                svg()
                    .path("icons/profile_note.svg")
                    .size(px(20.))
                    .flex_none(),
            )
            .on_click(cx.listener(|this, _, window, cx| this.open_draft_navigator(window, cx)));
        Some(
            self.with_tip(
                "draft-navigator",
                Tip::text("Draft Navigator", Side::Top),
                btn,
                cx,
            )
            .into_any_element(),
        )
    }

    pub(in crate::ui) fn open_draft_navigator(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !on() {
            return;
        }
        crate::plugins::note(ID);
        let search = cx.new(|cx| {
            let mut style = super::super::editor_style();
            style.line_height = 20.;
            style.placeholder = "--input-placeholder-text-default".into();
            let mut editor = Editor::new(style, cx);
            editor.set_single_line(true);
            editor.set_placeholder("Search channels, servers, or draft text".to_owned());
            editor
        });
        let handle = search.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
        let sub = cx.subscribe(&search, |_, _, event: &EditorEvent, cx| match event {
            EditorEvent::Edited | EditorEvent::Submit(_) => cx.notify(),
            EditorEvent::Cancel => {
                close();
                cx.notify();
            }
        });
        DIALOG.with(|d| {
            *d.borrow_mut() = Some(DialogState { search, _sub: sub });
        });
        cx.notify();
    }

    pub(in crate::ui) fn draft_navigator_escape(&mut self, cx: &mut Context<Self>) -> bool {
        if !is_open() {
            return false;
        }
        close();
        cx.notify();
        true
    }

    fn collect_drafts(&self) -> Vec<DraftEntry> {
        self.stores
            .drafts
            .get_recently_edited_drafts(DraftType::ChannelMessage)
            .into_iter()
            .filter(|draft| !draft.draft.trim().is_empty())
            .map(|draft| self.describe_draft(draft.channel, draft.draft, draft.timestamp))
            .collect()
    }

    fn describe_draft(&self, channel_id: Id, content: String, timestamp: i64) -> DraftEntry {
        if let Some(dm) = self
            .stores
            .private_channels
            .iter()
            .find(|ch| ch.id == channel_id)
        {
            let location = if dm.kind == 1 {
                "Direct message".to_owned()
            } else {
                "Group message".to_owned()
            };
            let name = self.private_channel_name(dm);
            return DraftEntry {
                channel_id,
                guild_id: None,
                name,
                location,
                content,
                timestamp,
                available: true,
            };
        }
        for guild in &self.stores.guilds {
            if let Some(ch) = guild.channels.iter().find(|c| c.id == channel_id) {
                let parent_name = ch
                    .parent_id
                    .and_then(|pid| guild.channels.iter().find(|p| p.id == pid))
                    .map(|p| p.name.as_str());
                let location = match parent_name {
                    Some(parent) => format!("{} / {parent}", guild.name),
                    None => guild.name.clone(),
                };
                return DraftEntry {
                    channel_id,
                    guild_id: Some(guild.id),
                    name: format!("#{}", ch.name),
                    location,
                    content,
                    timestamp,
                    available: true,
                };
            }
            if let Some(thread) = guild.threads.iter().find(|t| t.id == channel_id) {
                let parent_name = guild
                    .channels
                    .iter()
                    .find(|c| c.id == thread.parent_id)
                    .map(|c| c.name.as_str());
                let location = match parent_name {
                    Some(parent) => format!("{} / #{parent}", guild.name),
                    None => guild.name.clone(),
                };
                return DraftEntry {
                    channel_id,
                    guild_id: Some(guild.id),
                    name: thread.name.clone(),
                    location,
                    content,
                    timestamp,
                    available: true,
                };
            }
        }
        DraftEntry {
            channel_id,
            guild_id: None,
            name: format!("Unknown channel ({channel_id})"),
            location: "Channel unavailable".to_owned(),
            content,
            timestamp,
            available: false,
        }
    }

    pub(in crate::ui) fn draft_navigator_layer(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !on() {
            close();
            return None;
        }
        let search = DIALOG.with(|d| d.borrow().as_ref().map(|st| st.search.clone()))?;
        let query = search.read(cx).text().to_owned();
        let all = self.collect_drafts();
        let total = all.len();
        let results = filter_drafts(all, &query);
        let count_text = if query.trim().is_empty() {
            format!("{total} {}", if total == 1 { "draft" } else { "drafts" })
        } else {
            format!(
                "{} of {total} {}",
                results.len(),
                if total == 1 { "draft" } else { "drafts" }
            )
        };
        let rows: Vec<AnyElement> = results
            .iter()
            .map(|entry| {
                let target_guild = entry.guild_id;
                let target_channel = entry.channel_id;
                let available = entry.available;
                div()
                    .p(px(10.))
                    .rounded(px(8.))
                    .bg(color("--background-base-lower"))
                    .border_1()
                    .border_color(color("--border-subtle"))
                    .flex()
                    .items_start()
                    .justify_between()
                    .gap(px(10.))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .flex()
                            .flex_col()
                            .gap(px(3.))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.))
                                    .child(
                                        div()
                                            .text_size(px(14.))
                                            .font_weight(FontWeight(600.))
                                            .text_color(color("--text-strong"))
                                            .child(entry.name.clone()),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(12.))
                                            .text_color(color("--text-muted"))
                                            .child(entry.location.clone()),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .line_height(px(18.))
                                    .text_color(color("--text-default"))
                                    .child(preview_text(&entry.content)),
                            ),
                    )
                    .child(
                        action_chip(
                            SharedString::from(format!("draft-jump-{target_channel}")),
                            "Jump",
                            true,
                            !available,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if !available {
                                return;
                            }
                            close();
                            if let Some(guild) = target_guild {
                                this.select(guild, Some(target_channel));
                            } else {
                                this.select_home(Some(target_channel));
                            }
                            cx.notify();
                        })),
                    )
                    .into_any_element()
            })
            .collect();
        let body = div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(
                div()
                    .h(px(38.))
                    .px(px(12.))
                    .rounded(px(8.))
                    .bg(color("--input-background-default"))
                    .border_1()
                    .border_color(color("--input-border-default"))
                    .flex()
                    .items_center()
                    .child(search),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .font_weight(FontWeight(500.))
                    .text_color(color("--text-muted"))
                    .child(count_text),
            )
            .child(if rows.is_empty() {
                div()
                    .py(px(24.))
                    .flex()
                    .justify_center()
                    .text_size(px(14.))
                    .text_color(color("--text-muted"))
                    .child(if total == 0 {
                        "No unsent drafts."
                    } else {
                        "No matching drafts."
                    })
                    .into_any_element()
            } else {
                div()
                    .id("draft-navigator-list")
                    .max_h(px(360.))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .children(rows)
                    .into_any_element()
            });
        Some(modal::render_large(
            Spec {
                id: "draft-navigator-modal",
                title: "Draft Navigator".into(),
                subtitle: None,
                body: Some(body.into_any_element()),
                buttons: vec![modal::button(
                    "draft-nav-close",
                    "Close",
                    Tone::Secondary,
                    |_, _, cx| {
                        close();
                        cx.notify();
                    },
                )],
                close: Box::new(|_, _, cx| {
                    close();
                    cx.notify();
                }),
            },
            cx,
        ))
    }

    pub(in crate::ui) fn draft_navigator_settings(&self, cx: &mut Context<Self>) -> AnyElement {
        div()
            .pt(px(4.))
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .text_size(px(13.))
                    .text_color(color("--text-muted"))
                    .child("Search unsent drafts across servers and DMs."),
            )
            .child(
                action_chip("draft-nav-card-open", "Open Draft Navigator", true, false).on_click(
                    cx.listener(|this, _, window, cx| {
                        this.open_draft_navigator(window, cx);
                    }),
                ),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_state_and_preview_filtering_behave_cleanly() {
        assert!(!on_in(&State::default()));
        let long = "a".repeat(520);
        let preview = preview_text(&long);
        assert_eq!(preview.chars().count(), 501);
        assert!(preview.ends_with('…'));

        let entries = vec![
            DraftEntry {
                channel_id: 1,
                guild_id: Some(10),
                name: "#general".into(),
                location: "Rust / Chat".into(),
                content: "hello world".into(),
                timestamp: 100,
                available: true,
            },
            DraftEntry {
                channel_id: 2,
                guild_id: None,
                name: "Alex".into(),
                location: "Direct message".into(),
                content: "see you tomorrow".into(),
                timestamp: 90,
                available: true,
            },
        ];
        let filtered = filter_drafts(entries, "rust");
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].channel_id, 1);
    }
}
