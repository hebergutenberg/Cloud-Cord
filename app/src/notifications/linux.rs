//! Desktop notifications over the XDG notifications D-Bus interface (`org.freedesktop.Notifications`), all sent,
//! closed and listened to on one session bus connection that lives as long as the app: the server keeps a
//! notification's actions only while the connection that sent it is there, so one sent from a connection of its own
//! (as notify-rust does) can no longer be clicked once its popup has gone to the history. Activating one opens its
//! channel and brings the window forward, like a clicked toast, with the activation token the server sends before the
//! click (notification spec 1.2, `ActivationToken`) so a Wayland compositor gives the window focus; reading the
//! channel closes its notifications, as Windows takes a channel's toasts out of the Action Center.
//! The taskbar badge and the window's flashing go out as the `com.canonical.Unity.LauncherEntry` signal, which KDE's
//! task manager and most docks (Dash to Dock, Plank, Latte) read for cloudcord.desktop: the count, and urgency while a
//! mention waits. Capture runs never construct this worker.

use super::{Command, Notice};
use crate::net::Update;
use dc_state::Id;
use std::collections::HashMap;
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc::UnboundedSender;

/// The action key the server sends when the notification's body is activated.
const DEFAULT_ACTION: &str = "default";
/// The notifications kept per channel for closing; past it the oldest are forgotten (and stay until dismissed).
const MAX_SHOWN_PER_CHANNEL: usize = 32;

/// The server's ids of the notifications shown for each channel, until the channel is read.
#[derive(Default)]
struct Shown(Mutex<HashMap<Id, Vec<u32>>>);

impl Shown {
    fn add(&self, channel: Id, id: u32) {
        let mut shown = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let ids = shown.entry(channel).or_default();
        if ids.len() == MAX_SHOWN_PER_CHANNEL {
            ids.remove(0);
        }
        ids.push(id);
    }

    /// The channel a notification of ours was shown for.
    fn channel_of(&self, id: u32) -> Option<Id> {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .find_map(|(channel, ids)| ids.contains(&id).then_some(*channel))
    }

    fn take(&self, channel: Id) -> Vec<u32> {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&channel)
            .unwrap_or_default()
    }
}

const SERVICE: &str = "org.freedesktop.Notifications";
const PATH: &str = "/org/freedesktop/Notifications";

/// Closes notifications by the server's ids; one already dismissed is no error worth telling.
fn close(bus: &zbus::blocking::Connection, ids: &[u32]) {
    for id in ids {
        let _ = bus.call_method(
            Some(SERVICE),
            PATH,
            Some(SERVICE),
            "CloseNotification",
            &(*id,),
        );
    }
}

/// `Notify`: the notice with its body as the default action, under cloudcord's desktop entry (which the server shows
/// it as, and finds its icon and settings by), the author's avatar as its icon, and the server's own timeout.
fn show(
    bus: &zbus::blocking::Connection,
    notice: Notice,
    icon: Option<&std::path::Path>,
    shown: &Shown,
) {
    use zbus::zvariant::Value;
    let hints: HashMap<&str, Value> = HashMap::from([
        ("category", Value::from("im.received")),
        ("desktop-entry", Value::from("cloudcord")),
    ]);
    let icon = icon
        .map(|path| path.to_string_lossy().into_owned())
        .unwrap_or_default();
    let reply = bus.call_method(
        Some(SERVICE),
        PATH,
        Some(SERVICE),
        "Notify",
        &(
            "cloudcord",
            0u32,
            icon.as_str(),
            notice.title.as_str(),
            notice.body.as_str(),
            vec![DEFAULT_ACTION, DEFAULT_ACTION],
            hints,
            -1i32,
        ),
    );
    match reply.and_then(|reply| reply.body().deserialize::<u32>()) {
        Ok(id) => shown.add(notice.channel, id),
        Err(error) => tracing::warn!(%error, "desktop notification failed"),
    }
}

/// The activation token of the last notification clicked, until the window takes it.
static ACTIVATION_TOKEN: Mutex<Option<String>> = Mutex::new(None);

pub(crate) fn take_activation_token() -> Option<String> {
    ACTIVATION_TOKEN
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take()
}

/// What a signal from the notification server means for us.
#[derive(Debug, PartialEq, Eq)]
enum Signal {
    /// `ActivationToken`: the token to focus the window with, sent just before the click it belongs to.
    Token(u32, String),
    /// `ActionInvoked` with the default action: the notification's body was clicked.
    Clicked(u32),
    Other,
}

fn signal(member: &str, body: &zbus::message::Body) -> Signal {
    match member {
        "ActivationToken" => body
            .deserialize::<(u32, String)>()
            .map_or(Signal::Other, |(id, token)| Signal::Token(id, token)),
        "ActionInvoked" => match body.deserialize::<(u32, String)>() {
            Ok((id, action)) if action == DEFAULT_ACTION => Signal::Clicked(id),
            _ => Signal::Other,
        },
        _ => Signal::Other,
    }
}

/// Reads the server's signals on a connection of its own: a click on one of our notifications opens its channel,
/// with the token the server sent for it. The server sends them to every client, so only our ids count.
fn listen(
    bus: &zbus::blocking::Connection,
    updates: UnboundedSender<Update>,
    shown: Arc<Shown>,
) -> zbus::Result<()> {
    let rule = zbus::MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .interface("org.freedesktop.Notifications")?
        .path("/org/freedesktop/Notifications")?
        .build();
    let mut tokens: HashMap<u32, String> = HashMap::new();
    for message in zbus::blocking::MessageIterator::for_match_rule(rule, bus, Some(64))? {
        let Ok(message) = message else { continue };
        let header = message.header();
        let Some(member) = header.member() else {
            continue;
        };
        match signal(member.as_str(), &message.body()) {
            Signal::Token(id, token) => {
                if shown.channel_of(id).is_some() {
                    tokens.insert(id, token);
                }
            }
            Signal::Clicked(id) => {
                if let Some(channel) = shown.channel_of(id) {
                    *ACTIVATION_TOKEN.lock().unwrap_or_else(|e| e.into_inner()) =
                        tokens.remove(&id);
                    let _ = updates.send(Update::NotificationClicked(channel));
                }
            }
            Signal::Other => {}
        }
    }
    Ok(())
}

/// What the launcher entry says: the count it shows, whether it shows one, and whether the entry asks for attention.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Launcher {
    count: i64,
    urgent: bool,
}

impl Launcher {
    /// The badge's count as the taskbar takes it: a count shows, an unread dot (-1) and none (0) show nothing, as no
    /// launcher draws a dot.
    fn shown(self) -> Option<i64> {
        (self.count > 0).then_some(self.count)
    }
}

/// Sends the launcher entry's state on the session bus, made once.
fn update_launcher(launcher: Launcher) {
    use std::collections::HashMap;
    use std::sync::OnceLock;
    use zbus::zvariant::Value;
    static BUS: OnceLock<Option<zbus::blocking::Connection>> = OnceLock::new();
    let Some(bus) = BUS
        .get_or_init(|| zbus::blocking::Connection::session().ok())
        .as_ref()
    else {
        return;
    };
    let shown = launcher.shown();
    let properties: HashMap<&str, Value> = HashMap::from([
        ("count", Value::from(shown.unwrap_or(0))),
        ("count-visible", Value::from(shown.is_some())),
        ("urgent", Value::from(launcher.urgent)),
    ]);
    let sent = bus.emit_signal(
        None::<&str>,
        "/com/canonical/unity/launcherentry/cloudcord",
        "com.canonical.Unity.LauncherEntry",
        "Update",
        &("application://cloudcord.desktop", properties),
    );
    if let Err(error) = sent {
        tracing::debug!(%error, "launcher entry not updated");
    }
}

pub(super) fn run(commands: Receiver<Command>, updates: UnboundedSender<Update>) {
    let shown = Arc::new(Shown::default());
    let bus = match zbus::blocking::Connection::session() {
        Ok(bus) => Some(bus),
        Err(error) => {
            tracing::warn!(%error, "no session bus: desktop notifications are off");
            None
        }
    };
    if let Some(bus) = bus.clone() {
        let listener = (updates.clone(), shown.clone());
        let started = std::thread::Builder::new()
            .name("cloudcord-notification-clicks".to_owned())
            .spawn(move || {
                if let Err(error) = listen(&bus, listener.0, listener.1) {
                    tracing::warn!(%error, "notification clicks unavailable");
                }
            });
        if let Err(error) = started {
            tracing::warn!(%error, "notification clicks unavailable");
        }
    }
    let mut launcher = Launcher::default();
    for command in commands {
        let before = launcher;
        match command {
            Command::Show(notice, icon) => {
                if let Some(bus) = &bus {
                    show(bus, notice, icon.as_deref(), &shown);
                }
            }
            Command::Clear(channel) => {
                if let Some(bus) = &bus {
                    close(bus, &shown.take(channel));
                }
            }
            Command::Badge(count, _) => launcher.count = count,
            Command::Flash(enabled) => launcher.urgent = enabled,
            Command::Window(_) | Command::TaskbarReady => {}
        }
        if launcher != before {
            update_launcher(launcher);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_channel_s_notifications_are_taken_once_and_bounded() {
        let shown = Shown::default();
        for id in 0..40 {
            shown.add(7, id);
        }
        shown.add(8, 100);
        let taken = shown.take(7);
        assert_eq!(taken.len(), MAX_SHOWN_PER_CHANNEL);
        assert_eq!(taken.first(), Some(&8), "the oldest are forgotten");
        assert!(shown.take(7).is_empty());
        assert_eq!(shown.take(8), [100]);
    }

    #[test]
    fn a_notification_is_found_by_its_id() {
        let shown = Shown::default();
        shown.add(7, 1);
        shown.add(8, 2);
        assert_eq!(shown.channel_of(2), Some(8));
        assert_eq!(shown.channel_of(3), None, "another app's notification");
    }

    #[test]
    fn only_a_count_shows_on_the_launcher() {
        let shown = |count| {
            Launcher {
                count,
                urgent: false,
            }
            .shown()
        };
        assert_eq!(shown(3), Some(3));
        assert_eq!(shown(0), None);
        assert_eq!(shown(-1), None, "an unread dot has no launcher form");
    }
}
