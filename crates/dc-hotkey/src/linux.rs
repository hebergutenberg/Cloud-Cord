//! System-wide keybinds on Linux. On Wayland no client may read the keyboard, so every keybind is bound in one session
//! of the desktop portal's GlobalShortcuts, the user's desktop owns the keys, and `Activated` / `Deactivated` hold
//! and release them. On X11 the X server's raw input events (XInput 2) come whatever window has the focus and leave the
//! key to it; they feed the same [`Matcher`] the Windows hook does. Nothing is swallowed and nothing is logged.
//!
//! The portal side follows yapfast's `src/shortcuts.rs` (GPL-3.0, pull request 132): one session for every keybind,
//! the app named through `org.freedesktop.host.portal.Registry` first, and the keybind's keys offered as the
//! `preferred_trigger`. A keybind changed in settings gets a new id, so the desktop asks again with the new keys.

use crate::{Matcher, Part, linux_keys};
use futures_lite::StreamExt as _;
use std::collections::HashMap;
use std::sync::{
    Arc, Mutex, MutexGuard,
    atomic::{AtomicBool, AtomicU64, Ordering},
};
use std::thread::JoinHandle;
use std::time::Duration;
use x11rb::{
    connection::Connection as _,
    protocol::{
        Event,
        xinput::{self, ConnectionExt as _},
        xproto::{self, ConnectionExt as _},
    },
    rust_connection::RustConnection,
};
use zbus::zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Value};

/// The app id the portal knows gravecord by: the name of its desktop entry.
pub const APP_ID: &str = "gravecord";

const PORTAL: &str = "org.freedesktop.portal.Desktop";
const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";
const SHORTCUTS: &str = "org.freedesktop.portal.GlobalShortcuts";
/// Settings change keybinds a few at a time (the list is saved after each edit); they are bound together.
const SETTLE: Duration = Duration::from_millis(300);
const UNAVAILABLE: &str =
    "System-wide keybinds need the desktop's GlobalShortcuts portal on Wayland";

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// One registered keybind.
struct Entry {
    /// Stable for the keybind: the portal id is built from it.
    name: String,
    description: String,
    shortcut: Mutex<Vec<Part>>,
    matcher: Mutex<Matcher>,
    /// Held by the portal's `Activated`, apart from the matcher (which reads raw keys on X11).
    portal_held: AtomicBool,
    /// What the desktop says the trigger is, once it bound one.
    given: Mutex<Option<String>>,
    closed: AtomicBool,
    on_change: Box<dyn Fn(bool) + Send + Sync>,
}

impl Entry {
    /// Changes the matcher and reports a change of the held state, outside the lock.
    fn apply(&self, change: impl FnOnce(&mut Matcher) -> Option<bool>) {
        if self.closed.load(Ordering::Acquire) {
            return;
        }
        let changed = change(&mut lock(&self.matcher));
        if let Some(held) = changed {
            (self.on_change)(held);
        }
    }

    fn set_portal_held(&self, held: bool) {
        if self.closed.load(Ordering::Acquire) {
            return;
        }
        if self.portal_held.swap(held, Ordering::AcqRel) != held {
            (self.on_change)(held);
        }
    }

    /// The id the portal binds: the keybind's name and the keys it asks for, so new keys are a new request.
    fn portal_id(&self) -> String {
        let shortcut = lock(&self.shortcut);
        let trigger = linux_keys::portal_trigger(&shortcut).unwrap_or_else(|| "any".to_owned());
        let id = format!("{}.{}", self.name, trigger);
        id.chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '+') {
                    c
                } else {
                    '_'
                }
            })
            .collect()
    }

    fn close(&self) {
        let matcher_held = lock(&self.matcher).release_all() == Some(false);
        let portal_held = self.portal_held.swap(false, Ordering::AcqRel);
        if !self.closed.swap(true, Ordering::AcqRel) && (matcher_held || portal_held) {
            (self.on_change)(false);
        }
    }
}

struct MouseTapEntry {
    closed: AtomicBool,
    on_button: Box<dyn Fn(u32, bool) + Send + Sync>,
}

static ENTRIES: Mutex<Vec<Arc<Entry>>> = Mutex::new(Vec::new());
static MOUSE_TAPS: Mutex<Vec<Arc<MouseTapEntry>>> = Mutex::new(Vec::new());
static SERVICE: Mutex<Option<Service>> = Mutex::new(None);
static NAMES: AtomicU64 = AtomicU64::new(0);

enum Service {
    Portal(PortalService),
    /// Held for its thread, which reads every entry itself.
    X11 {
        _events: X11Service,
    },
}

impl Service {
    fn start() -> Result<Self, &'static str> {
        if wayland() {
            PortalService::start().map(Service::Portal)
        } else {
            X11Service::start().map(|events| Service::X11 { _events: events })
        }
    }

    /// The keybinds changed: the portal binds them again; the X11 matchers already read them.
    fn changed(&self) {
        if let Service::Portal(portal) = self {
            let _ = portal.changed.try_send(());
        }
    }

    fn watches_mouse(&self) -> bool {
        matches!(self, Service::X11 { .. })
    }
}

fn wayland() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_some_and(|value| !value.is_empty())
}

/// A running keybind. Dropping it, or [`Hook::stop`], takes it off the service and lets go of a held keybind.
pub struct Hook {
    entry: Arc<Entry>,
    stopped: bool,
}

/// Registers a keybind under a generated name. Prefer [`start_named`]: the desktop lists the keybind by its
/// description and remembers the trigger the user gave it by its name.
pub fn start(
    shortcut: Vec<Part>,
    on_change: impl Fn(bool) + Send + Sync + 'static,
) -> Result<Hook, &'static str> {
    let name = format!("keybind-{}", NAMES.fetch_add(1, Ordering::Relaxed));
    start_named(&name, "Keybind", shortcut, on_change)
}

/// Registers a keybind, starting the service if it is the first. `on_change(true)` is called when the whole keybind
/// goes down and `on_change(false)` when it is no longer down, including when the hook stops with it held. `name`
/// stays the same for the same keybind across runs; `description` is what the desktop shows for it.
pub fn start_named(
    name: &str,
    description: &str,
    shortcut: Vec<Part>,
    on_change: impl Fn(bool) + Send + Sync + 'static,
) -> Result<Hook, &'static str> {
    let mut service = lock(&SERVICE);
    if service.is_none() {
        *service = Some(Service::start()?);
    }
    let entry = Arc::new(Entry {
        name: name.to_owned(),
        description: description.to_owned(),
        matcher: Mutex::new(Matcher::new(shortcut.clone())),
        shortcut: Mutex::new(shortcut),
        portal_held: AtomicBool::new(false),
        given: Mutex::new(None),
        closed: AtomicBool::new(false),
        on_change: Box::new(on_change),
    });
    lock(&ENTRIES).push(entry.clone());
    if let Some(service) = service.as_ref() {
        service.changed();
    }
    Ok(Hook {
        entry,
        stopped: false,
    })
}

impl Hook {
    /// The keybind changed on the settings page.
    pub fn set_shortcut(&self, shortcut: Vec<Part>) {
        let before = self.entry.portal_id();
        *lock(&self.entry.shortcut) = shortcut.clone();
        self.entry.apply(|matcher| matcher.set_shortcut(shortcut));
        if self.entry.portal_id() != before
            && let Some(service) = lock(&SERVICE).as_ref()
        {
            service.changed();
        }
    }

    /// Hiding a mouse button from other apps needs a grab no Linux desktop gives; the button is always passed on.
    pub fn set_hide_mouse_button(&self, hide: bool) {
        let _ = hide;
    }

    /// Opt in (or out) of requiring a non-modifier press to trigger a modifier+main shortcut.
    pub fn set_trigger_on_main(&self, enabled: bool) {
        lock(&self.entry.matcher).set_trigger_on_main(enabled);
    }

    /// The trigger the desktop bound, in its own words (`Ctrl+Alt+M`), once it has; on X11 none.
    pub fn trigger_description(&self) -> Option<String> {
        lock(&self.entry.given).clone()
    }

    /// Removes the keybind and releases it.
    pub fn stop(mut self) {
        self.finish();
    }

    fn finish(&mut self) {
        if std::mem::replace(&mut self.stopped, true) {
            return;
        }
        {
            let mut service = lock(&SERVICE);
            let empty = {
                let mut entries = lock(&ENTRIES);
                entries.retain(|entry| !Arc::ptr_eq(entry, &self.entry));
                entries.is_empty() && lock(&MOUSE_TAPS).is_empty()
            };
            if empty {
                service.take();
            } else if let Some(service) = service.as_ref() {
                service.changed();
            }
        }
        self.entry.close();
    }
}

impl Drop for Hook {
    fn drop(&mut self) {
        self.finish();
    }
}

/// An active listener for global mouse button transitions (`(windows_button_code, down)`), for recording a keybind.
pub struct MouseTap {
    entry: Arc<MouseTapEntry>,
    stopped: bool,
}

/// Starts listening for mouse buttons in every window. X11 only: Wayland gives no client the pointer of another.
pub fn watch_mouse(
    on_button: impl Fn(u32, bool) + Send + Sync + 'static,
) -> Result<MouseTap, &'static str> {
    if wayland() {
        return Err("Wayland does not let an app see mouse buttons in other windows");
    }
    let mut service = lock(&SERVICE);
    if service.is_none() {
        *service = Some(Service::start()?);
    }
    if !service.as_ref().is_some_and(Service::watches_mouse) {
        return Err("Mouse buttons in other windows are not available here");
    }
    let entry = Arc::new(MouseTapEntry {
        closed: AtomicBool::new(false),
        on_button: Box::new(on_button),
    });
    lock(&MOUSE_TAPS).push(entry.clone());
    Ok(MouseTap {
        entry,
        stopped: false,
    })
}

impl MouseTap {
    pub fn stop(mut self) {
        self.finish();
    }

    fn finish(&mut self) {
        if std::mem::replace(&mut self.stopped, true) {
            return;
        }
        self.entry.closed.store(true, Ordering::Release);
        let mut service = lock(&SERVICE);
        let empty = {
            let entries_empty = lock(&ENTRIES).is_empty();
            let mut taps = lock(&MOUSE_TAPS);
            taps.retain(|tap| !Arc::ptr_eq(tap, &self.entry));
            entries_empty && taps.is_empty()
        };
        if empty {
            service.take();
        }
    }
}

impl Drop for MouseTap {
    fn drop(&mut self) {
        self.finish();
    }
}

// ----- the portal -----

/// The thread that keeps the portal session; dropping this ends it (the channel closes and the connection with it).
struct PortalService {
    changed: async_channel::Sender<()>,
}

impl PortalService {
    fn start() -> Result<Self, &'static str> {
        if !zbus::block_on(portal_available()) {
            return Err(UNAVAILABLE);
        }
        let (changed, wake) = async_channel::bounded(1);
        std::thread::Builder::new()
            .name("dc-hotkey-portal".into())
            .spawn(move || zbus::block_on(keep_bound(wake)))
            .map_err(|_| UNAVAILABLE)?;
        Ok(Self { changed })
    }
}

/// Whether the session bus has a GlobalShortcuts portal, asked once per service start.
async fn portal_available() -> bool {
    let Ok(connection) = zbus::Connection::session().await else {
        return false;
    };
    let reply = connection
        .call_method(
            Some(PORTAL),
            PORTAL_PATH,
            Some("org.freedesktop.DBus.Properties"),
            "Get",
            &(SHORTCUTS, "version"),
        )
        .await;
    reply.is_ok()
}

/// One binding asked of the portal: its id, description, preferred trigger.
type Wanted = (String, String, Option<String>);

/// The keybinds as the portal is asked for them, one per distinct id.
fn wanted() -> Vec<Wanted> {
    let mut wanted: Vec<Wanted> = Vec::new();
    for entry in lock(&ENTRIES).iter() {
        let id = entry.portal_id();
        if wanted.iter().any(|(other, ..)| *other == id) {
            continue;
        }
        let trigger = linux_keys::portal_trigger(&lock(&entry.shortcut));
        wanted.push((id, entry.description.clone(), trigger));
    }
    wanted
}

fn release_portal_keys() {
    for entry in lock(&ENTRIES).iter() {
        entry.set_portal_held(false);
    }
}

enum Ended {
    /// The keybinds changed: bind them again.
    Changed,
    /// The service stopped.
    Gone,
}

/// Binds the keybinds, and binds them again whenever they change, until the service stops.
async fn keep_bound(wake: async_channel::Receiver<()>) {
    loop {
        async_io::Timer::after(SETTLE).await;
        while wake.try_recv().is_ok() {}
        let wanted = wanted();
        let ended = if wanted.is_empty() {
            Ok(Ended::Changed)
        } else {
            session(&wanted, &wake).await
        };
        release_portal_keys();
        let waiting = match ended {
            Ok(Ended::Gone) => return,
            Ok(Ended::Changed) if !wanted.is_empty() => continue,
            Ok(Ended::Changed) => true,
            Err(error) => {
                tracing::warn!("global shortcuts portal: {error:#}");
                true
            }
        };
        // Nothing to bind, or the desktop refused: wait for the next change rather than ask again at once.
        if waiting && wake.recv().await.is_err() {
            return;
        }
    }
}

/// One portal session: bound, then held as the desktop says until the keybinds change or the session ends.
async fn session(wanted: &[Wanted], wake: &async_channel::Receiver<()>) -> anyhow::Result<Ended> {
    use anyhow::{Context as _, anyhow, bail};
    let connection = zbus::Connection::session().await?;
    // Outside a sandbox the portal cannot tell which app is asking; older portals lack the registry.
    let _ = connection
        .call_method(
            Some(PORTAL),
            PORTAL_PATH,
            Some("org.freedesktop.host.portal.Registry"),
            "Register",
            &(APP_ID, HashMap::<&str, Value>::new()),
        )
        .await;
    let rule = zbus::MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .sender(PORTAL)?
        .build();
    let mut signals = zbus::MessageStream::for_match_rule(rule, &connection, Some(32)).await?;
    let sender = connection
        .unique_name()
        .context("no name on the session bus")?
        .trim_start_matches(':')
        .replace('.', "_");
    static TOKENS: AtomicU64 = AtomicU64::new(0);
    let token = format!(
        "gravecord_{}_{}",
        std::process::id(),
        TOKENS.fetch_add(1, Ordering::Relaxed)
    );
    let request = |step: &str| format!("{PORTAL_PATH}/request/{sender}/{token}_{step}");

    let options = HashMap::from([
        ("handle_token", Value::from(format!("{token}_session"))),
        ("session_handle_token", Value::from(token.clone())),
    ]);
    connection
        .call_method(
            Some(PORTAL),
            PORTAL_PATH,
            Some(SHORTCUTS),
            "CreateSession",
            &(options,),
        )
        .await?;
    let results = response(&mut signals, &request("session")).await?;
    let session = match results.get("session_handle").map(|value| &**value) {
        Some(Value::Str(handle)) => OwnedObjectPath::try_from(handle.as_str())?,
        Some(Value::ObjectPath(handle)) => handle.clone().into(),
        _ => bail!("the portal gave no session"),
    };

    let shortcuts: Vec<(&str, HashMap<&str, Value>)> = wanted
        .iter()
        .map(|(id, description, trigger)| {
            let mut details = HashMap::from([("description", Value::from(description.as_str()))]);
            if let Some(trigger) = trigger {
                details.insert("preferred_trigger", Value::from(trigger.as_str()));
            }
            (id.as_str(), details)
        })
        .collect();
    let options = HashMap::from([("handle_token", Value::from(format!("{token}_bind")))]);
    connection
        .call_method(
            Some(PORTAL),
            PORTAL_PATH,
            Some(SHORTCUTS),
            "BindShortcuts",
            &(&session, shortcuts, "", options),
        )
        .await?;
    let results = response(&mut signals, &request("bind")).await?;
    record_given(&described(&results));

    loop {
        let next = futures_lite::future::or(async { Some(signals.next().await) }, async {
            match wake.recv().await {
                Ok(()) => None,
                Err(_) => Some(None),
            }
        })
        .await;
        let message = match next {
            None => return Ok(Ended::Changed),
            Some(None) => return Ok(Ended::Gone),
            Some(Some(message)) => message?,
        };
        let header = message.header();
        let down = match header.member().map(|member| member.as_str()) {
            Some("Activated") => true,
            Some("Deactivated") => false,
            Some("ShortcutsChanged") => {
                if let Ok((path, shortcuts)) = message
                    .body()
                    .deserialize::<(ObjectPath, Vec<(String, HashMap<String, OwnedValue>)>)>()
                    && path == *session
                {
                    record_given(&trigger_descriptions(&shortcuts));
                }
                continue;
            }
            Some("Closed") if header.path().is_some_and(|path| *path == *session) => {
                return Err(anyhow!("the desktop closed the keybinds' session"));
            }
            _ => continue,
        };
        if let Ok((path, id, ..)) =
            message
                .body()
                .deserialize::<(ObjectPath, &str, u64, HashMap<String, OwnedValue>)>()
            && path == *session
        {
            let entries: Vec<Arc<Entry>> = lock(&ENTRIES)
                .iter()
                .filter(|entry| entry.portal_id() == id)
                .cloned()
                .collect();
            for entry in entries {
                entry.set_portal_held(down);
            }
        }
    }
}

/// Waits for the portal's answer to a request, at its object path.
async fn response(
    signals: &mut zbus::MessageStream,
    request: &str,
) -> anyhow::Result<HashMap<String, OwnedValue>> {
    while let Some(message) = signals.next().await {
        let message = message?;
        let header = message.header();
        if header
            .member()
            .is_none_or(|member| member.as_str() != "Response")
            || header.path().is_none_or(|path| path.as_str() != request)
        {
            continue;
        }
        let (code, results) = message
            .body()
            .deserialize::<(u32, HashMap<String, OwnedValue>)>()?;
        return match code {
            0 => Ok(results),
            1 => Err(anyhow::anyhow!("the keybinds were declined")),
            _ => Err(anyhow::anyhow!("the portal failed ({code})")),
        };
    }
    Err(anyhow::anyhow!("the session bus closed"))
}

fn described(results: &HashMap<String, OwnedValue>) -> HashMap<String, String> {
    results
        .get("shortcuts")
        .and_then(|value| {
            Vec::<(String, HashMap<String, OwnedValue>)>::try_from(value.try_clone().ok()?).ok()
        })
        .map(|shortcuts| trigger_descriptions(&shortcuts))
        .unwrap_or_default()
}

fn trigger_descriptions(
    shortcuts: &[(String, HashMap<String, OwnedValue>)],
) -> HashMap<String, String> {
    shortcuts
        .iter()
        .filter_map(|(id, details)| {
            match details.get("trigger_description").map(|value| &**value) {
                Some(Value::Str(text)) => Some((id.clone(), text.to_string())),
                _ => None,
            }
        })
        .collect()
}

fn record_given(given: &HashMap<String, String>) {
    for entry in lock(&ENTRIES).iter() {
        if let Some(text) = given.get(&entry.portal_id()) {
            *lock(&entry.given) = (!text.is_empty()).then(|| text.clone());
        }
    }
}

// ----- X11 -----

/// XInput 2's raw key and button events from the root window, read on a thread of their own.
struct X11Service {
    connection: Arc<RustConnection>,
    window: xproto::Window,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl X11Service {
    fn start() -> Result<Self, &'static str> {
        const NO_X11: &str = "System-wide keybinds need an X server with XInput 2";
        let (connection, screen) = x11rb::connect(None).map_err(|_| NO_X11)?;
        let root = connection.setup().roots[screen].root;
        let version = connection
            .xinput_xi_query_version(2, 2)
            .map_err(|_| NO_X11)?
            .reply()
            .map_err(|_| NO_X11)?;
        if version.major_version < 2 {
            return Err(NO_X11);
        }
        // A window of its own, to wake the thread with when stopping.
        let window = connection.generate_id().map_err(|_| NO_X11)?;
        connection
            .create_window(
                0,
                window,
                root,
                0,
                0,
                1,
                1,
                0,
                xproto::WindowClass::INPUT_ONLY,
                0,
                &xproto::CreateWindowAux::new(),
            )
            .map_err(|_| NO_X11)?;
        connection
            .xinput_xi_select_events(
                root,
                &[xinput::EventMask {
                    deviceid: xinput::Device::ALL_MASTER.into(),
                    mask: vec![
                        xinput::XIEventMask::RAW_KEY_PRESS
                            | xinput::XIEventMask::RAW_KEY_RELEASE
                            | xinput::XIEventMask::RAW_BUTTON_PRESS
                            | xinput::XIEventMask::RAW_BUTTON_RELEASE,
                    ],
                }],
            )
            .map_err(|_| NO_X11)?;
        connection.flush().map_err(|_| NO_X11)?;
        let connection = Arc::new(connection);
        let stop = Arc::new(AtomicBool::new(false));
        let (waiting, stopped) = (connection.clone(), stop.clone());
        let thread = std::thread::Builder::new()
            .name("dc-hotkey-x11".into())
            .spawn(move || {
                while !stopped.load(Ordering::Acquire) {
                    match waiting.wait_for_event() {
                        // X11 key codes are evdev's plus 8.
                        Ok(Event::XinputRawKeyPress(event)) => key(event.detail, true),
                        Ok(Event::XinputRawKeyRelease(event)) => key(event.detail, false),
                        Ok(Event::XinputRawButtonPress(event)) => button(event.detail, true),
                        Ok(Event::XinputRawButtonRelease(event)) => button(event.detail, false),
                        Ok(_) => {}
                        Err(error) => {
                            tracing::warn!(%error, "lost the X server's input events");
                            break;
                        }
                    }
                }
                for entry in entries() {
                    entry.apply(Matcher::release_all);
                }
            })
            .map_err(|_| NO_X11)?;
        Ok(Self {
            connection,
            window,
            stop,
            thread: Some(thread),
        })
    }
}

fn entries() -> Vec<Arc<Entry>> {
    lock(&ENTRIES).clone()
}

fn key(detail: u32, down: bool) {
    let Some(code) = linux_keys::windows_key(detail.saturating_sub(8)) else {
        return;
    };
    for entry in entries() {
        entry.apply(|matcher| matcher.key(code, down));
    }
}

fn button(detail: u32, down: bool) {
    let Some(code) = linux_keys::windows_button(detail) else {
        return;
    };
    for entry in entries() {
        entry.apply(|matcher| matcher.button(code, down));
    }
    let taps = lock(&MOUSE_TAPS).clone();
    for tap in taps {
        if !tap.closed.load(Ordering::Acquire) {
            (tap.on_button)(code, down);
        }
    }
}

impl Drop for X11Service {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let wake =
            xproto::ClientMessageEvent::new(32, self.window, xproto::AtomEnum::NONE, [0u32; 5]);
        let sent = self
            .connection
            .send_event(false, self.window, xproto::EventMask::NO_EVENT, wake)
            .is_ok()
            && self.connection.flush().is_ok();
        if sent && let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Never made on Linux; [`watch_modifiers`] refuses and callers fall back to window modifier state.
pub struct ModifierTap(());

/// Refuses: side-specific modifier tap is currently only implemented on Windows.
pub fn watch_modifiers(
    on_modifier: impl Fn(u32, bool) + Send + Sync + 'static,
) -> Result<ModifierTap, &'static str> {
    let _ = on_modifier;
    Err("Side-specific modifier recording is not available on this platform")
}

impl ModifierTap {
    pub fn stop(self) {}
}

/// Side-specific modifier query; `None` lets callers fall back to window modifier booleans.
pub fn active_modifier_codes(
    control: bool,
    shift: bool,
    alt: bool,
    platform: bool,
) -> Option<Vec<u32>> {
    let _ = (control, shift, alt, platform);
    None
}

pub fn raw_mouse_active() -> bool {
    false
}
