//! The tray icon on Linux: a StatusNotifierItem (KDE's tray, GNOME's AppIndicator extension, waybar and the like)
//! through ksni, with the official menu (`State::menu`) and the icon of the state (unread, connected, speaking, muted,
//! deafened). Clicking it brings the window back; closing the window hides it there while "Minimize Discord to System
//! Tray" is on and a tray shows the icon. A tray that starts later, or comes back, still gets the icon.
//!
//! Wayland lets no app unmap its own window, so hiding minimizes it. After Serein's `tray/linux.rs` and Yapfast's
//! `src/tray.rs` (ksni, blocking API on a thread of its own).

use super::{Action, Icon, State};
use crate::net::Update;
use ksni::{MenuItem as KsniItem, menu::StandardItem};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use tokio::sync::mpsc::UnboundedSender;

/// The sizes the icon is offered at; the tray scales the nearest.
const SIZES: [u32; 3] = [22, 32, 64];

/// A tray shows the icon now.
static ONLINE: AtomicBool = AtomicBool::new(false);
/// "Minimize Discord to System Tray", as the main view last said.
static CLOSE_TO_TRAY: AtomicBool = AtomicBool::new(true);

/// Whether closing the main window hides it to the tray instead of quitting.
pub fn hides_on_close() -> bool {
    ONLINE.load(Ordering::Relaxed) && CLOSE_TO_TRAY.load(Ordering::Relaxed)
}

pub(super) struct Binding {
    updates: mpsc::Sender<State>,
    /// The state last handed over: the main view refreshes it often, and each change is a D-Bus signal.
    sent: std::cell::Cell<State>,
}

impl Binding {
    pub(super) fn new(sender: UnboundedSender<Update>, state: State) -> Option<Self> {
        let (updates, receive) = mpsc::channel();
        CLOSE_TO_TRAY.store(state.close_to_tray, Ordering::Relaxed);
        let item = Item { state, sender };
        std::thread::Builder::new()
            .name("cloudcord-tray".into())
            .spawn(move || run(item, receive))
            .ok()?;
        Some(Self {
            updates,
            sent: std::cell::Cell::new(state),
        })
    }

    pub(super) fn refresh(&self, state: State) {
        CLOSE_TO_TRAY.store(state.close_to_tray, Ordering::Relaxed);
        if self.sent.replace(state) != state {
            let _ = self.updates.send(state);
        }
    }
}

impl Drop for Binding {
    fn drop(&mut self) {
        ONLINE.store(false, Ordering::Relaxed);
    }
}

fn run(item: Item, states: mpsc::Receiver<State>) {
    use ksni::blocking::TrayMethods;
    // Until registering says otherwise; it reports a missing watcher.
    ONLINE.store(true, Ordering::Relaxed);
    let handle = match item.assume_sni_available(true).spawn() {
        Ok(handle) => handle,
        Err(error) => {
            ONLINE.store(false, Ordering::Relaxed);
            tracing::info!(%error, "no tray icon; closing the window quits cloudcord");
            return;
        }
    };
    // The sender is dropped with the binding (the main view went away): the icon goes with it.
    for state in states {
        handle.update(|item| item.state = state);
    }
    handle.shutdown().wait();
    ONLINE.store(false, Ordering::Relaxed);
}

struct Item {
    state: State,
    sender: UnboundedSender<Update>,
}

impl Item {
    fn send(&self, action: Action) {
        let _ = self.sender.send(Update::Tray(action));
    }
}

/// The icon of `icon` as the tray takes it: ARGB in network byte order, not premultiplied.
fn pixmaps(set: crate::branding::IconSet, icon: Icon) -> Vec<ksni::Icon> {
    SIZES
        .iter()
        .filter_map(|&size| crate::branding::tray_rgba(set, icon, size))
        .map(|(size, rgba)| ksni::Icon {
            width: size as i32,
            height: size as i32,
            data: rgba
                .chunks_exact(4)
                .flat_map(|pixel| [pixel[3], pixel[0], pixel[1], pixel[2]])
                .collect(),
        })
        .collect()
}

impl ksni::Tray for Item {
    fn id(&self) -> String {
        "cloudcord".into()
    }

    fn title(&self) -> String {
        "cloudcord".into()
    }

    fn category(&self) -> ksni::Category {
        ksni::Category::Communications
    }

    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        pixmaps(self.state.icons, self.state.icon())
    }

    fn tool_tip(&self) -> ksni::ToolTip {
        ksni::ToolTip {
            title: "cloudcord".into(),
            ..Default::default()
        }
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        self.send(Action::Show);
    }

    fn menu(&self) -> Vec<KsniItem<Self>> {
        let mut menu: Vec<KsniItem<Self>> = vec![
            StandardItem {
                label: "Open cloudcord".into(),
                activate: Box::new(|item: &mut Self| item.send(Action::Show)),
                ..Default::default()
            }
            .into(),
        ];
        for entry in self.state.menu().into_iter().skip(1) {
            let Some(entry) = entry else {
                menu.push(KsniItem::Separator);
                continue;
            };
            // The Windows menu's labels double an ampersand for its accelerator syntax.
            let label = entry.label.replace("&&", "&");
            let action = entry.action;
            let activate: Box<dyn Fn(&mut Self) + Send> = Box::new(move |item: &mut Self| {
                if let Some(action) = action {
                    item.send(action);
                }
            });
            menu.push(
                if action.is_some_and(|a| matches!(a, Action::Mute | Action::Deafen)) {
                    ksni::menu::CheckmarkItem {
                        label,
                        enabled: entry.enabled,
                        checked: entry.checked,
                        activate,
                        ..Default::default()
                    }
                    .into()
                } else {
                    StandardItem {
                        label,
                        enabled: entry.enabled && action.is_some(),
                        activate,
                        ..Default::default()
                    }
                    .into()
                },
            );
        }
        menu
    }

    fn watcher_online(&self) {
        ONLINE.store(true, Ordering::Relaxed);
    }

    fn watcher_offline(&self, reason: ksni::OfflineReason) -> bool {
        tracing::info!(?reason, "no tray to show the icon");
        ONLINE.store(false, Ordering::Relaxed);
        // Wait for it to come back.
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_icon_comes_at_each_size_as_argb() {
        for icon in [
            Icon::Default,
            Icon::Unread,
            Icon::Connected,
            Icon::Speaking,
            Icon::Muted,
            Icon::Deafened,
        ] {
            let icons = pixmaps(crate::branding::IconSet::CloudCord, icon);
            assert_eq!(icons.len(), SIZES.len(), "{icon:?}");
            for found in &icons {
                assert_eq!(found.data.len(), (found.width * found.height * 4) as usize);
            }
        }
        let (_, rgba) =
            crate::branding::tray_rgba(crate::branding::IconSet::CloudCord, Icon::Default, 22)
                .unwrap();
        let argb = &pixmaps(crate::branding::IconSet::CloudCord, Icon::Default)[0].data;
        let opaque = rgba
            .chunks_exact(4)
            .position(|pixel| pixel[3] == 255)
            .unwrap();
        assert_eq!(
            &argb[opaque * 4..opaque * 4 + 4],
            &[
                255,
                rgba[opaque * 4],
                rgba[opaque * 4 + 1],
                rgba[opaque * 4 + 2]
            ]
        );
    }
}
