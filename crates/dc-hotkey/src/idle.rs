//! Read-only system input age. This does not change the account's presence or install an input hook.

#[cfg(windows)]
pub fn system_idle_ms() -> Option<u64> {
    use windows_sys::Win32::{
        System::SystemInformation::GetTickCount,
        UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO},
    };
    let mut input = LASTINPUTINFO {
        cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32,
        dwTime: 0,
    };
    // Both API timestamps use the same wrapping 32-bit millisecond clock.
    unsafe {
        if GetLastInputInfo(&mut input) == 0 {
            return None;
        }
        Some(u64::from(GetTickCount().wrapping_sub(input.dwTime)))
    }
}

/// How long ago the user gave input anywhere in the session. On Wayland: GNOME's Mutter idle monitor over D-Bus, else
/// the compositor's ext-idle-notify-v1 (KDE, wlroots, COSMIC), which only tells when a minute has passed without
/// input, so less reads as none. On X11: the screen saver extension. A Wayland session's X server only sees its own X
/// clients' input, so it is not asked there. After Serein's `platform/src/idle.rs`.
#[cfg(target_os = "linux")]
pub fn system_idle_ms() -> Option<u64> {
    if std::env::var_os("WAYLAND_DISPLAY").is_some_and(|value| !value.is_empty()) {
        return mutter_idle_ms().or_else(wayland::idle_ms);
    }
    x11_idle_ms()
}

/// GNOME's idle monitor, on a session bus connection made once and given a call timeout.
#[cfg(target_os = "linux")]
fn mutter_idle_ms() -> Option<u64> {
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicBool, Ordering};
    static BUS: OnceLock<Option<zbus::Connection>> = OnceLock::new();
    // Asked once: a desktop without the service is not asked again on every poll.
    static ABSENT: AtomicBool = AtomicBool::new(false);
    if ABSENT.load(Ordering::Relaxed) {
        return None;
    }
    let bus = BUS
        .get_or_init(|| {
            zbus::block_on(async {
                zbus::connection::Builder::session()
                    .ok()?
                    .method_timeout(std::time::Duration::from_secs(2))
                    .build()
                    .await
                    .ok()
            })
        })
        .as_ref()?;
    let reply = zbus::block_on(bus.call_method(
        Some("org.gnome.Mutter.IdleMonitor"),
        "/org/gnome/Mutter/IdleMonitor/Core",
        Some("org.gnome.Mutter.IdleMonitor"),
        "GetIdletime",
        &(),
    ));
    match reply {
        Ok(reply) => reply.body().deserialize::<u64>().ok(),
        Err(_) => {
            ABSENT.store(true, Ordering::Relaxed);
            None
        }
    }
}

#[cfg(target_os = "linux")]
fn x11_idle_ms() -> Option<u64> {
    use std::sync::OnceLock;
    use x11rb::connection::Connection;
    use x11rb::protocol::screensaver::ConnectionExt;
    use x11rb::rust_connection::RustConnection;

    static SERVER: OnceLock<Option<(RustConnection, u32)>> = OnceLock::new();
    let (connection, root) = SERVER
        .get_or_init(|| {
            let (connection, screen) = x11rb::connect(None).ok()?;
            let root = connection.setup().roots.get(screen)?.root;
            Some((connection, root))
        })
        .as_ref()?;
    let info = connection
        .screensaver_query_info(*root)
        .ok()?
        .reply()
        .ok()?;
    Some(u64::from(info.ms_since_user_input))
}

/// ext-idle-notify-v1 on a Wayland connection of its own, read by a thread that waits on its events.
#[cfg(target_os = "linux")]
mod wayland {
    use std::sync::{Arc, Mutex, OnceLock, PoisonError};
    use std::time::{Duration, Instant};
    use wayland_client::{
        Connection, Dispatch, QueueHandle, delegate_noop,
        protocol::{wl_registry, wl_seat::WlSeat},
    };
    use wayland_protocols::ext::idle_notify::v1::client::{
        ext_idle_notification_v1::{self as notification, ExtIdleNotificationV1},
        ext_idle_notifier_v1::ExtIdleNotifierV1,
    };

    /// The compositor only tells when this passes without input.
    const THRESHOLD: Duration = Duration::from_secs(60);

    #[derive(Clone, Copy)]
    enum Status {
        Active,
        Idled(Instant),
        Gone,
    }

    struct State {
        status: Arc<Mutex<Status>>,
        seat: Option<WlSeat>,
        notifier: Option<ExtIdleNotifierV1>,
    }

    pub(super) fn idle_ms() -> Option<u64> {
        // Set up once; a compositor without the protocol is not asked again on every poll.
        static STATUS: OnceLock<Option<Arc<Mutex<Status>>>> = OnceLock::new();
        let status = STATUS.get_or_init(start).as_ref()?;
        let status = *status.lock().unwrap_or_else(PoisonError::into_inner);
        idle_of(status, Instant::now())
    }

    fn idle_of(status: Status, now: Instant) -> Option<u64> {
        match status {
            Status::Active => Some(0),
            // `idled` comes THRESHOLD after the last input.
            Status::Idled(since) => {
                Some((THRESHOLD + now.saturating_duration_since(since)).as_millis() as u64)
            }
            Status::Gone => None,
        }
    }

    fn start() -> Option<Arc<Mutex<Status>>> {
        let connection = Connection::connect_to_env().ok()?;
        let mut queue = connection.new_event_queue::<State>();
        let handle = queue.handle();
        let status = Arc::new(Mutex::new(Status::Active));
        let mut state = State {
            status: status.clone(),
            seat: None,
            notifier: None,
        };
        let _registry = connection.display().get_registry(&handle, ());
        queue.roundtrip(&mut state).ok()?;
        let (seat, notifier) = (state.seat.take()?, state.notifier.take()?);
        notifier.get_idle_notification(THRESHOLD.as_millis() as u32, &seat, &handle, ());
        std::thread::Builder::new()
            .name("dc-hotkey-idle".into())
            .spawn(move || {
                let _connection = connection;
                while queue.blocking_dispatch(&mut state).is_ok() {}
                *state.status.lock().unwrap_or_else(PoisonError::into_inner) = Status::Gone;
            })
            .ok()?;
        Some(status)
    }

    impl Dispatch<wl_registry::WlRegistry, ()> for State {
        fn event(
            state: &mut Self,
            registry: &wl_registry::WlRegistry,
            event: wl_registry::Event,
            _: &(),
            _: &Connection,
            handle: &QueueHandle<Self>,
        ) {
            if let wl_registry::Event::Global {
                name, interface, ..
            } = event
            {
                if interface == "wl_seat" && state.seat.is_none() {
                    state.seat = Some(registry.bind(name, 1, handle, ()));
                } else if interface == "ext_idle_notifier_v1" && state.notifier.is_none() {
                    state.notifier = Some(registry.bind(name, 1, handle, ()));
                }
            }
        }
    }

    impl Dispatch<ExtIdleNotificationV1, ()> for State {
        fn event(
            state: &mut Self,
            _: &ExtIdleNotificationV1,
            event: notification::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            let next = match event {
                notification::Event::Idled => Status::Idled(Instant::now()),
                notification::Event::Resumed => Status::Active,
                _ => return,
            };
            *state.status.lock().unwrap_or_else(PoisonError::into_inner) = next;
        }
    }

    delegate_noop!(State: ignore WlSeat);
    delegate_noop!(State: ignore ExtIdleNotifierV1);

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn idle_counts_from_the_last_input_a_threshold_before_the_notice() {
            let now = Instant::now();
            assert_eq!(idle_of(Status::Active, now), Some(0));
            assert_eq!(idle_of(Status::Gone, now), None);
            let since = now - Duration::from_secs(30);
            assert_eq!(idle_of(Status::Idled(since), now), Some(90_000));
        }
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
pub fn system_idle_ms() -> Option<u64> {
    None
}
