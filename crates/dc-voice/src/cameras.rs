//! The camera list, kept. Listing cameras starts Media Foundation and walks the DirectShow registrations, tens of
//! milliseconds that the views asking for it every frame (the call tiles, the camera select, the camera menu) cannot
//! spend. The first read lists them; after that a read returns the kept list at once and, when it is older than
//! [`POLL`], lists again on a thread of its own, so a camera plugged in, or one whose driver came up late, shows up on
//! the next read after that. A listing that fails keeps the list it had.

use dc_media::camera::CameraDevice;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// How old the kept list may get before a read lists the cameras again.
pub const POLL: Duration = Duration::from_secs(2);

type Lister = dyn Fn() -> Option<Vec<CameraDevice>> + Send + Sync;

#[derive(Default)]
struct Slot {
    devices: Vec<CameraDevice>,
    /// When the last listing finished; `None` before the first.
    listed: Option<Instant>,
    /// A listing is running on its thread.
    listing: bool,
}

pub(crate) struct Cache {
    slot: Mutex<Slot>,
    list: Box<Lister>,
}

impl Cache {
    pub(crate) fn new(
        list: impl Fn() -> Option<Vec<CameraDevice>> + Send + Sync + 'static,
    ) -> Self {
        Self {
            slot: Mutex::new(Slot::default()),
            list: Box::new(list),
        }
    }

    fn slot(&self) -> std::sync::MutexGuard<'_, Slot> {
        self.slot.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Lists the cameras now and keeps the list (kept as it was when the listing fails).
    pub(crate) fn refresh(&self, now: Instant) -> Vec<CameraDevice> {
        let listed = (self.list)();
        let mut slot = self.slot();
        if let Some(devices) = listed {
            slot.devices = devices;
        }
        slot.listed = Some(now);
        slot.devices.clone()
    }

    /// The kept list; the first read lists now, and a read of a list older than [`POLL`] has `spawn` list again.
    pub(crate) fn get(
        self: &Arc<Self>,
        now: Instant,
        spawn: impl FnOnce(Box<dyn FnOnce() + Send>),
    ) -> Vec<CameraDevice> {
        let mut slot = self.slot();
        let Some(listed) = slot.listed else {
            drop(slot);
            return self.refresh(now);
        };
        if !slot.listing && now.saturating_duration_since(listed) >= POLL {
            slot.listing = true;
            let cache = Arc::clone(self);
            spawn(Box::new(move || {
                cache.refresh(Instant::now());
                cache.slot().listing = false;
            }));
        }
        slot.devices.clone()
    }
}

fn shared() -> &'static Arc<Cache> {
    static CACHE: std::sync::OnceLock<Arc<Cache>> = std::sync::OnceLock::new();
    CACHE.get_or_init(|| Arc::new(Cache::new(|| dc_media::camera::devices().ok())))
}

/// The cameras this machine offers, for [`crate::Controls::set_camera`]: the kept list (see the module). Enumeration
/// opens no device.
pub fn camera_devices() -> Vec<CameraDevice> {
    shared().get(Instant::now(), |listing| {
        let _ = std::thread::Builder::new()
            .name("dc-voice-cameras".into())
            .spawn(listing);
    })
}

/// Lists the cameras now (the camera select was opened) and keeps the list.
pub fn camera_devices_now() -> Vec<CameraDevice> {
    shared().refresh(Instant::now())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn camera(name: &str) -> CameraDevice {
        CameraDevice {
            id: format!("mf:{name}"),
            name: name.to_owned(),
        }
    }

    /// A lister that answers from a script and counts its calls.
    fn scripted(answers: Vec<Option<Vec<CameraDevice>>>) -> (Arc<Cache>, Arc<AtomicUsize>) {
        let calls = Arc::new(AtomicUsize::new(0));
        let counted = calls.clone();
        let answers = Mutex::new(answers.into_iter());
        let cache = Arc::new(Cache::new(move || {
            counted.fetch_add(1, Ordering::SeqCst);
            answers.lock().unwrap().next().flatten()
        }));
        (cache, calls)
    }

    #[test]
    fn reads_inside_the_poll_use_the_kept_list_and_a_late_one_lists_again_in_the_background() {
        let (cache, calls) = scripted(vec![
            Some(vec![camera("C920")]),
            Some(vec![camera("C920"), camera("OBS")]),
        ]);
        let start = Instant::now();
        let mut spawned: Vec<Box<dyn FnOnce() + Send>> = Vec::new();
        // The first read lists at once.
        assert_eq!(cache.get(start, |_| panic!("no thread")), [camera("C920")]);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        // Inside the poll: no listing at all.
        let soon = start + POLL / 2;
        assert_eq!(cache.get(soon, |_| panic!("no thread")), [camera("C920")]);
        // Past it: the kept list now, a listing handed to a thread, and only one while it runs.
        let late = start + POLL;
        assert_eq!(cache.get(late, |job| spawned.push(job)), [camera("C920")]);
        assert_eq!(cache.get(late, |job| spawned.push(job)), [camera("C920")]);
        assert_eq!(spawned.len(), 1);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        (spawned.pop().unwrap())();
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        // The camera that appeared is in the next read.
        let names: Vec<_> = cache
            .get(Instant::now(), |_| panic!("fresh list"))
            .into_iter()
            .map(|d| d.name)
            .collect();
        assert_eq!(names, ["C920", "OBS"]);
    }

    #[test]
    fn a_failed_listing_keeps_the_cameras_already_known() {
        let (cache, _) = scripted(vec![Some(vec![camera("C920")]), None, Some(vec![])]);
        let start = Instant::now();
        assert_eq!(cache.get(start, |_| {}), [camera("C920")]);
        assert_eq!(cache.refresh(start), [camera("C920")]);
        // A listing that worked and found none is believed.
        assert!(cache.refresh(start).is_empty());
    }

    #[test]
    fn a_first_listing_that_fails_is_empty_and_is_tried_again_after_the_poll() {
        let (cache, calls) = scripted(vec![None, Some(vec![camera("C920")])]);
        let start = Instant::now();
        assert!(
            cache
                .get(start, |_| panic!("first read lists inline"))
                .is_empty()
        );
        let mut job = None;
        assert!(cache.get(start + POLL, |j| job = Some(j)).is_empty());
        (job.unwrap())();
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert_eq!(cache.get(start + POLL, |_| {}), [camera("C920")]);
    }
}
