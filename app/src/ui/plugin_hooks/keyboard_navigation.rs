//! KeyboardNavigation UI hooks: global hotkey command palette modal, sub-pickers, and settings recorder
//! (Equicord `src/equicordplugins/keyboardNavigation`, GPL-3.0-or-later).

use super::super::{Root, color, editor_style};
use super::{action_chip, plugin_modal};
use crate::editor::{Editor, EditorEvent};
use crate::net::Request;
use crate::plugins::command_palette::{combo_from_keystroke, format_combo};
use crate::plugins::keyboard_navigation::{
    ID, VISIBLE_WINDOW, clamp_scroll_window, hotkey, hotkey_label, matches_hotkey, reset_hotkey,
    set_hotkey,
};
use crate::plugins::{self, DEFS};
use gpui::{
    AnyElement, AppContext as _, ClipboardItem, Context, Entity, FontWeight, InteractiveElement,
    IntoElement, Keystroke, ParentElement, ScrollEvent, SharedString, StatefulInteractiveElement,
    Styled, Subscription, Window, div, px,
};
use serde_json::Value;
use std::cell::RefCell;

const QUICK_FETCH_KEY: &str = "keyboard-navigation:quick-fetch";

#[derive(Clone)]
enum PaletteAction {
    OpenSettings(&'static str),
    OpenQuickSwitcher,
    OpenFriends,
    ToggleMute,
    ToggleDeafen,
    CopyDebugInfo,
    SwitchToServerPrompt,
    TogglePluginPrompt,
    OpenUrlPrompt,
    QuickFetchPrompt,
    OpenGuild(dc_state::Id),
    PickPlugin(&'static str),
    SetPluginEnabled(&'static str, bool),
}

#[derive(Clone)]
struct NavOption {
    id: String,
    label: String,
    action: PaletteAction,
}

#[derive(Clone)]
enum PaletteMode {
    Main,
    PickServer,
    PickPlugin,
    PickPluginState(&'static str),
    PromptUrl { quick_fetch: bool },
}

struct PaletteModal {
    search: Entity<Editor>,
    mode: PaletteMode,
    focused_index: usize,
    start_index: usize,
    _sub: Subscription,
}

#[derive(Default)]
struct Holder {
    modal: Option<PaletteModal>,
    recording: bool,
}

thread_local! {
    static HOLDER: RefCell<Holder> = RefCell::new(Holder::default());
}

fn on() -> bool {
    !crate::plugins::bypassed() && crate::plugins::with(|s| s.is_on(ID))
}

pub(in crate::ui) fn allow_mouse_control() -> bool {
    if !on() {
        return false;
    }
    crate::plugins::with(|s| s.value(ID, "allowMouseControl") != Value::Bool(false))
}

pub(in crate::ui) fn is_open() -> bool {
    HOLDER.with(|h| h.borrow().modal.is_some())
}

pub(in crate::ui) fn close() -> bool {
    HOLDER.with(|h| {
        let mut h = h.borrow_mut();
        let was = h.modal.is_some();
        h.modal = None;
        h.recording = false;
        was
    })
}

#[cfg(feature = "capture")]
pub(in crate::ui) fn editors() -> Vec<Entity<Editor>> {
    HOLDER.with(|h| {
        h.borrow()
            .modal
            .as_ref()
            .map(|m| vec![m.search.clone()])
            .unwrap_or_default()
    })
}

impl Root {
    fn kn_filtered_options(&self, mode: &PaletteMode, query: &str) -> Vec<NavOption> {
        let mut opts = match mode {
            PaletteMode::Main => vec![
                NavOption {
                    id: "open-settings".into(),
                    label: "Open User Settings".into(),
                    action: PaletteAction::OpenSettings("Account"),
                },
                NavOption {
                    id: "open-plugins".into(),
                    label: "Open Plugins Tab".into(),
                    action: PaletteAction::OpenSettings("Plugins"),
                },
                NavOption {
                    id: "open-appearance".into(),
                    label: "Open Appearance Tab".into(),
                    action: PaletteAction::OpenSettings("Appearance"),
                },
                NavOption {
                    id: "open-voice".into(),
                    label: "Open Voice & Video Tab".into(),
                    action: PaletteAction::OpenSettings("Voice & Video"),
                },
                NavOption {
                    id: "open-quick-switcher".into(),
                    label: "Open Quick Switcher".into(),
                    action: PaletteAction::OpenQuickSwitcher,
                },
                NavOption {
                    id: "open-friends".into(),
                    label: "Navigate to Friends / Home".into(),
                    action: PaletteAction::OpenFriends,
                },
                NavOption {
                    id: "nav-to-server".into(),
                    label: "Navigate to Server".into(),
                    action: PaletteAction::SwitchToServerPrompt,
                },
                NavOption {
                    id: "toggle-plugin".into(),
                    label: "Toggle Plugin".into(),
                    action: PaletteAction::TogglePluginPrompt,
                },
                NavOption {
                    id: "toggle-mute".into(),
                    label: "Toggle Microphone Mute".into(),
                    action: PaletteAction::ToggleMute,
                },
                NavOption {
                    id: "toggle-deafen".into(),
                    label: "Toggle Deafen".into(),
                    action: PaletteAction::ToggleDeafen,
                },
                NavOption {
                    id: "open-url".into(),
                    label: "Open URL in Browser".into(),
                    action: PaletteAction::OpenUrlPrompt,
                },
                NavOption {
                    id: "quick-fetch".into(),
                    label: "Quick Fetch (GET URL to Clipboard)".into(),
                    action: PaletteAction::QuickFetchPrompt,
                },
                NavOption {
                    id: "copy-debug-info".into(),
                    label: "Copy Client Info".into(),
                    action: PaletteAction::CopyDebugInfo,
                },
            ],
            PaletteMode::PickServer => self
                .stores
                .guilds
                .iter()
                .map(|g| NavOption {
                    id: g.id.to_string(),
                    label: g.name.clone(),
                    action: PaletteAction::OpenGuild(g.id),
                })
                .collect(),
            PaletteMode::PickPlugin => DEFS
                .iter()
                .map(|def| NavOption {
                    id: def.id.to_owned(),
                    label: def.name.to_owned(),
                    action: PaletteAction::PickPlugin(def.id),
                })
                .collect(),
            PaletteMode::PickPluginState(id) => vec![
                NavOption {
                    id: "enable".into(),
                    label: format!("Enable {id}"),
                    action: PaletteAction::SetPluginEnabled(id, true),
                },
                NavOption {
                    id: "disable".into(),
                    label: format!("Disable {id}"),
                    action: PaletteAction::SetPluginEnabled(id, false),
                },
            ],
            PaletteMode::PromptUrl { .. } => return Vec::new(),
        };

        let q = query.trim().to_ascii_lowercase();
        opts.sort_by(|a, b| {
            a.label
                .to_ascii_lowercase()
                .cmp(&b.label.to_ascii_lowercase())
        });
        if q.is_empty() {
            opts
        } else {
            opts.into_iter()
                .filter(|item| item.label.to_ascii_lowercase().contains(&q))
                .collect()
        }
    }

    pub(in crate::ui) fn keyboard_navigation_open(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !on() {
            return;
        }
        let search = cx.new(|cx| {
            let mut ed = Editor::new(editor_style(), cx);
            ed.set_single_line(true);
            ed
        });
        search.update(cx, |ed, _| {
            ed.set_placeholder("Execute Action...".to_owned())
        });
        window.focus(&gpui::Focusable::focus_handle(search.read(cx), cx), cx);
        let sub = cx.subscribe(&search, |this, _, event: &EditorEvent, cx| match event {
            EditorEvent::Edited => {
                HOLDER.with(|h| {
                    if let Some(m) = h.borrow_mut().modal.as_mut() {
                        m.focused_index = 0;
                        m.start_index = 0;
                    }
                });
                cx.notify();
            }
            EditorEvent::Submit(_) => {
                this.kn_activate_selected(None, cx);
            }
            _ => {}
        });
        HOLDER.with(|h| {
            let mut h = h.borrow_mut();
            h.modal = Some(PaletteModal {
                search,
                mode: PaletteMode::Main,
                focused_index: 0,
                start_index: 0,
                _sub: sub,
            });
            h.recording = false;
        });
        cx.notify();
    }

    fn kn_activate_selected(&mut self, window: Option<&mut Window>, cx: &mut Context<Self>) {
        let state = HOLDER.with(|h| {
            let h = h.borrow();
            h.modal.as_ref().map(|m| {
                (
                    m.mode.clone(),
                    m.focused_index,
                    m.search.read(cx).text().to_owned(),
                )
            })
        });
        let Some((mode, focused, query)) = state else {
            return;
        };
        if let PaletteMode::PromptUrl { quick_fetch } = mode {
            let clean = query.trim().to_owned();
            if clean.is_empty() {
                close();
                cx.notify();
                return;
            }
            let normalized = if clean.starts_with("http://") || clean.starts_with("https://") {
                clean
            } else {
                format!("https://{clean}")
            };
            close();
            if quick_fetch {
                let _ = self.requests.send(Request::PluginFetchBytes {
                    key: QUICK_FETCH_KEY.to_owned(),
                    url: normalized,
                });
                self.put_app_toast("Fetching URL...".to_owned(), false, cx);
            } else {
                cx.open_url(&normalized);
            }
            cx.notify();
            return;
        }
        let items = self.kn_filtered_options(&mode, &query);
        if let Some(selected) = items.get(focused).cloned() {
            self.kn_execute_action(selected.action, window, cx);
        }
    }

    fn kn_execute_action(
        &mut self,
        action: PaletteAction,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        match action {
            PaletteAction::OpenSettings(section) => {
                close();
                self.open_settings_section(section, cx);
            }
            PaletteAction::OpenQuickSwitcher => {
                close();
                if let Some(window) = window {
                    self.open_quick_switcher(window, cx);
                }
            }
            PaletteAction::OpenFriends => {
                close();
                self.select_home(None);
                self.request_images();
            }
            PaletteAction::ToggleMute => {
                close();
                self.toggle_self_mute(cx);
            }
            PaletteAction::ToggleDeafen => {
                close();
                self.toggle_self_deaf(cx);
            }
            PaletteAction::CopyDebugInfo => {
                close();
                let info = format!(
                    "cloudcord {} ({})",
                    env!("CARGO_PKG_VERSION"),
                    std::env::consts::OS
                );
                cx.write_to_clipboard(ClipboardItem::new_string(info));
                self.show_success_toast("Copied client info to clipboard!".to_owned(), cx);
            }
            PaletteAction::SwitchToServerPrompt => {
                self.kn_switch_mode(PaletteMode::PickServer, "Select server...", cx)
            }
            PaletteAction::TogglePluginPrompt => {
                self.kn_switch_mode(PaletteMode::PickPlugin, "Select plugin...", cx)
            }
            PaletteAction::OpenUrlPrompt => self.kn_switch_mode(
                PaletteMode::PromptUrl { quick_fetch: false },
                "Enter URL and press Enter...",
                cx,
            ),
            PaletteAction::QuickFetchPrompt => self.kn_switch_mode(
                PaletteMode::PromptUrl { quick_fetch: true },
                "Enter URL to GET and press Enter...",
                cx,
            ),
            PaletteAction::OpenGuild(gid) => {
                close();
                self.go_guild(gid, cx);
            }
            PaletteAction::PickPlugin(id) => {
                self.kn_switch_mode(
                    PaletteMode::PickPluginState(id),
                    &format!("{id}: Enable or Disable"),
                    cx,
                );
            }
            PaletteAction::SetPluginEnabled(id, enabled) => {
                plugins::update(|s| {
                    s.set_enabled(id, enabled);
                });
                close();
                let state = if enabled { "enabled" } else { "disabled" };
                self.show_success_toast(format!("Successfully {state} {id}"), cx);
            }
        }
        cx.notify();
    }

    fn kn_switch_mode(&mut self, mode: PaletteMode, placeholder: &str, cx: &mut Context<Self>) {
        let ph = placeholder.to_owned();
        HOLDER.with(|h| {
            if let Some(m) = h.borrow_mut().modal.as_mut() {
                m.mode = mode;
                m.focused_index = 0;
                m.start_index = 0;
                m.search.update(cx, |ed, _| {
                    ed.set_text("");
                    ed.set_placeholder(ph.clone());
                });
            }
        });
    }

    pub(in crate::ui) fn keyboard_navigation_fetched(
        &mut self,
        key: &str,
        body: &Value,
        cx: &mut Context<Self>,
    ) -> bool {
        if key != QUICK_FETCH_KEY {
            return false;
        }
        if let Some(b64) = body["b64"].as_str() {
            use base64::Engine as _;
            if let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(b64) {
                let text = String::from_utf8_lossy(&bytes).into_owned();
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                self.show_success_toast("Copied response to clipboard!".to_owned(), cx);
                return true;
            }
        }
        self.put_app_toast("Issue fetching URL.".to_owned(), false, cx);
        true
    }

    pub(in crate::ui) fn keyboard_navigation_key_down(
        &mut self,
        keys: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let recording = HOLDER.with(|h| h.borrow().recording);
        if recording {
            if keys.key == "escape" {
                HOLDER.with(|h| h.borrow_mut().recording = false);
                cx.notify();
                return true;
            }
            if let Some(combo) = combo_from_keystroke(
                &keys.key,
                keys.modifiers.control,
                keys.modifiers.shift,
                keys.modifiers.alt,
                keys.modifiers.platform,
            ) {
                set_hotkey(combo);
                HOLDER.with(|h| h.borrow_mut().recording = false);
                self.show_success_toast("Updated KeyboardNavigation hotkey.".to_owned(), cx);
                cx.notify();
                return true;
            }
        }

        if !on() {
            return false;
        }

        if is_open() {
            if keys.key == "escape" {
                close();
                cx.notify();
                return true;
            }
            let total = HOLDER.with(|h| {
                h.borrow()
                    .modal
                    .as_ref()
                    .map(|m| {
                        self.kn_filtered_options(&m.mode, m.search.read(cx).text())
                            .len()
                    })
                    .unwrap_or(0)
            });
            if keys.key == "down" || keys.key == "arrowdown" {
                if total > 0 {
                    HOLDER.with(|h| {
                        if let Some(m) = h.borrow_mut().modal.as_mut() {
                            m.focused_index = (m.focused_index + 1) % total;
                            m.start_index =
                                clamp_scroll_window(total, m.start_index, m.focused_index);
                        }
                    });
                    cx.notify();
                }
                return true;
            }
            if keys.key == "up" || keys.key == "arrowup" {
                if total > 0 {
                    HOLDER.with(|h| {
                        if let Some(m) = h.borrow_mut().modal.as_mut() {
                            m.focused_index = if m.focused_index == 0 {
                                total - 1
                            } else {
                                m.focused_index - 1
                            };
                            m.start_index =
                                clamp_scroll_window(total, m.start_index, m.focused_index);
                        }
                    });
                    cx.notify();
                }
                return true;
            }
            if keys.key == "enter" || keys.key == "return" {
                self.kn_activate_selected(Some(window), cx);
                return true;
            }
            return false;
        }

        let combo = hotkey();
        let m = &keys.modifiers;
        if matches_hotkey(&combo, &keys.key, m.control, m.shift, m.alt, m.platform) {
            self.keyboard_navigation_open(window, cx);
            return true;
        }
        false
    }

    pub(in crate::ui) fn keyboard_navigation_layer(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let state = HOLDER.with(|h| {
            let h = h.borrow();
            h.modal.as_ref().map(|m| {
                (
                    m.search.clone(),
                    m.mode.clone(),
                    m.focused_index,
                    m.start_index,
                )
            })
        });
        let (search, mode, focused, start) = state?;
        let mouse_ok = allow_mouse_control();
        let query = search.read(cx).text().to_owned();
        let items = self.kn_filtered_options(&mode, &query);
        let total = items.len();
        let visible: Vec<(usize, NavOption)> = items
            .into_iter()
            .enumerate()
            .skip(start)
            .take(VISIBLE_WINDOW)
            .collect();

        let mut list = div()
            .id("kn-palette-list")
            .max_h(px(360.))
            .overflow_hidden()
            .px(px(12.))
            .pb(px(12.))
            .flex()
            .flex_col()
            .gap(px(4.))
            .on_scroll(cx.listener(move |_, ev: &ScrollEvent, _, cx| {
                if !mouse_ok || total <= VISIBLE_WINDOW {
                    return;
                }
                let dy = match ev.delta {
                    gpui::ScrollDelta::Lines(p) => -p.y,
                    gpui::ScrollDelta::Pixels(p) => -f32::from(p.y) / 24.,
                };
                HOLDER.with(|h| {
                    if let Some(m) = h.borrow_mut().modal.as_mut() {
                        let max_s = total.saturating_sub(VISIBLE_WINDOW);
                        if dy > 0. {
                            m.start_index = (m.start_index + 2).min(max_s);
                        } else if dy < 0. {
                            m.start_index = m.start_index.saturating_sub(2);
                        }
                    }
                });
                cx.notify();
            }));

        if let PaletteMode::PromptUrl { quick_fetch } = mode {
            list = list.child(
                div()
                    .p(px(10.))
                    .text_size(px(13.))
                    .text_color(color("--text-muted"))
                    .child(if quick_fetch {
                        "Type an HTTP(S) URL above and press Enter to fetch its response to clipboard."
                    } else {
                        "Type a URL above and press Enter to open it in your default browser."
                    }),
            );
        } else if visible.is_empty() {
            list = list.child(
                div()
                    .p(px(12.))
                    .text_size(px(13.))
                    .text_color(color("--text-muted"))
                    .child("No matching commands."),
            );
        } else {
            for (idx, item) in visible {
                let is_sel = idx == focused;
                let action = item.action.clone();
                let mut row = div()
                    .id(SharedString::from(format!("kn-item-{idx}-{}", item.id)))
                    .px(px(10.))
                    .py(px(7.))
                    .rounded(px(6.))
                    .bg(color(if is_sel {
                        "--background-mod-strong"
                    } else {
                        "--background-base-lower"
                    }))
                    .text_size(px(13.))
                    .font_weight(FontWeight(if is_sel { 600. } else { 500. }))
                    .text_color(color("--text-strong"))
                    .child(item.label);
                if mouse_ok {
                    row = row
                        .cursor_pointer()
                        .hover(|s| s.bg(color("--background-mod-subtle")))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.kn_execute_action(action.clone(), Some(window), cx);
                        }));
                }
                list = list.child(row);
            }
        }

        let card = plugin_modal::shell("keyboard-nav-modal", 460.)
            .child(plugin_modal::header(
                "Keyboard Navigation",
                Some("Up/Down to move, Enter to run, Esc to close.".to_owned()),
                cx.listener(|_, _, _, cx| {
                    close();
                    cx.notify();
                }),
            ))
            .child(
                div().p(px(12.)).child(
                    div()
                        .px(px(10.))
                        .py(px(8.))
                        .rounded(px(6.))
                        .bg(color("--input-background-default"))
                        .border_1()
                        .border_color(color("--input-border-default"))
                        .child(search),
                ),
            )
            .child(list);
        Some(plugin_modal::backdrop(
            "keyboard-nav-backdrop",
            card,
            cx.listener(|_, _, _, cx| {
                close();
                cx.notify();
            }),
        ))
    }

    pub(in crate::ui) fn keyboard_navigation_settings(&self, cx: &mut Context<Self>) -> AnyElement {
        let current = hotkey();
        let recording = HOLDER.with(|h| h.borrow().recording);
        let label = format_combo(&current);
        let fallback = hotkey_label(&current);
        let display = if label.is_empty() { fallback } else { label };
        let mouse_hint = if allow_mouse_control() {
            "Mouse click & wheel enabled"
        } else {
            "Keyboard-only navigation enabled"
        };

        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .p(px(12.))
            .rounded(px(8.))
            .bg(color("--background-base-lowest"))
            .border_1()
            .border_color(color("--border-subtle"))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .font_weight(FontWeight(600.))
                                    .text_color(color("--text-strong"))
                                    .child(format!("Hotkey: {display}")),
                            )
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(color("--text-muted"))
                                    .child(mouse_hint),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(6.))
                            .child(
                                action_chip(
                                    "kn-record-key",
                                    if recording {
                                        "Press Shortcut..."
                                    } else {
                                        "Record Hotkey"
                                    },
                                    recording,
                                    false,
                                )
                                .on_click(cx.listener(
                                    |_, _, _, cx| {
                                        HOLDER.with(|h| {
                                            let mut h = h.borrow_mut();
                                            h.recording = !h.recording;
                                        });
                                        cx.notify();
                                    },
                                )),
                            )
                            .child(
                                action_chip("kn-reset-key", "Reset Default", false, false)
                                    .on_click(cx.listener(|_, _, _, cx| {
                                        reset_hotkey();
                                        HOLDER.with(|h| h.borrow_mut().recording = false);
                                        cx.notify();
                                    })),
                            )
                            .child(
                                action_chip("kn-open-now", "Open Now", false, false).on_click(
                                    cx.listener(|this, _, window, cx| {
                                        this.keyboard_navigation_open(window, cx);
                                    }),
                                ),
                            ),
                    ),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_state_disables_keyboard_navigation() {
        assert!(!on());
        assert!(!allow_mouse_control());
        assert!(!is_open());
    }
}
