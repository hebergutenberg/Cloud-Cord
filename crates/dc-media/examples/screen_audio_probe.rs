//! Captures screen share audio for five seconds, every application but this one, or with a pid only that process
//! tree, and reports the level. No network: `cargo run -p dc-media --example screen_audio_probe [pid]`.

use dc_media::screen::AudioCapture;
use std::sync::{Arc, Mutex};
use std::time::Duration;

fn main() {
    let pid = std::env::args()
        .nth(1)
        .and_then(|arg| arg.parse::<u32>().ok());
    let seen = Arc::new(Mutex::new((0usize, 0f32)));
    let sink = seen.clone();
    let on_chunk = move |chunk: dc_media::screen::AudioChunk| {
        let mut seen = sink.lock().unwrap();
        seen.0 += 1;
        seen.1 = chunk
            .samples
            .iter()
            .fold(seen.1, |peak, v| peak.max(v.abs()));
    };
    let capture = match pid {
        Some(pid) => AudioCapture::start_process(pid, on_chunk),
        None => AudioCapture::start(on_chunk),
    }
    .expect("audio capture");
    for _ in 0..5 {
        std::thread::sleep(Duration::from_secs(1));
        let (chunks, peak) = *seen.lock().unwrap();
        println!(
            "chunks {chunks} peak {peak:.3} finished {}",
            capture.finished()
        );
    }
}
