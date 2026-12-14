//! Shares a screen (or with `window`, a window) for a few seconds through the real capture and encoder, and reports
//! what came out. The desktop's picker opens first. No network: `cargo run -p dc-media --example screen_share_probe`.

use dc_media::screen::{self, Resolution, Settings, SourceId};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

fn main() {
    let window = std::env::args().any(|arg| arg == "window");
    let sources = screen::sources().expect("sources");
    let mut source = sources
        .iter()
        .find(|source| matches!(source.id, SourceId::Window(_)) == window)
        .expect("a card of that kind")
        .clone();
    if screen::DESKTOP_PICKS {
        // As the picker does: the desktop chooses first, then a preview, then the share reads the same choice.
        source.id =
            screen::pick(window, &std::sync::atomic::AtomicBool::new(false)).expect("picked");
        let preview = screen::thumbnail(&source.id, 447, 251).expect("preview");
        println!("preview {}x{}", preview.width, preview.height);
    }
    println!(
        "source: {} ({}x{})",
        source.name, source.width, source.height
    );
    let settings = Settings::new(&source, Resolution::P720, 30, true, false).expect("settings");
    let (bytes, keyframes) = (Arc::new(AtomicU64::new(0)), Arc::new(AtomicU64::new(0)));
    let (b, k) = (bytes.clone(), keyframes.clone());
    let worker = screen::Worker::start(
        settings,
        move |frame| {
            b.fetch_add(frame.data.len() as u64, Ordering::Relaxed);
            k.fetch_add(u64::from(frame.keyframe), Ordering::Relaxed);
        },
        |_| {},
    )
    .expect("share started");
    for _ in 0..6 {
        std::thread::sleep(Duration::from_secs(1));
        let preview = worker.take_preview();
        println!(
            "captured {} encoded {} ({} KiB, {} keyframes) backend {:?} preview {:?} error {:?}",
            worker.captured(),
            worker.encoded(),
            bytes.load(Ordering::Relaxed) / 1024,
            keyframes.load(Ordering::Relaxed),
            worker.backend(),
            preview.map(|p| (p.width, p.height)),
            worker.error()
        );
    }
}
