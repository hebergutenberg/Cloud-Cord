//! Lists what the Go Live picker would show, and the applications whose sound can be chosen:
//! `cargo run -p dc-media --example screen_sources`.

fn main() {
    for source in dc_media::screen::sources().expect("sources") {
        println!(
            "{:?} {:?} {}x{} icon {:?}",
            source.id,
            source.name,
            source.width,
            source.height,
            source.icon.map(|icon| (icon.width, icon.height))
        );
    }
    for application in dc_media::screen::audio_applications() {
        println!(
            "sound: {:?} ({}) icon {:?}",
            application.name,
            application.binary,
            application.icon.map(|icon| (icon.width, icon.height))
        );
    }
}
