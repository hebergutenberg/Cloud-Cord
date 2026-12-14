//! Where the main window was: its size, its place, whether it was maximized or full screen, and on which display. The
//! official client keeps this (`windowState`) and opens where it was closed. Not every desktop lets an app choose its
//! place: Wayland compositors place windows themselves, so there the size and the maximized state come back and the
//! compositor decides where.
//!
//! "Remember the window's size and position" (System, Linux) turns it off; elsewhere it is always on.

use gpui::{App, Bounds, Context, Pixels, Subscription, Window, WindowBounds, point, px, size};
use serde_json::{Value, json};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

/// The System page's switch, a local preference.
pub const REMEMBER: &str = "linux_remember_window";
const STORE_KEY: &str = "window.state";
/// A resize sends a bounds change for each step: the state is written once the window has been still this long.
const SETTLE: Duration = Duration::from_millis(500);

/// What was stored, as the window opens it: the bounds and the display they were on.
#[derive(Clone, Debug, PartialEq)]
pub struct Saved {
    pub bounds: WindowBounds,
    pub display: Option<String>,
}

/// Whether the window's state is kept: the switch on Linux, read from the stored preferences.
pub fn remembers() -> bool {
    !cfg!(target_os = "linux")
        || crate::storage::get("settings.prefs")
            .and_then(|prefs| prefs.get(REMEMBER)?.as_bool())
            .unwrap_or(true)
}

/// The bounds to open with: the stored ones, when kept, on a display that is still there and of at least
/// `min_size`; else `default`.
pub fn bounds(
    default: Bounds<Pixels>,
    min_size: gpui::Size<Pixels>,
    cx: &App,
) -> (WindowBounds, Option<gpui::DisplayId>) {
    let fallback = (WindowBounds::Windowed(default), None);
    if !remembers() {
        return fallback;
    }
    let Some(saved) = crate::storage::get(STORE_KEY).and_then(|value| parse(&value)) else {
        return fallback;
    };
    let displays = cx.displays();
    let display = saved.display.as_deref().and_then(|uuid| {
        displays
            .iter()
            .find(|display| display.uuid().is_ok_and(|known| known.to_string() == uuid))
    });
    let restore = saved.bounds.get_bounds();
    let restore = Bounds {
        size: size(
            restore.size.width.max(min_size.width),
            restore.size.height.max(min_size.height),
        ),
        ..restore
    };
    // A place on no display (one unplugged since) is not used; the size still is.
    let on_screen = displays
        .iter()
        .any(|display| display.bounds().intersects(&restore));
    let restore = if on_screen {
        restore
    } else {
        Bounds::centered_at(default.center(), restore.size)
    };
    let bounds = match saved.bounds {
        WindowBounds::Windowed(_) => WindowBounds::Windowed(restore),
        WindowBounds::Maximized(_) => WindowBounds::Maximized(restore),
        WindowBounds::Fullscreen(_) => WindowBounds::Fullscreen(restore),
    };
    (bounds, display.map(|display| display.id()))
}

/// Keeps the window's state as it changes, while the switch is on.
pub fn watch<T: 'static>(window: &mut Window, cx: &mut Context<T>) -> Subscription {
    static CHANGES: AtomicU64 = AtomicU64::new(0);
    cx.observe_window_bounds(window, |_, window, cx| {
        if !remembers() {
            return;
        }
        let saved = Saved {
            // The bounds a window opens with include a drawn frame's shadow, so those are kept: the inner ones
            // would open a little smaller each time.
            bounds: window.window_bounds(),
            display: window
                .display(cx)
                .and_then(|display| display.uuid().ok())
                .map(|uuid| uuid.to_string()),
        };
        let change = CHANGES.fetch_add(1, Ordering::Relaxed) + 1;
        cx.spawn(async move |_, cx| {
            cx.background_executor().timer(SETTLE).await;
            if CHANGES.load(Ordering::Relaxed) == change {
                crate::storage::set(STORE_KEY, value(&saved));
            }
        })
        .detach();
    })
}

fn value(saved: &Saved) -> Value {
    let (state, bounds) = match saved.bounds {
        WindowBounds::Windowed(bounds) => ("windowed", bounds),
        WindowBounds::Maximized(bounds) => ("maximized", bounds),
        WindowBounds::Fullscreen(bounds) => ("fullscreen", bounds),
    };
    json!({
        "state": state,
        "x": f32::from(bounds.origin.x),
        "y": f32::from(bounds.origin.y),
        "width": f32::from(bounds.size.width),
        "height": f32::from(bounds.size.height),
        "display": saved.display,
    })
}

fn parse(value: &Value) -> Option<Saved> {
    let number = |key: &str| {
        value[key]
            .as_f64()
            .filter(|n| n.is_finite())
            .map(|n| n as f32)
    };
    let (width, height) = (number("width")?, number("height")?);
    if !(1. ..=32768.).contains(&width) || !(1. ..=32768.).contains(&height) {
        return None;
    }
    let bounds = Bounds::new(
        point(px(number("x")?), px(number("y")?)),
        size(px(width), px(height)),
    );
    let bounds = match value["state"].as_str()? {
        "windowed" => WindowBounds::Windowed(bounds),
        "maximized" => WindowBounds::Maximized(bounds),
        "fullscreen" => WindowBounds::Fullscreen(bounds),
        _ => return None,
    };
    Some(Saved {
        bounds,
        display: value["display"].as_str().map(str::to_owned),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_state_round_trips_and_nonsense_is_refused() {
        let saved = Saved {
            bounds: WindowBounds::Maximized(Bounds::new(
                point(px(2600.), px(40.)),
                size(px(1400.), px(900.)),
            )),
            display: Some("b2f0c4a4-0000-0000-0000-000000000001".to_owned()),
        };
        assert_eq!(parse(&value(&saved)), Some(saved));
        assert_eq!(
            parse(&json!({"state": "windowed", "x": 0, "y": 0, "width": 0, "height": 10})),
            None
        );
        assert_eq!(
            parse(&json!({"state": "tiled", "x": 0, "y": 0, "width": 10, "height": 10})),
            None
        );
        assert_eq!(parse(&json!({"x": 0})), None);
    }
}
