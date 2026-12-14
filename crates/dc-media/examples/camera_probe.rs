//! Lists the cameras and films the first for three seconds through the real capture and encoder, reporting what came
//! out. No network: `cargo run -p dc-media --example camera_probe`.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

fn main() {
    let devices = dc_media::camera::devices().expect("devices");
    for device in &devices {
        println!("{} ({})", device.name, device.id);
    }
    let (frames, encoded) = (Arc::new(AtomicU64::new(0)), Arc::new(AtomicU64::new(0)));
    let (f, e) = (frames.clone(), encoded.clone());
    let camera =
        dc_media::camera::Camera::start(devices.first().map(|d| d.id.as_str()), move |frame| {
            f.fetch_add(1, Ordering::Relaxed);
            if frame.encoded.is_some() {
                e.fetch_add(1, Ordering::Relaxed);
            }
        })
        .expect("camera started");
    std::thread::sleep(Duration::from_secs(3));
    println!(
        "frames {} encoded {} backend {:?} error {:?}",
        frames.load(Ordering::Relaxed),
        encoded.load(Ordering::Relaxed),
        camera.backend(),
        camera.error()
    );
}
