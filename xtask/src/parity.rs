//! `cargo xtask parity [--screen X] [--variant V]`: renders gravecord on the hidden desktop and diffs it against a golden.
//!
//! The run is answered by a local replay of a recorded session (`replay.rs`), inert and without settings writes, so
//! the content cannot drift and nothing reaches Discord. `--live` uses the stored test login instead, and stops with an
//! error when the app does not reach a signed-in main view (a login screen is never compared).
//!
//! The route to a variant is its `shot @<screen>/<variant>` line in `tests/drift/screens.txt`, or `--script`. Frames
//! and their layout dumps go to `design/parity/runs/<worktree>/`, so runs from different worktrees never overwrite
//! each other. Pixel diff and the layout-tree diff are measured; no thresholds are calibrated yet, so no screen is
//! reported as passing.

use crate::{headless, layout, parity_map};
use anyhow::{Context, Result, bail};
use image::{Rgba, RgbaImage};
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread::sleep;
use std::time::{Duration, Instant};

/// A channel differing by this much counts as different. Below it is antialiasing noise.
pub(crate) const CHANNEL_TOLERANCE: u8 = 24;
const RENDER_TIMEOUT: Duration = Duration::from_secs(240);
const MANIFEST: &str = "tests/drift/screens.txt";
/// Steps put before every script: they wait for READY and record whether the login held, so a run that never reached
/// the main view is told apart from one that did.
pub(crate) const SESSION_CHECK: &str = "ready 30000; signed-in";

#[derive(Clone, Copy)]
struct Region {
    name: &'static str,
    x: u32,
    y: u32,
    width: u32,
    height: u32,
}

const REGIONS: [Region; 7] = [
    Region {
        name: "titlebar",
        x: 0,
        y: 0,
        width: 1280,
        height: 32,
    },
    Region {
        name: "rail",
        x: 0,
        y: 32,
        width: 72,
        height: 620,
    },
    Region {
        name: "sidebar",
        x: 72,
        y: 32,
        width: 303,
        height: 620,
    },
    Region {
        name: "user panel",
        x: 0,
        y: 652,
        width: 375,
        height: 68,
    },
    Region {
        name: "header",
        x: 375,
        y: 32,
        width: 905,
        height: 50,
    },
    Region {
        name: "messages",
        x: 375,
        y: 82,
        width: 905,
        height: 570,
    },
    Region {
        name: "composer",
        x: 375,
        y: 652,
        width: 905,
        height: 68,
    },
];

pub(crate) fn differs(a: &Rgba<u8>, b: &Rgba<u8>) -> bool {
    (0..3).any(|channel| a[channel].abs_diff(b[channel]) > CHANNEL_TOLERANCE)
}

fn mismatch(a: &RgbaImage, b: &RgbaImage, region: &Region) -> (u64, u64) {
    let (mut different, mut total) = (0, 0);
    for y in region.y..region.y + region.height {
        for x in region.x..region.x + region.width {
            total += 1;
            if differs(a.get_pixel(x, y), b.get_pixel(x, y)) {
                different += 1;
            }
        }
    }
    (different, total)
}

/// Red where the frames differ, the golden dimmed elsewhere.
fn diff_image(ours: &RgbaImage, golden: &RgbaImage) -> RgbaImage {
    RgbaImage::from_fn(ours.width(), ours.height(), |x, y| {
        let (a, b) = (ours.get_pixel(x, y), golden.get_pixel(x, y));
        if differs(a, b) {
            Rgba([255, 40, 40, 255])
        } else {
            Rgba([b[0] / 3, b[1] / 3, b[2] / 3, 255])
        }
    })
}

/// The name of a run's own copy of the app.
fn is_run_copy(name: &str) -> bool {
    name.starts_with("gravecord-run-") && name.ends_with(".exe")
}

/// Each run starts its own copy of the built app, beside it. A running app holds its file, so an app that is still
/// running, or stuck, would otherwise stop the next build from replacing `gravecord.exe` for every other run. Copies
/// of finished runs are removed here; one that is still running cannot be, and is left for a later run.
pub(crate) fn run_copy(built: &Path) -> Result<PathBuf> {
    let dir = built.parent().context("the built app has no folder")?;
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            if is_run_copy(&entry.file_name().to_string_lossy()) {
                let _ = fs::remove_file(entry.path());
            }
        }
    }
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_millis();
    let copy = dir.join(format!("gravecord-run-{}-{stamp}.exe", std::process::id()));
    // Another build may be writing the file at this moment: try again shortly.
    let mut tries = 0;
    loop {
        match fs::copy(built, &copy) {
            Ok(_) => return Ok(copy),
            Err(error) if tries < 10 => {
                tries += 1;
                let _ = error;
                sleep(Duration::from_millis(500));
            }
            Err(error) => {
                return Err(error).with_context(|| format!("copying {}", built.display()));
            }
        }
    }
}

/// Where Cargo puts its output: `CARGO_TARGET_DIR` when set (a second build directory lets two runs build at the
/// same time), else `target` in the repository.
pub(crate) fn target_dir(repo: &Path) -> PathBuf {
    match std::env::var_os("CARGO_TARGET_DIR") {
        Some(dir) if !dir.is_empty() => {
            let dir = PathBuf::from(dir);
            if dir.is_absolute() {
                dir
            } else {
                repo.join(dir)
            }
        }
        _ => repo.join("target"),
    }
}

/// The folder a worktree's parity outputs go to: one per checkout, named after it.
pub(crate) fn runs_dir(repo: &Path) -> PathBuf {
    let name = repo.file_name().map_or_else(
        || "repo".to_owned(),
        |name| name.to_string_lossy().into_owned(),
    );
    repo.join("design").join("parity").join("runs").join(name)
}

/// How the app gets its session.
enum Route {
    /// A local replay of a recording: deterministic, no login.
    Replay(PathBuf),
    /// The stored test login, from this file.
    Live(PathBuf),
}

/// The recording a replayed run uses when none is named: `GRAVECORD_PARITY_REPLAY`, `GRAVECORD_DRIFT_REPLAY`, else
/// `%USERPROFILE%\gravecord-replay\live-1118` when it exists.
fn default_replay() -> Option<PathBuf> {
    for key in ["GRAVECORD_PARITY_REPLAY", "GRAVECORD_DRIFT_REPLAY"] {
        if let Some(dir) = std::env::var_os(key).filter(|dir| !dir.is_empty()) {
            return Some(PathBuf::from(dir));
        }
    }
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))?;
    let dir = PathBuf::from(home)
        .join("gravecord-replay")
        .join("live-1118");
    dir.exists().then_some(dir)
}

/// The test login file of a live run: in this checkout, else in the main checkout of a worktree (git's common
/// directory's parent). Only the path is handled here; the app reads the file.
fn secrets_file(repo: &Path) -> Option<PathBuf> {
    let here = repo.join("secrets.toml");
    if here.exists() {
        return Some(here);
    }
    let out = Command::new("git")
        .args(["rev-parse", "--path-format=absolute", "--git-common-dir"])
        .current_dir(repo)
        .output()
        .ok()?;
    let common = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
    let main = common.parent()?.join("secrets.toml");
    main.exists().then_some(main)
}

/// The steps of the manifest line that captures `screen/variant`, up to and including its shot, with the shot
/// pointed at `frame`. `None` when no line names it.
fn manifest_route(manifest: &str, screen: &str, variant: &str, frame: &Path) -> Option<String> {
    let target = format!("shot @{screen}/{variant}");
    for line in manifest.lines().map(str::trim) {
        if line.starts_with('#') {
            continue;
        }
        let Some((_, script)) = line.split_once('|') else {
            continue;
        };
        let steps: Vec<&str> = script.split(';').map(str::trim).collect();
        let Some(at) = steps.iter().position(|step| *step == target) else {
            continue;
        };
        let mut route: Vec<String> = steps[..at]
            .iter()
            .filter(|step| !step.is_empty() && !step.starts_with("shot "))
            .map(|step| (*step).to_owned())
            .collect();
        route.push(format!("shot {}", frame.display()));
        return Some(route.join("; "));
    }
    None
}

/// What the harness log says about the session: `Ok` when the main view was reached with a live READY and the login
/// held, otherwise why not.
pub(crate) fn session_state(log: Option<&str>) -> std::result::Result<(), String> {
    let Some(log) = log else {
        return Err("the harness never ran: the app did not reach its main view (a login screen, or a failed start)".to_owned());
    };
    if log.contains("signed-in: no") {
        return Err("the login was refused (401 or gateway 4004)".to_owned());
    }
    if !log.contains("ready: live") {
        return Err("READY never arrived".to_owned());
    }
    Ok(())
}

fn build(repo: &Path) -> Result<()> {
    let status = Command::new("cargo")
        .args([
            "build",
            "-p",
            "gravecord",
            "--features",
            "capture",
            "--quiet",
        ])
        .current_dir(repo)
        .status()?;
    if !status.success() {
        bail!("gravecord did not build");
    }
    Ok(())
}

/// Runs the app once on the hidden desktop and waits for it to exit (or the time limit).
fn render(repo: &Path, route: &Route, out: &Path, final_png: &Path, script: &str) -> Result<()> {
    for path in [out, final_png] {
        let _ = fs::remove_file(path);
        let _ = fs::remove_file(path.with_extension("log"));
        let _ = fs::remove_file(path.with_extension("layout.json"));
        let _ = fs::remove_file(path.with_extension("scene.json"));
    }
    let built = target_dir(repo).join("debug").join("gravecord.exe");
    if !built.exists() {
        bail!(
            "{} is missing: build it with `cargo build -p gravecord --features capture`",
            built.display()
        );
    }
    let exe = run_copy(&built)?;
    let cache = out.with_extension("cache");
    let _ = fs::remove_dir_all(&cache);
    fs::create_dir_all(&cache)?;
    // The child inherits this process's environment (`headless::spawn` passes none of its own).
    // SAFETY: xtask is single-threaded here; the replay server's threads never read the environment.
    unsafe {
        std::env::set_var("GRAVECORD_INERT", "1");
        std::env::set_var("GRAVECORD_NO_SETTINGS_WRITE", "1");
        std::env::set_var("GRAVECORD_CACHE_DIR", &cache);
        std::env::remove_var("GRAVECORD_CACHE");
        std::env::remove_var("GRAVECORD_STORED_LOGIN");
    }
    match route {
        Route::Replay(dir) => {
            let server = crate::replay::start(
                dir,
                0,
                crate::replay::Options {
                    ready_delay_ms: None,
                    no_latency: false,
                    log: Some(out.with_extension("replay.log")),
                },
            )?;
            // SAFETY: as above.
            unsafe {
                std::env::set_var("GRAVECORD_REPLAY", &server.url);
                std::env::set_var(
                    "GRAVECORD_REPLAY_ACCOUNT",
                    server.account.as_deref().unwrap_or("0"),
                );
                std::env::remove_var("GRAVECORD_SECRETS");
            }
        }
        Route::Live(secrets) => {
            // SAFETY: as above.
            unsafe {
                std::env::remove_var("GRAVECORD_REPLAY");
                std::env::remove_var("GRAVECORD_REPLAY_ACCOUNT");
                std::env::set_var("GRAVECORD_SECRETS", secrets);
            }
        }
    }
    let args = vec![
        "--capture".to_owned(),
        final_png.display().to_string(),
        // `GRAVECORD_SETTLE_MS` sets the wait after the script: the call view hides its controls two seconds after
        // the pointer stops, so its frames with the controls showing are taken sooner.
        std::env::var("GRAVECORD_SETTLE_MS").unwrap_or_else(|_| "2000".to_owned()),
        "--script".to_owned(),
        script.to_owned(),
    ];
    let pid = headless::spawn(&exe, &args, repo)?;
    // `GRAVECORD_RENDER_SECONDS`: a script that waits on a live call needs longer than the default.
    let limit = std::env::var("GRAVECORD_RENDER_SECONDS")
        .ok()
        .and_then(|text| text.parse().ok())
        .map_or(RENDER_TIMEOUT, Duration::from_secs);
    let started = Instant::now();
    while crate::plugins_off::running(pid) {
        if started.elapsed() > limit {
            let _ = Command::new("taskkill")
                .args(["/PID", &pid.to_string(), "/F"])
                .output();
            let _ = fs::remove_file(&exe);
            bail!("the app did not finish within {limit:?}");
        }
        sleep(Duration::from_millis(300));
    }
    let _ = fs::remove_file(&exe);
    let _ = fs::remove_dir_all(&cache);
    Ok(())
}

pub fn run(repo: &Path, args: &[&str]) -> Result<()> {
    let mut screen = "channel";
    let mut variant = "text-darker-cozy";
    let mut script = None;
    let mut replay = None;
    let mut live = false;
    let mut no_build = false;
    let mut out_dir = None;
    let mut rest = args.iter();
    while let Some(flag) = rest.next() {
        let mut value = || rest.next().copied().context("flag without a value");
        match *flag {
            "--screen" => screen = value()?,
            "--variant" => variant = value()?,
            "--script" => script = Some(value()?),
            "--replay" => replay = Some(PathBuf::from(value()?)),
            "--out" => out_dir = Some(PathBuf::from(value()?)),
            "--live" => live = true,
            "--no-build" => no_build = true,
            other => bail!(
                "usage: cargo xtask parity [--screen X] [--variant V] [--script S] [--replay DIR | --live] [--out DIR] [--no-build], got {other}"
            ),
        }
    }
    let design = repo.join("design");
    let golden_path = design
        .join("golden")
        .join("windows")
        .join(screen)
        .join(format!("{variant}@1.png"));
    if !golden_path.exists() {
        bail!(
            "no golden for {screen}/{variant}: {} is missing",
            golden_path.display()
        );
    }
    let dom = design
        .join("dom")
        .join(screen)
        .join(format!("{variant}.json"));
    let map = map_for(&repo.join("tests").join("parity"), screen, variant);

    let route = if live {
        Route::Live(secrets_file(repo).context(
            "--live needs the test login file (secrets.toml) in this checkout or in the main checkout",
        )?)
    } else {
        Route::Replay(replay.or_else(default_replay).context(
            "no recording to replay: pass --replay <folder> (made by `cargo xtask perf --record`), set GRAVECORD_PARITY_REPLAY, or pass --live",
        )?)
    };

    let dir = out_dir.unwrap_or_else(|| runs_dir(repo));
    fs::create_dir_all(&dir)?;
    let stem = format!("{screen}-{variant}-latest");
    let frame = dir.join(format!("{stem}.png"));
    let final_png = dir.join(format!("{stem}.final.png"));
    let steps = match script {
        Some(script) => format!("{script}; shot {}", frame.display()),
        None => {
            let manifest = fs::read_to_string(repo.join(MANIFEST))
                .with_context(|| format!("reading {MANIFEST}"))?;
            manifest_route(&manifest, screen, variant, &frame).with_context(|| {
                format!("no route to {screen}/{variant}: pass --script, or add a line with `shot @{screen}/{variant}` to {MANIFEST}")
            })?
        }
    };
    let script = format!("{SESSION_CHECK}; {steps}");

    if parity_map::refresh_if_missing(repo)? {
        println!("design/parity-map.json was missing: regenerated");
    }
    if !no_build {
        build(repo)?;
    }
    render(repo, &route, &frame, &final_png, &script)?;

    let log = fs::read_to_string(final_png.with_extension("log")).ok();
    if let Err(reason) = session_state(log.as_deref()) {
        bail!(
            "no signed-in session ({}): {reason}. Nothing was compared; the frame is {}",
            match route {
                Route::Replay(_) => "replay",
                Route::Live(_) => "live",
            },
            final_png.display()
        );
    }
    if !frame.exists() {
        bail!(
            "the script finished without writing {}: see {}",
            frame.display(),
            final_png.with_extension("log").display()
        );
    }
    if let Route::Replay(_) = route {
        let misses = fs::read_to_string(frame.with_extension("replay.log"))
            .map(|text| text.lines().filter(|line| line.contains("miss ")).count())
            .unwrap_or(0);
        println!("replay misses: {misses} (requests the recording has no answer for)");
    }

    let golden = image::open(&golden_path)
        .with_context(|| format!("reading {}", golden_path.display()))?
        .to_rgba8();
    let ours = image::open(&frame).context("reading the frame")?.to_rgba8();
    if golden.dimensions() != ours.dimensions() {
        bail!(
            "frame is {:?}, golden is {:?}",
            ours.dimensions(),
            golden.dimensions()
        );
    }
    let mut summary = String::new();
    let regions: Vec<Region> = if ours.dimensions() == (1280, 720) {
        REGIONS.to_vec()
    } else {
        vec![Region {
            name: "window",
            x: 0,
            y: 0,
            width: ours.width(),
            height: ours.height(),
        }]
    };
    let (mut different, mut total) = (0, 0);
    for region in &regions {
        let (d, t) = mismatch(&ours, &golden, region);
        different += d;
        total += t;
        let _ = writeln!(
            summary,
            "{:<11} {:>6.2}%",
            region.name,
            100.0 * d as f64 / t as f64
        );
    }
    let _ = writeln!(
        summary,
        "{:<11} {:>6.2}%  ({screen}/{variant}, channel tolerance {CHANNEL_TOLERANCE}; no calibrated threshold)",
        "total",
        100.0 * different as f64 / total as f64
    );
    diff_image(&ours, &golden).save(dir.join(format!("{screen}-{variant}-diff.png")))?;

    let mut checked_layout = true;
    if !dom.exists() {
        checked_layout = false;
        let _ = writeln!(
            summary,
            "layout tree: not checked, no DOM dump {}",
            dom.display()
        );
    } else if !map.exists() {
        checked_layout = false;
        let _ = writeln!(
            summary,
            "layout tree: not checked, no layout map for {screen} (tests/parity/{screen}.json or a {screen}-<variant prefix>.json)"
        );
    } else {
        let (checked, mismatches) =
            layout::compare(&dom, &map, &frame.with_extension("layout.json"))?;
        let _ = writeln!(
            summary,
            "layout tree: {checked} elements, {} differ ({})",
            mismatches.len(),
            map.file_name().unwrap_or_default().to_string_lossy()
        );
        for mismatch in &mismatches {
            let _ = writeln!(
                summary,
                "  {:<18} ours {:?} official {:?}",
                mismatch.id, mismatch.ours, mismatch.official
            );
        }
    }
    print!("{summary}");
    println!("frame {}", frame.display());
    fs::write(dir.join(format!("{stem}.result.txt")), &summary)?;
    if !checked_layout {
        bail!("{screen}/{variant}: layout tree not checked");
    }
    Ok(())
}

/// The most specific layout map for a variant: `friends-tab-add.json` for `tab-add-friend-darker-cozy` when it
/// exists, else `friends-tab.json`, else `friends.json`. Longer prefixes of the variant's segments win.
pub(crate) fn map_for(maps: &Path, screen: &str, variant: &str) -> PathBuf {
    let segments: Vec<&str> = variant.split('-').collect();
    (1..=segments.len())
        .rev()
        .map(|count| maps.join(format!("{screen}-{}.json", segments[..count].join("-"))))
        .find(|path| path.exists())
        .unwrap_or_else(|| maps.join(format!("{screen}.json")))
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_a_runs_own_copy_is_swept() {
        assert!(super::is_run_copy("gravecord-run-1234-1700000000000.exe"));
        assert!(!super::is_run_copy("gravecord.exe"));
        assert!(!super::is_run_copy("gravecord-run-1234.pdb"));
        assert!(!super::is_run_copy("xtask.exe"));
    }

    use super::*;

    #[test]
    fn longest_variant_prefix_picks_the_map() {
        let dir = std::env::temp_dir().join("gravecord-parity-maps");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("friends-tab.json"), "{}").unwrap();
        fs::write(dir.join("friends-tab-add.json"), "{}").unwrap();
        assert_eq!(
            map_for(&dir, "friends", "tab-add-friend-darker-cozy"),
            dir.join("friends-tab-add.json")
        );
        assert_eq!(
            map_for(&dir, "friends", "tab-all-darker-cozy"),
            dir.join("friends-tab.json")
        );
        assert_eq!(
            map_for(&dir, "friends", "online-darker-cozy"),
            dir.join("friends.json")
        );
    }

    #[test]
    fn identical_images_have_no_mismatch() {
        let image = RgbaImage::from_pixel(1280, 720, Rgba([10, 20, 30, 255]));
        assert_eq!(mismatch(&image, &image, &REGIONS[0]).0, 0);
    }

    #[test]
    fn counts_only_changes_above_the_tolerance() {
        let a = RgbaImage::from_pixel(1280, 720, Rgba([100, 100, 100, 255]));
        let mut b = a.clone();
        b.put_pixel(0, 0, Rgba([100 + CHANNEL_TOLERANCE, 100, 100, 255]));
        b.put_pixel(1, 0, Rgba([100 + CHANNEL_TOLERANCE + 1, 100, 100, 255]));
        assert_eq!(mismatch(&a, &b, &REGIONS[0]), (1, 1280 * 32));
    }

    #[test]
    fn regions_tile_the_window() {
        let area: u32 = REGIONS
            .iter()
            .map(|region| region.width * region.height)
            .sum();
        assert_eq!(area, 1280 * 720);
    }

    #[test]
    fn the_manifest_route_stops_at_the_variants_shot() {
        let manifest = "# comment\n\
            a | wait 100; shot @home/x; click 1 2; shot @channel/text-940x600; go home\n\
            b | wait 5; shot @channel/text-darker-cozy\n";
        let frame = Path::new("out.png");
        assert_eq!(
            manifest_route(manifest, "channel", "text-940x600", frame).unwrap(),
            "wait 100; click 1 2; shot out.png"
        );
        assert_eq!(
            manifest_route(manifest, "channel", "text-darker-cozy", frame).unwrap(),
            "wait 5; shot out.png"
        );
        assert!(manifest_route(manifest, "channel", "text", frame).is_none());
    }

    #[test]
    fn a_run_without_the_main_view_is_never_compared() {
        assert!(session_state(None).is_err());
        assert!(session_state(Some("ready: timed out after 30000 ms\nsigned-in: yes\n")).is_err());
        assert!(session_state(Some("ready: live after 10 ms\nsigned-in: no\n")).is_err());
        assert!(session_state(Some("ready: live after 10 ms\nsigned-in: yes\n")).is_ok());
    }

    #[test]
    fn each_worktree_writes_its_own_folder() {
        assert_ne!(
            runs_dir(Path::new("C:/p/wt-a")),
            runs_dir(Path::new("C:/p/wt-b"))
        );
        assert!(runs_dir(Path::new("C:/p/wt-a")).ends_with("design/parity/runs/wt-a"));
    }
}
