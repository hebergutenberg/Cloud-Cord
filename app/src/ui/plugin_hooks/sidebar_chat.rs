//! SidebarChat UI hooks (`Equicord/src/equicordplugins/sidebarChat`):
//! docked secondary chat sidebar and popout chat windows opened from channel/DM/user context menus.

use super::super::{Root, color, editor_style};
use super::action_chip;
use crate::editor::{Editor, EditorEvent};
use crate::net::Request;
use crate::plugins::sidebar_chat::{
    clamp_width, close_sidebar, current_channel, current_width, open_channel, open_previous,
    persisted_popouts, set_popout_channel, set_width,
};
use dc_state::Id;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, AppContext as _, Bounds, Context, Entity, FontWeight, InteractiveElement,
    IntoElement, ListAlignment, ListState, ParentElement, Render, SharedString,
    StatefulInteractiveElement, Styled, TitlebarOptions, WeakEntity, Window, WindowBounds,
    WindowHandle, WindowOptions, div, list, px, size, svg,
};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

pub(crate) const ID: &str = "SidebarChat";

thread_local! {
    static COMPOSER_EDITOR: RefCell<Option<Entity<Editor>>> = const { RefCell::new(None) };
    static POPOUT_EDITORS: RefCell<HashMap<Id, Entity<Editor>>> = RefCell::new(HashMap::new());
    static POPOUT_WINDOWS: RefCell<HashMap<Id, WindowHandle<SidebarPopout>>> =
        RefCell::new(HashMap::new());
    static FETCHED_CHANNELS: RefCell<HashSet<Id>> = RefCell::new(HashSet::new());
    static RESIZE_DRAG: RefCell<Option<(f32, f32)>> = const { RefCell::new(None) };
    static RUNTIME_OPEN: RefCell<Option<(Option<Id>, Id)>> = const { RefCell::new(None) };
    static RESTORED_POPOUTS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static PENDING_DM_OPEN: RefCell<Option<(Id, bool)>> = const { RefCell::new(None) };
}

const DM_OPEN_KEY: &str = "sidebar-chat:open-dm";

pub(in crate::ui) fn on() -> bool {
    !crate::plugins::bypassed() && crate::plugins::with(|s| s.is_on(ID))
}

fn flag(key: &str) -> bool {
    on() && crate::plugins::with(|s| s.value(ID, key) == Value::Bool(true))
}

pub(in crate::ui) fn persist_sidebar() -> bool {
    flag("persistSidebar")
}

pub(in crate::ui) fn persist_popout_windows() -> bool {
    flag("persistPopoutWindows")
}

pub(in crate::ui) fn popout_always_on_top() -> bool {
    flag("popoutAlwaysOnTop")
}

#[cfg(feature = "capture")]
pub(in crate::ui) fn editors() -> Vec<Entity<Editor>> {
    COMPOSER_EDITOR.with(|cell| cell.borrow().iter().cloned().collect())
}

/// The channels the sidebar and its popped-out windows show (`memory_trim.rs` keeps their messages).
pub(in crate::ui) fn shown_channels() -> Vec<Id> {
    let mut channels: Vec<Id> =
        POPOUT_WINDOWS.with(|windows| windows.borrow().keys().copied().collect());
    channels.extend(active_sidebar_channel().map(|(_, channel)| channel));
    channels
}

pub(in crate::ui) fn active_sidebar_channel() -> Option<(Option<Id>, Id)> {
    if !on() {
        return None;
    }
    RUNTIME_OPEN.with(|slot| {
        if let Some(open) = *slot.borrow() {
            return Some(open);
        }
        if persist_sidebar()
            && let Some((g, ch)) = current_channel(true)
        {
            *slot.borrow_mut() = Some((g, ch));
            return Some((g, ch));
        }
        None
    })
}

pub(in crate::ui) fn has_popout_open(channel_id: Id) -> bool {
    POPOUT_WINDOWS.with(|m| m.borrow().contains_key(&channel_id))
}

pub(in crate::ui) struct SidebarPopout {
    root: WeakEntity<Root>,
    channel_id: Id,
    focus: gpui::FocusHandle,
}

impl Render for SidebarPopout {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(entity) = self.root.upgrade() else {
            return div().into_any_element();
        };
        let channel_id = self.channel_id;
        super::super::image_cache::start(cx);
        let body = entity.update(cx, |root, cx| {
            let body = root.sidebar_chat_view_body(channel_id, true, cx);
            root.flush_image_demands(cx);
            body
        });
        div()
            .id(SharedString::from(format!(
                "sidebar-popout-root-{channel_id}"
            )))
            .track_focus(&self.focus)
            .size_full()
            .bg(color("--background-base-lower"))
            .flex()
            .flex_col()
            .on_mouse_move(|_, _, _| {})
            .child(body)
            .into_any_element()
    }
}

fn get_or_create_editor(
    channel_id: Id,
    in_popout: bool,
    weak_root: WeakEntity<Root>,
    cx: &mut Context<Root>,
) -> Entity<Editor> {
    let make = |cx: &mut Context<Root>| {
        let ed = cx.new(|cx| {
            let mut editor = Editor::new(editor_style(), cx);
            editor.set_single_line(true);
            editor.set_placeholder("Message channel".to_owned());
            editor
        });
        let root_ref = weak_root.clone();
        let editor_ref = ed.clone();
        cx.subscribe(&ed, move |_, _, event: &EditorEvent, cx| {
            if matches!(event, EditorEvent::Submit(_))
                && let Some(root) = root_ref.upgrade()
            {
                let txt = editor_ref.read(cx).text().trim().to_owned();
                if !txt.is_empty() {
                    editor_ref.update(cx, |e, _| e.set_text(""));
                    root.update(cx, |r, cx| {
                        r.start_local_text(channel_id, txt);
                        cx.notify();
                    });
                }
            }
        })
        .detach();
        ed
    };

    if in_popout {
        POPOUT_EDITORS.with(|slot| {
            let mut map = slot.borrow_mut();
            if let Some(existing) = map.get(&channel_id) {
                return existing.clone();
            }
            let ed = make(cx);
            map.insert(channel_id, ed.clone());
            ed
        })
    } else {
        COMPOSER_EDITOR.with(|slot| {
            let mut borrow = slot.borrow_mut();
            if let Some(existing) = borrow.as_ref() {
                return existing.clone();
            }
            let ed = make(cx);
            *borrow = Some(ed.clone());
            ed
        })
    }
}

impl Root {
    fn channel_label(&self, channel_id: Id) -> String {
        for g in &self.stores.guilds {
            if let Some(ch) = g.channels.iter().find(|c| c.id == channel_id) {
                return format!("#{}", self.clean_channel_display_name(ch));
            }
            if let Some(th) = g.threads.iter().find(|t| t.id == channel_id) {
                return format!("#{}", th.name);
            }
        }
        if let Some(dm) = self
            .stores
            .private_channels
            .iter()
            .find(|dm| dm.id == channel_id)
        {
            if let Some(recipient) = self.stores.dm_recipient(dm) {
                return format!("@{}", recipient.display_name());
            }
            if let Some(name) = dm.name.as_deref().filter(|s| !s.is_empty()) {
                return name.to_owned();
            }
        }
        format!("Channel {channel_id}")
    }

    pub(in crate::ui) fn sidebar_chat_open(
        &mut self,
        guild_id: Option<Id>,
        channel_id: Id,
        cx: &mut Context<Self>,
    ) {
        if !on() {
            return;
        }
        RUNTIME_OPEN.with(|slot| *slot.borrow_mut() = Some((guild_id, channel_id)));
        open_channel(
            guild_id,
            channel_id,
            persist_sidebar(),
            persist_popout_windows(),
        );
        self.ensure_sidebar_messages(channel_id);
        cx.notify();
    }

    pub(in crate::ui) fn sidebar_chat_open_user(
        &mut self,
        user_id: Id,
        as_popout: bool,
        cx: &mut Context<Self>,
    ) {
        if let Some(dm_id) = self
            .stores
            .private_channels
            .iter()
            .find(|dm| dm.recipients == [user_id])
            .map(|dm| dm.id)
        {
            if as_popout {
                self.sidebar_chat_toggle_popout(dm_id, cx);
            } else {
                self.sidebar_chat_open(None, dm_id, cx);
            }
            return;
        }
        PENDING_DM_OPEN.with(|slot| *slot.borrow_mut() = Some((user_id, as_popout)));
        let _ = self.requests.send(Request::Rest {
            key: Some(DM_OPEN_KEY.to_owned()),
            method: reqwest::Method::POST,
            route: "/users/@me/channels".to_owned(),
            body: Some(json!({"recipients": [user_id.to_string()]})),
        });
    }

    pub(in crate::ui) fn sidebar_chat_open_previous(&mut self, cx: &mut Context<Self>) {
        if !on() {
            return;
        }
        if let Some((guild_id, channel_id)) =
            open_previous(persist_sidebar(), persist_popout_windows())
        {
            RUNTIME_OPEN.with(|slot| *slot.borrow_mut() = Some((guild_id, channel_id)));
            self.ensure_sidebar_messages(channel_id);
            cx.notify();
        }
    }

    pub(in crate::ui) fn sidebar_chat_close(&mut self, cx: &mut Context<Self>) {
        RUNTIME_OPEN.with(|slot| *slot.borrow_mut() = None);
        close_sidebar(persist_sidebar(), persist_popout_windows());
        cx.notify();
    }

    pub(in crate::ui) fn sidebar_chat_swap_with_main(&mut self, cx: &mut Context<Self>) {
        let Some((sb_guild, sb_channel)) = active_sidebar_channel() else {
            return;
        };
        let main_guild = self.guild;
        let main_channel = self.channel;
        match sb_guild {
            Some(gid) => self.select(gid, Some(sb_channel)),
            None => self.select_home(Some(sb_channel)),
        }
        if let Some(prev_ch) = main_channel {
            self.sidebar_chat_open(main_guild, prev_ch, cx);
        } else {
            self.sidebar_chat_close(cx);
        }
    }

    pub(in crate::ui) fn sidebar_chat_toggle_popout(
        &mut self,
        channel_id: Id,
        cx: &mut Context<Self>,
    ) {
        if !on() {
            return;
        }
        let existing = POPOUT_WINDOWS.with(|slot| slot.borrow_mut().remove(&channel_id));
        if let Some(handle) = existing {
            set_popout_channel(
                channel_id,
                false,
                persist_sidebar(),
                persist_popout_windows(),
            );
            cx.defer(move |cx| {
                let _ = handle.update(cx, |_, window, _| window.remove_window());
            });
            cx.notify();
            return;
        }
        self.open_popout_window(channel_id, cx);
    }

    fn open_popout_window(&mut self, channel_id: Id, cx: &mut Context<Self>) {
        self.ensure_sidebar_messages(channel_id);
        let title = self.channel_label(channel_id);
        let on_top = popout_always_on_top();
        set_popout_channel(
            channel_id,
            true,
            persist_sidebar(),
            persist_popout_windows(),
        );
        let root = cx.entity().downgrade();
        cx.defer(move |cx| {
            let bounds = Bounds::centered(None, size(px(854.), px(480.)), cx);
            let view = root.clone();
            let opened = cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    window_min_size: Some(size(px(280.), px(240.))),
                    titlebar: Some(TitlebarOptions {
                        title: Some(title.into()),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                move |window, cx| {
                    if on_top {
                        crate::autostart::set_topmost(window, true);
                    }
                    window.on_window_should_close(cx, move |_, _| {
                        POPOUT_WINDOWS.with(|slot| slot.borrow_mut().remove(&channel_id));
                        set_popout_channel(
                            channel_id,
                            false,
                            persist_sidebar(),
                            persist_popout_windows(),
                        );
                        true
                    });
                    cx.new(|cx| {
                        if let Some(entity) = view.upgrade() {
                            cx.observe(&entity, |_, _, cx| cx.notify()).detach();
                        }
                        let focus = cx.focus_handle();
                        window.focus(&focus, cx);
                        SidebarPopout {
                            root: view,
                            channel_id,
                            focus,
                        }
                    })
                },
            );
            if let Ok(handle) = opened {
                POPOUT_WINDOWS.with(|slot| {
                    slot.borrow_mut().insert(channel_id, handle);
                });
            }
        });
        cx.notify();
    }

    pub(in crate::ui) fn sidebar_chat_sync(&mut self, cx: &mut Context<Self>) {
        if !on() {
            return;
        }
        if RESTORED_POPOUTS.with(|c| !c.replace(true)) && persist_popout_windows() {
            for ch in persisted_popouts() {
                if !has_popout_open(ch) {
                    self.open_popout_window(ch, cx);
                }
            }
        }
        if let Some((_, ch)) = active_sidebar_channel() {
            self.ensure_sidebar_messages(ch);
        }
    }

    pub(in crate::ui) fn sidebar_chat_dm_created(
        &mut self,
        key: &str,
        body: &Value,
        cx: &mut Context<Self>,
    ) -> bool {
        if key != DM_OPEN_KEY {
            return false;
        }
        if let Some((_, as_popout)) = PENDING_DM_OPEN.with(|slot| slot.borrow_mut().take())
            && let Some(ch_id) = body["id"].as_str().and_then(|s| s.parse::<Id>().ok())
        {
            if as_popout {
                self.sidebar_chat_toggle_popout(ch_id, cx);
            } else {
                self.sidebar_chat_open(None, ch_id, cx);
            }
        }
        true
    }

    fn ensure_sidebar_messages(&self, channel_id: Id) {
        if self
            .stores
            .messages
            .get(&channel_id)
            .is_some_and(|list| !list.is_empty())
        {
            return;
        }
        let fresh = FETCHED_CHANNELS.with(|set| set.borrow_mut().insert(channel_id));
        if fresh {
            let _ = self.requests.send(Request::LoadMessages {
                channel: channel_id,
            });
        }
    }

    pub(in crate::ui) fn sidebar_chat_resizing(&self) -> bool {
        RESIZE_DRAG.with(|d| d.borrow().is_some())
    }

    pub(in crate::ui) fn sidebar_chat_resize_move(
        &mut self,
        event: &gpui::MouseMoveEvent,
        cx: &mut Context<Self>,
    ) {
        if !event.dragging() {
            self.sidebar_chat_resize_end(cx);
            return;
        }
        let Some((start_x, start_w)) = RESIZE_DRAG.with(|d| *d.borrow()) else {
            return;
        };
        let next = clamp_width(start_w + (start_x - f32::from(event.position.x)));
        if (next - current_width()).abs() > 0.25 {
            set_width(next, persist_sidebar(), persist_popout_windows());
            cx.notify();
        }
    }

    pub(in crate::ui) fn sidebar_chat_resize_end(&mut self, cx: &mut Context<Self>) {
        if RESIZE_DRAG.with(|d| d.borrow_mut().take().is_some()) {
            cx.notify();
        }
    }

    pub(in crate::ui) fn sidebar_chat_panel(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (_, channel_id) = active_sidebar_channel()?;
        let width = current_width();
        let dragging = self.sidebar_chat_resizing();
        let body = self.sidebar_chat_view_body(channel_id, false, cx);

        Some(
            div()
                .id("sidebar-chat-panel")
                .flex_none()
                .w(px(width))
                .h_full()
                .border_l_1()
                .border_color(color("--background-mod-subtle"))
                .bg(color("--background-base-lower"))
                .flex()
                .child(
                    div()
                        .id("sidebar-chat-resize")
                        .w(px(4.))
                        .h_full()
                        .cursor(gpui::CursorStyle::ResizeLeftRight)
                        .when(dragging, |s| s.bg(color("--background-mod-strong")))
                        .when(!dragging, |s| s.hover(|s| s.bg(color("--background-mod-strong"))))
                        .on_mouse_down(
                            gpui::MouseButton::Left,
                            cx.listener(move |_, event: &gpui::MouseDownEvent, _, cx| {
                                cx.stop_propagation();
                                RESIZE_DRAG.with(|d| {
                                    *d.borrow_mut() = Some((f32::from(event.position.x), width));
                                });
                                cx.notify();
                            }),
                        ),
                )
                .child(div().flex_1().min_w(px(0.)).h_full().child(body))
                .into_any_element(),
        )
    }

    fn sidebar_chat_view_body(
        &self,
        channel_id: Id,
        in_popout: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let title = self.channel_label(channel_id);
        let messages: Vec<dc_state::Message> = self
            .stores
            .messages
            .get(&channel_id)
            .cloned()
            .unwrap_or_default();
        let msg_count = messages.len();
        let composer = get_or_create_editor(channel_id, in_popout, self.weak.clone(), cx);
        let composer_for_send = composer.clone();
        let msg_list = list(
            ListState::new(msg_count, ListAlignment::Bottom, px(54.)),
            cx.processor(move |_this, idx: usize, _, _| {
                let Some(msg) = messages.get(idx) else {
                    return div().into_any_element();
                };
                let author = msg.author.display_name().to_owned();
                let time = msg.local_time().format("%H:%M").to_string();
                let mut text = msg.content.clone();
                if text.is_empty() && !msg.attachments.is_empty() {
                    text = msg
                        .attachments
                        .iter()
                        .map(|a| format!("[{}]", a.filename))
                        .collect::<Vec<_>>()
                        .join(" ");
                }
                if text.is_empty() && !msg.embeds.is_empty() {
                    text = msg
                        .embeds
                        .iter()
                        .filter_map(|e| e.title.as_deref().or(e.url.as_deref()))
                        .collect::<Vec<_>>()
                        .join(" ");
                }
                div()
                    .px(px(12.))
                    .py(px(6.))
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(
                        div()
                            .flex()
                            .items_baseline()
                            .gap(px(6.))
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .font_weight(FontWeight(600.))
                                    .text_color(color("--text-strong"))
                                    .child(author),
                            )
                            .child(
                                div()
                                    .text_size(px(10.))
                                    .text_color(color("--text-muted"))
                                    .child(time),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(13.))
                            .text_color(color("--text-default"))
                            .child(text),
                    )
                    .into_any_element()
            }),
        )
        .size_full();

        div()
            .flex()
            .flex_col()
            .size_full()
            .child(
                div()
                    .h(px(48.))
                    .px(px(12.))
                    .border_b_1()
                    .border_color(color("--background-mod-subtle"))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .truncate()
                            .text_size(px(14.))
                            .font_weight(FontWeight(600.))
                            .text_color(color("--text-strong"))
                            .child(title),
                    )
                    .when(!in_popout, |hdr| {
                        hdr.child(
                            action_chip("sidebar-chat-swap", "Swap", false, false).on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.sidebar_chat_swap_with_main(cx);
                                }),
                            ),
                        )
                        .child(
                            action_chip("sidebar-chat-popout", "Popout", false, false).on_click(
                                cx.listener(move |this, _, _, cx| {
                                    this.sidebar_chat_toggle_popout(channel_id, cx);
                                }),
                            ),
                        )
                        .child(
                            action_chip("sidebar-chat-close", "Close", false, false).on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.sidebar_chat_close(cx);
                                }),
                            ),
                        )
                    }),
            )
            .child(
                div()
                    .flex_1()
                    .min_h(px(0.))
                    .when(msg_count == 0, |d| {
                        d.flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(12.))
                            .text_color(color("--text-muted"))
                            .child("No loaded messages yet.")
                    })
                    .when(msg_count > 0, |d| d.child(msg_list)),
            )
            .child(
                div()
                    .p(px(10.))
                    .border_t_1()
                    .border_color(color("--background-mod-subtle"))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        div()
                            .flex_1()
                            .h(px(34.))
                            .rounded(px(6.))
                            .border_1()
                            .border_color(color("--input-border-default"))
                            .bg(color("--input-background-default"))
                            .px(px(8.))
                            .flex()
                            .items_center()
                            .child(composer),
                    )
                    .child(
                        action_chip("sidebar-chat-send", "Send", true, false).on_click(
                            cx.listener(move |this, _, _, cx| {
                                let txt = composer_for_send.read(cx).text().trim().to_owned();
                                if !txt.is_empty() {
                                    composer_for_send.update(cx, |e, _| e.set_text(""));
                                    this.start_local_text(channel_id, txt);
                                    cx.notify();
                                }
                            }),
                        ),
                    ),
            )
            .into_any_element()
    }

    pub(in crate::ui) fn sidebar_chat_header_button(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !on() {
            return None;
        }
        let open = active_sidebar_channel().is_some();
        let current_channel = self.channel;
        let current_guild = self.guild;
        Some(
            div()
                .id("header-sidebar-chat")
                .size(px(32.))
                .rounded(px(6.))
                .cursor_pointer()
                .flex()
                .items_center()
                .justify_center()
                .hover(|s| s.bg(color("--background-mod-subtle")))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if open {
                        this.sidebar_chat_close(cx);
                    } else if open_previous(persist_sidebar(), persist_popout_windows()).is_some() {
                        this.sidebar_chat_open_previous(cx);
                    } else if let Some(ch) = current_channel {
                        this.sidebar_chat_open(current_guild, ch, cx);
                    }
                }))
                .child(
                    svg()
                        .path("icons/menu_chat.svg")
                        .size(px(18.))
                        .text_color(if open {
                            color("--interactive-text-active")
                        } else {
                            color("--text-muted")
                        }),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_state_keeps_sidebar_chat_closed_and_defaults_inactive() {
        assert!(!persist_sidebar());
        assert!(!persist_popout_windows());
        assert!(!popout_always_on_top());
        assert_eq!(active_sidebar_channel(), None);
    }
}
