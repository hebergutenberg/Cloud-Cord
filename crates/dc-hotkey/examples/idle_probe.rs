//! Prints how long ago the session saw input, every `n` seconds: `cargo run -p dc-hotkey --example idle_probe [n]`.
fn main() {
    let every: u64 = std::env::args()
        .nth(1)
        .and_then(|n| n.parse().ok())
        .unwrap_or(5);
    loop {
        println!("idle {:?} ms", dc_hotkey::idle::system_idle_ms());
        std::thread::sleep(std::time::Duration::from_secs(every));
    }
}
