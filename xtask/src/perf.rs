//! `cargo xtask perf [--release] [--runs N] [--laps N] [--scenario S] [--label L] [--no-build] [--no-wait] [--idle-secs N]`
//!
//! Runs the capture build on the hidden desktop through the harness and reads the numbers its `perf` and `frames`
//! steps print to the run's log (`app/src/perf.rs`). Every run is one process doing the same scripted steps: start,
//! idle, typing, scrolling, then laps of the main destinations. The budgets are the project plan section 8.5.
//!
//! Scenarios: `all` (default), `start`, `idle`, `typing`, `scroll`, `soak`, `states` (idle shown, minimised and in a
//! simulated call, first openings, switches, twenty channel visits), `idle10` (ten minutes of idle) and `pickers` (the
//! memory before the emoji and sticker pickers open, right after they close, and 45 and 90 s later) and `lean` (idle
//! focused, unfocused, under off-screen gateway events and minimised, with threads and memory by holder). The report goes
//! to `design/perf/<label>.md`.
//!
//! `latency` runs two processes with the latency spans on (`GRAVECORD_LATENCY=1`, `app/src/latency.rs`) and a picture
//! cache of their own: `cold` starts with an empty one, `warm` with what `cold` left. Each opens DMs and server channels,
//! the clip editor on the clips of `--clips <folder>` (copied, so the originals are never written), and reports the
//! percentiles of the time to paint of pictures (by source and kind), openings, the clip editor's stages, frames and the
//! frames an asynchronous result waited for. `warm` also has the idle windows of the memory and CPU budgets.
//! The real server is only selected, scrolled and read: no write is sent from a harness run.
//!
//! `--replay <folder>` runs every scenario against a local replay of Discord (`replay.rs`) instead of the real servers:
//! no login, no token, the same server times every run. `--record <folder>` makes such a folder: one signed-in, inert
//! run of the `all` scenario (plus what `hitch` and `anim` open) that keeps what the servers answered, outside the
//! repository (it is personal data). `--ready-delay-ms N` and `--no-latency` change the replayed server times.

use crate::headless;
use anyhow::{Context, Result, bail};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread::sleep;
use std::time::{Duration, Instant};

/// The real server's chat channel; `channel click` refuses rules, Guide and voice channels.
const REAL_CHANNEL: &str = "1554855652386410528";
/// A collectibles profile effect that the harness shows over an open profile.
const EFFECT_SKU: &str = "1564419597501989044";

const BUDGET_IDLE_RSS_MB: f64 = 150.;
const TARGET_IDLE_RSS_MB: f64 = 100.;
const BUDGET_START_MS: f64 = 1500.;
const TARGET_START_MS: f64 = 1000.;
const BUDGET_INPUT_MS: f64 = 16.;
const BUDGET_FRAME_MS: f64 = 16.7;
const BUDGET_IDLE_CPU_PCT: f64 = 1.;
// Proposed budgets of the `latency` scenario (p90, milliseconds; at 60 Hz a frame is 16.7 ms): a picture already in
// memory paints within three frames, one read from disk within six, a downloaded one within half a second; an opening
// shows its route within three frames and its messages within half a second; the clip editor shows its first thumbnail
// within a second; at most one asynchronous result in twenty waits more than a frame for its paint.
const BUDGET_IMAGE_MEMORY_MS: f64 = 50.;
const BUDGET_IMAGE_DISK_MS: f64 = 100.;
const BUDGET_IMAGE_NETWORK_MS: f64 = 500.;
const BUDGET_NAV_VIEW_MS: f64 = 50.;
const BUDGET_NAV_MESSAGES_MS: f64 = 500.;
const BUDGET_CLIP_FIRST_THUMB_MS: f64 = 1000.;
const BUDGET_WAIT_LATE_PCT: f64 = 5.;
// A view redrawn from a background thread at a stream's 60 frames a second starts a frame for every result before the
// next one comes: no result waits longer than the stream's own frame period.
const BUDGET_PULSE_START_MAX_MS: f64 = 1000. / 60.;
/// A DM of the replay recording with pages of messages (and so avatars) to show.
const LATENCY_DM: &str = "1572673030151340243";

struct Options {
    release: bool,
    runs: usize,
    laps: usize,
    scenario: String,
    label: String,
    build: bool,
    wait: bool,
    idle_secs: u64,
    timeout: Duration,
    /// `--exe <path>`: measure this build instead of the one in `target` (a kept copy of a base build, say).
    exe: Option<PathBuf>,
    /// `--replay <folder>`: the recording the local server answers from.
    replay: Option<PathBuf>,
    /// `--record <folder>`: where one signed-in run keeps what the servers answered.
    record: Option<PathBuf>,
    ready_delay_ms: Option<u64>,
    no_latency: bool,
    /// `--clips <folder>`: the clips the `latency` scenario opens in the editor (copies of them).
    clips: Option<PathBuf>,
}

fn parse(args: &[&str]) -> Result<Options> {
    let mut options = Options {
        release: false,
        runs: 3,
        laps: 4,
        scenario: "all".to_owned(),
        label: "perf".to_owned(),
        build: true,
        wait: true,
        idle_secs: 30,
        timeout: Duration::from_secs(40 * 60),
        exe: None,
        replay: None,
        record: None,
        ready_delay_ms: None,
        no_latency: false,
        clips: None,
    };
    let mut rest = args.iter();
    while let Some(flag) = rest.next() {
        match *flag {
            "--release" => options.release = true,
            "--no-build" => options.build = false,
            "--no-wait" => options.wait = false,
            "--no-latency" => options.no_latency = true,
            "--runs" | "--laps" | "--scenario" | "--label" | "--idle-secs" | "--timeout-min"
            | "--exe" | "--replay" | "--record" | "--ready-delay-ms" | "--clips" => {
                let value = rest.next().copied().context("flag without a value")?;
                match *flag {
                    "--replay" => options.replay = Some(PathBuf::from(value)),
                    "--record" => options.record = Some(PathBuf::from(value)),
                    "--clips" => options.clips = Some(PathBuf::from(value)),
                    "--ready-delay-ms" => options.ready_delay_ms = Some(value.parse()?),
                    "--exe" => {
                        options.exe = Some(PathBuf::from(value));
                        options.build = false;
                    }
                    "--runs" => options.runs = value.parse()?,
                    "--laps" => options.laps = value.parse()?,
                    "--scenario" => options.scenario = value.to_owned(),
                    "--label" => options.label = value.to_owned(),
                    "--idle-secs" => options.idle_secs = value.parse()?,
                    _ => options.timeout = Duration::from_secs(value.parse::<u64>()? * 60),
                }
            }
            other => bail!(
                "usage: cargo xtask perf [--release] [--runs N] [--laps N] [--scenario all|start|idle|typing|scroll|soak|stickers|hitch|anim|states|idle10|pickers|lean|prof|latency [--clips FOLDER]] [--label L] [--no-build] [--no-wait] [--idle-secs N] [--timeout-min N] [--exe PATH] [--replay FOLDER [--ready-delay-ms N] [--no-latency]] [--record FOLDER], got {other}"
            ),
        }
    }
    if ![
        "all", "start", "idle", "typing", "scroll", "soak", "stickers", "hitch", "anim", "states",
        "idle10", "pickers", "lean", "prof", "probe", "latency",
    ]
    .contains(&options.scenario.as_str())
    {
        bail!("unknown scenario {}", options.scenario);
    }
    if options.scenario == "latency" && options.replay.is_none() {
        // Two starts per run, one with an empty picture cache: only a replay answers them without signing in again.
        bail!("the latency scenario takes --replay");
    }
    if options.record.is_some() {
        // A recording signs in once: one run of one script.
        if options.replay.is_some() || !["all", "start"].contains(&options.scenario.as_str()) {
            bail!("--record takes the all or start scenario, without --replay");
        }
        options.runs = 1;
    }
    Ok(options)
}

/// What a recording run does after its scenario, so the `hitch` and `anim` scenarios find their answers in the
/// recording too: older pages of the real channel scrolled into view, the GIF and the sticker pickers opened.
fn record_extras() -> String {
    format!(
        "; click 36 157; wait 1500; channel click {REAL_CHANNEL}; wait 3500; {} wait 1500; click 36 109; wait 1500; click 1202 683; wait 3500; key escape; wait 500; click 1162 683; wait 3500; key escape; wait 500; perf sample recorded",
        "scroll 800 400 400; wait 70; ".repeat(40)
    )
}

/// The steps of one lap through the main destinations, ending where it began, with the process's numbers after it.
fn lap(number: usize) -> String {
    let step = |name: &str| format!("perf sample lap{number}.{name}; ");
    let mut out = String::new();
    out.push_str(
        "click 36 109; wait 1500; go home; wait 1200; go dm-id 1568693333864480939; wait 1500; ",
    );
    out.push_str(&step("dm"));
    out.push_str(&format!(
        "click 36 157; wait 1500; channel click {REAL_CHANNEL}; wait 2500;          click 1000 55; wait 1000; scroll 800 400 -400; wait 400; scroll 1150 300 300; wait 600; click 1000 55; wait 400; "
    ));
    out.push_str(&step("real"));
    out.push_str("go shop; wait 2500; ");
    out.push_str(&step("shop"));
    out.push_str("go discover; wait 2500; ");
    out.push_str(&step("discover"));
    out.push_str("go quests; wait 2500; ");
    out.push_str(&step("quests"));
    out.push_str(
        "settings appearance; wait 800; settings voice-video; wait 800; settings accessibility; wait 800; click 1214 64; wait 500; ",
    );
    out.push_str(&step("settings"));
    out.push_str("click 36 109; wait 1000; click 1162 683; wait 1500; key escape; wait 500; ");
    out.push_str(&step("stickers"));
    out.push_str(&format!(
        "click 411 374; wait 800; profile-effect {EFFECT_SKU}; wait 2500; profile-effect off; key escape; wait 500; "
    ));
    out.push_str(&step("effect"));
    out.push_str(&format!(
        "click 36 109; wait 1000; perf sample lap{number}; perf caches lap{number}; "
    ));
    out
}

/// The composer's emoji button, the user panel's settings button and the header's member list button, in the 1280 x
/// 720 window of a harness run; two text channel rows of the recording's server (#chat and #welcome, both with a
/// recorded page).
const EMOJI_BUTTON: &str = "1203 683";
const SETTINGS_BUTTON: &str = "338 683";
const MEMBERS_BUTTON: &str = "1000 55";
const CHANNEL_ROW_A: &str = "150 514";
const CHANNEL_ROW_B: &str = "150 168";

/// The text channels of the recording's two servers that `channel click` opens (rules, Guide resources such as #faq and
/// voice left out), then the account's DMs: the destinations of the `states` scenario's channel visits.
const VISIT_CHANNELS: [(&str, &str); 10] = [
    ("36 157", REAL_CHANNEL),
    ("36 157", "1554856413585612810"),
    ("36 157", "1554931092534857748"),
    ("36 157", "1554961229863198870"),
    ("36 157", "1557407062093471835"),
    ("36 157", "1557409318884876360"),
    ("36 157", "1558585365303001108"),
    ("36 157", "1560671290241581279"),
    ("36 157", "1562202338624536596"),
    ("36 109", "1568692565136375900"),
];

/// Twenty channel visits: the servers' ten text channels, the four DMs, then the first six again. The recording holds a
/// page of messages for #chat, #welcome, the fixture's #general and three of the DMs; the others open empty.
fn channel_visits() -> String {
    const DMS: usize = 4;
    let servers = |steps: &mut String, visits: &[(&str, &str)]| {
        let mut rail = "";
        for (rail_click, channel) in visits {
            if rail != *rail_click {
                steps.push_str(&format!("click {rail_click}; wait 1200; "));
                rail = rail_click;
            }
            steps.push_str(&format!("channel click {channel}; wait 1500; "));
        }
    };
    let mut steps = String::new();
    servers(&mut steps, &VISIT_CHANNELS);
    steps.push_str("go home; wait 1000; ");
    for index in 0..DMS {
        steps.push_str(&format!("go dm {index}; wait 1500; "));
    }
    servers(
        &mut steps,
        &VISIT_CHANNELS[..20 - VISIT_CHANNELS.len() - DMS],
    );
    steps
}

/// The `states` scenario: idle CPU with the window shown and minimised (each window with the threads that used the
/// CPU), the first opening of the emoji picker, the settings and the member list, channel and
/// server switches, then the memory after twenty channel visits.
fn states_script(options: &Options) -> String {
    let ms = options.idle_secs * 1000;
    let window = |label: &str| {
        format!(
            "perf sample {label}0; perf threads begin; wait {ms}; perf sample {label}1; perf threads end; "
        )
    };
    let mut steps = String::from("perf start; perf sample start; wait 3000; perf timeline; ");
    steps.push_str("click 36 109; wait 2500; ");
    steps.push_str(&window("vis"));
    steps.push_str("window minimize; wait 2500; ");
    steps.push_str(&window("min"));
    steps.push_str("window restore; wait 2500; ");
    steps.push_str(&format!(
        "frames click {EMOJI_BUTTON} emoji_open; frames watch 1500 emoji_first; key escape; wait 800; \
         frames click {EMOJI_BUTTON} emoji_reopen; frames watch 1000 emoji_second; key escape; wait 800; \
         frames click {SETTINGS_BUTTON} settings_open; frames watch 1500 settings_first; key escape; wait 1000; \
         frames click {MEMBERS_BUTTON} members_open; frames watch 1500 members_first; frames click {MEMBERS_BUTTON} members_close; wait 800; \
         click 36 157; wait 1500; channel click {REAL_CHANNEL}; wait 2500; \
         frames alternate 10 {CHANNEL_ROW_A} {CHANNEL_ROW_B} channel_switch; \
         click 36 109; wait 1500; frames alternate 10 36 109 36 157 server_switch; click 36 109; wait 1500; "
    ));
    steps.push_str("perf sample ch0; perf caches ch0; ");
    steps.push_str(&channel_visits());
    steps.push_str("click 36 109; wait 3000; perf sample ch20; perf caches ch20; perf heap; ");
    steps.push_str("perf sample end; perf caches end; perf heap");
    steps
}

/// The `states` scenario's second process: idle in a simulated voice call (`callsim`, whose simulator lives until the
/// process ends, so it has a process of its own).
fn voice_script(options: &Options) -> String {
    let ms = options.idle_secs * 1000;
    format!(
        "perf start; perf sample start; wait 3000; click 36 109; wait 2500; perf sample pre0; perf threads begin;          wait {ms}; perf sample pre1; perf threads end; callsim start guild; wait 1000; callsim join; wait 5000;          perf sample voice0; perf threads begin; wait {ms}; perf sample voice1; perf threads end;          perf sample end; perf caches end; perf heap"
    )
}

/// The `states` scenario's third process: the fixture's offline video attachment (`embeds demo video-att`, a 4 s clip
/// at 3 frames a second) played where it is seen, then playing with the chat scrolled up past it. What a playing video
/// redraws while nothing of it is on screen is the `voff` window's renders.
fn video_script() -> String {
    "perf start; wait 3000; click 36 109; wait 2500; embeds demo video-att; wait 2000;      perf sample vpre0; wait 1500; perf sample vpre1; click 607 533; wait 300; perf sample von0; wait 1500;      perf sample von1; scroll 800 300 -400; scroll 800 300 -400; wait 200; perf sample voff0; wait 1600;      perf sample voff1; embeds video state; perf sample end"
        .to_owned()
}

/// The `idle10` scenario: the memory and CPU of ten minutes of idle after the start, the fixture's channel open.
fn idle10_script() -> String {
    "perf start; perf sample start; wait 3000; perf timeline; click 36 109; wait 3000; perf sample i0; perf caches i0; \
     wait 600000; perf sample i1; perf caches i1; perf heap; perf ws; perf sample end; perf caches end; perf heap"
        .to_owned()
}

/// The server `REAL_CHANNEL` belongs to; the `lean` scenario's events go there while the fixture's channel is open.
const REAL_GUILD: &str = "1554855651514122281";
/// The fixture's server and its text channel (`36 109` and the last of [`VISIT_CHANNELS`]).
const FIXTURE_GUILD: &str = "1568692564637524109";
const FIXTURE_CHANNEL: &str = "1568692565136375900";

/// What a busy account receives while nothing it shows changes: presences of people not on screen, typing, reactions
/// and voice states in a channel of another server. `count` events, one every `every_ms`, each with its own user.
fn offscreen_events(count: usize, every_ms: u64) -> String {
    let mut steps = String::new();
    for index in 0..count {
        let kind = match index % 8 {
            0..=3 => 0,
            4 | 5 => 1,
            6 => 2,
            _ => 3,
        };
        steps.push_str(&offscreen_event(kind, index));
        steps.push_str(&format!("; wait {every_ms}; "));
    }
    steps
}

/// `count` events of one kind of [`offscreen_event`], one every `every_ms`.
fn offscreen_events_of(kind: usize, count: usize, every_ms: u64) -> String {
    (0..count)
        .map(|index| format!("{}; wait {every_ms}; ", offscreen_event(kind, index)))
        .collect()
}

/// One event a busy account receives about something not on screen: 0 a presence, 1 typing, 2 a reaction, 3 a voice
/// state, each from user number `index`.
fn offscreen_event(kind: usize, index: usize) -> String {
    let user = 900_000_000_000_000_000u64 + index as u64;
    match kind {
        0 => format!(
            r#"gw PRESENCE_UPDATE {{"user":{{"id":"{user}"}},"guild_id":"{REAL_GUILD}","status":"online","activities":[]}}"#
        ),
        1 => format!(
            r#"gw TYPING_START {{"channel_id":"{REAL_CHANNEL}","guild_id":"{REAL_GUILD}","user_id":"{user}","timestamp":1764800000}}"#
        ),
        2 => format!(
            r#"gw MESSAGE_REACTION_ADD {{"channel_id":"{REAL_CHANNEL}","guild_id":"{REAL_GUILD}","message_id":"1","user_id":"{user}","emoji":{{"id":null,"name":"A"}},"type":0}}"#
        ),
        _ => format!(
            r#"gw VOICE_STATE_UPDATE {{"guild_id":"{REAL_GUILD}","channel_id":null,"user_id":"{user}","session_id":"s","deaf":false,"mute":false,"self_deaf":false,"self_mute":false,"self_video":false,"suppress":false}}"#
        ),
    }
}

/// A sampled window of `ms`: the process's numbers at its start and end, and the threads that used the CPU in it.
fn window_of(label: &str, ms: u64) -> String {
    format!(
        "perf sample {label}0; perf threads begin; wait {ms}; perf sample {label}1; perf threads end; "
    )
}

/// The `lean` scenario: the start's stages, then CPU, renders and threads idle with the window focused, unfocused,
/// under a stream of gateway events that change nothing on screen, and minimised, with the memory by holder.
fn lean_script(options: &Options) -> String {
    let window = |label: &str| window_of(label, options.idle_secs * 1000);
    let mut steps = String::from("perf start; perf sample start; wait 3000; perf timeline; ");
    // By id: a larger (synthetic) account puts other servers before the fixture's in the rail.
    steps.push_str(&format!(
        "go guild {FIXTURE_GUILD} {FIXTURE_CHANNEL}; wait 3000; perf caches idle; perf heap; perf ws; "
    ));
    steps.push_str(&window("vis"));
    steps.push_str("native deactivate; wait 2000; ");
    steps.push_str(&window("unf"));
    // The same number of harness steps without events, so the steps' own cost is told from the events'.
    steps.push_str("perf sample ctl0; perf threads begin; ");
    steps.push_str(&"wait 125; ".repeat(120));
    steps.push_str("perf sample ctl1; perf threads end; ");
    steps.push_str("perf sample evt0; perf threads begin; ");
    steps.push_str(&offscreen_events(120, 125));
    steps.push_str("perf sample evt1; perf threads end; ");
    // What the events leave behind: typing notices run out ten seconds later.
    steps.push_str(&window_of("tail", 11_000));
    steps.push_str("window minimize; wait 3000; ");
    steps.push_str(&window("min"));
    steps.push_str(
        "perf ws; perf caches min; window restore; wait 2500; native activate; wait 1000; ",
    );
    steps.push_str("perf sample end; perf caches end; perf heap");
    steps
}

/// The `prof` scenario: where the UI thread spends its time idle with the window focused, unfocused and minimised,
/// and what the thread woken most often does (`app/src/perf/prof.rs`).
fn prof_script(options: &Options) -> String {
    let ms = options.idle_secs * 1000;
    let profile = |label: &str| {
        format!(
            "perf sample {label}0; perf prof begin; wait {ms}; perf prof end 30; perf sample {label}1; "
        )
    };
    let mut steps = format!(
        "perf start; perf sample start; wait 3000; go guild {FIXTURE_GUILD} {FIXTURE_CHANNEL}; wait 3000; "
    );
    steps.push_str(&profile("vis"));
    steps.push_str("native deactivate; wait 2000; ");
    steps.push_str(&profile("unf"));
    // Which off-screen events redraw: presences, reactions and voice states, each kind on its own (typing last, as its
    // notices run out ten seconds later), with the UI thread profiled under the presences.
    steps.push_str("perf sample evp0; perf prof begin; ");
    steps.push_str(&offscreen_events_of(0, 32, 125));
    steps.push_str("perf prof end 30; perf sample evp1; wait 1000; ");
    for (label, kind) in [("evr", 2), ("evv", 3), ("evt", 1)] {
        steps.push_str(&format!("perf sample {label}0; "));
        steps.push_str(&offscreen_events_of(kind, 32, 125));
        steps.push_str(&format!("perf sample {label}1; wait 1000; "));
    }
    steps.push_str("perf sample tail0; wait 11000; perf sample tail1; ");
    steps.push_str("window minimize; wait 3000; ");
    steps.push_str(&profile("min"));
    steps.push_str(&format!(
        "perf prof begin waker; wait {ms}; perf prof end 15; "
    ));
    steps.push_str("window restore; wait 1500; perf sample end");
    steps
}

/// The `pickers` scenario: private bytes at idle, right after the emoji picker and then the sticker picker were each
/// opened once and closed, and 45 s (the decoded-picture cache's idle time) and 90 s after that.
fn pickers_script() -> String {
    format!(
        "perf start; perf sample start; wait 3000; click 36 109; wait 2500; perf sample idle; perf caches idle; \
         click {EMOJI_BUTTON}; wait 3000; key escape; wait 800; click 1162 683; wait 4000; key escape; wait 1500; \
         perf sample closed; perf caches closed; wait 45000; perf sample settled; perf caches settled; \
         wait 45000; perf sample late; perf caches late; perf heap; perf sample end"
    )
}

/// The `latency` scenario's script for its `cold` or `warm` process: the start, DM and channel openings (first visits,
/// then visits again), the clip editor on two clips when `clips` holds some, the idle windows (`warm` only), then the
/// spans' report under the process's name.
fn latency_script(options: &Options, process: &str, clips: Option<&Path>) -> String {
    let mut steps = String::from("perf start; perf sample start; wait 6000; perf timeline; ");
    steps.push_str(&format!("go dm-id {LATENCY_DM}; wait 3000; "));
    for index in 0..3 {
        steps.push_str(&format!("go dm {index}; wait 2500; "));
    }
    // By id: where the server sits in the rail depends on the recording.
    for (_, channel) in &VISIT_CHANNELS[..4] {
        steps.push_str(&format!("go guild {REAL_GUILD} {channel}; wait 2500; "));
    }
    // Again: their messages and pictures are in memory now.
    steps.push_str(&format!(
        "go dm-id {LATENCY_DM}; wait 2500; go dm 0; wait 2500; "
    ));
    steps.push_str(&format!(
        "go guild {REAL_GUILD} {REAL_CHANNEL}; wait 2500; go guild {REAL_GUILD} {}; wait 2500; ",
        VISIT_CHANNELS[3].1
    ));
    if let Some(clips) = clips {
        steps.push_str(&format!(
            "clips library {}; wait 1000; clips open 0; wait 10000; clips editor; clips close; wait 1500; \
             clips open 1; wait 10000; clips editor; clips close; wait 1500; ",
            clips.display()
        ));
    }
    if process == "warm" {
        steps.push_str(&format!(
            "go guild {FIXTURE_GUILD} {FIXTURE_CHANNEL}; wait 2000; perf sample idle0; wait {ms}; perf sample idle1; perf caches idle1; wait {ms}; \
             perf sample idle2; ",
            ms = options.idle_secs * 1000
        ));
    }
    steps.push_str(&format!("latency report {process}; latency dump; "));
    if process == "warm" {
        // A pointer moving fast along the server list, posted once a millisecond: the frames it gets, measured alone.
        steps.push_str(
            "latency reset; native move 36 109; native flood 36 109 300 4000; wait 500; latency report flood; ",
        );
        // With the pointer gone and still, a background thread's results redraw the main view 60 times a second (a
        // stream's frames): each one is to start a frame within a display interval.
        steps.push_str(
            "native leave; wait 300; latency reset; pulse 60 3000; wait 200; latency report pulse; ",
        );
    }
    steps.push_str("perf sample end; perf caches end");
    steps
}

/// Copies the files of `from` (not its folders) into a new, empty `to`: the clips the editor opens, which it may write.
fn copy_clips(from: &Path, to: &Path) -> Result<()> {
    let _ = fs::remove_dir_all(to);
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from).with_context(|| format!("reading {}", from.display()))? {
        let entry = entry?;
        if entry.file_type()?.is_file() {
            fs::copy(entry.path(), to.join(entry.file_name()))?;
        }
    }
    Ok(())
}

fn script(options: &Options) -> String {
    if options.scenario == "pickers" {
        return pickers_script();
    }
    if options.scenario == "lean" {
        return lean_script(options);
    }
    if options.scenario == "prof" {
        return prof_script(options);
    }
    // `probe`: the steps of `GRAVECORD_PERF_STEPS`, for a one-off question.
    if options.scenario == "probe" {
        return std::env::var("GRAVECORD_PERF_STEPS").unwrap_or_default();
    }
    if options.scenario == "states" {
        return states_script(options);
    }
    if options.scenario == "idle10" {
        return idle10_script();
    }
    let all = options.scenario == "all";
    let mut steps = String::from(
        "perf start; perf sample start; perf caches start; perf heap; perf ws; perf badge; ",
    );
    // The stages that come after the first content (the pictures, the member list), before anything is clicked.
    steps.push_str("wait 3000; perf timeline; ");
    if all || options.scenario == "stickers" {
        // The first paint of a channel with stickers (the fixture's text channel is open at the start), then the picker
        // opening for the first time and a second time.
        steps.push_str(
            "frames watch 3000 first_channel_stickers; sticker state; go home; wait 800; click 36 109; wait 1500;              frames click 1162 683 picker_open; frames watch 4000 picker_first; sticker state; key escape; wait 800;              frames click 1162 683 picker_reopen; frames watch 3000 picker_second; sticker state; key escape; wait 800; ",
        );
    }
    if all || options.scenario == "idle" || options.scenario == "start" {
        steps.push_str(&format!(
            "click 36 109; wait 2000; perf sample idle0; wait {ms}; perf sample idle1; perf caches idle1; perf heap; perf ws; wait {ms}; perf sample idle2; go home; wait 2000; perf sample home0; wait {ms}; perf sample home1; ",
            ms = options.idle_secs * 1000
        ));
    }
    if all || options.scenario == "scroll" {
        // Fast switching between the fixture server and the real one (only selecting them).
        steps.push_str("click 36 109; wait 1500; frames alternate 10 36 109 36 157 server_switch; click 36 109; wait 1500; ");
    }
    if all || options.scenario == "typing" {
        steps.push_str(
            "click 36 109; wait 800; click 700 683; wait 300; frames type the quick brown fox jumps over the lazy dog; key ctrl-a; key backspace; wait 300; ",
        );
    }
    if all || options.scenario == "scroll" {
        steps.push_str(&format!(
            "click 36 157; wait 2500; channel click {REAL_CHANNEL}; wait 4000; \
             frames scroll 800 400 -90 60 chat_up; frames scroll 800 400 90 60 chat_down; \
             click 1000 55; wait 1500; frames scroll 1150 300 90 40 members_down; frames scroll 1150 300 -90 40 members_up; click 1000 55; wait 500; \
             go shop; wait 4000; frames scroll 800 400 90 40 shop_down; frames scroll 800 400 -90 40 shop_up; \
             click 36 109; wait 1500; "
        ));
    }
    if all || options.scenario == "soak" {
        for number in 1..=options.laps {
            steps.push_str(&lap(number));
        }
    }
    steps.push_str("perf sample end; perf caches end; perf heap");
    steps
}

/// The scripts of the `hitch` scenario, one process each so every first time is a first time: what the longest frames
/// were while (a) a channel full of pictures, embeds and stickers opened, (b) older messages were scrolled into view,
/// (c) two servers were switched between and (d) the emoji and the sticker picker opened. The ticker of `hitch start`
/// draws a frame every 16.7 ms and counts those over 16.7 and 33 ms.
fn hitch_scripts() -> Vec<(&'static str, String)> {
    let end = "perf sample end; perf caches end";
    vec![
        (
            "channel",
            format!(
                "wait 1500; click 36 157; wait 1500; hitch start; channel click {REAL_CHANNEL}; wait 4500; hitch stop channel_first; {end}"
            ),
        ),
        (
            "scroll",
            format!(
                "wait 1500; click 36 157; wait 1500; channel click {REAL_CHANNEL}; wait 3500; hitch start; {} hitch stop scroll_older; {end}",
                "scroll 800 400 400; wait 70; ".repeat(40)
            ),
        ),
        (
            "servers",
            format!(
                "wait 2500; hitch start; {} hitch stop server_switch; {end}",
                "click 36 157; wait 600; click 36 109; wait 600; ".repeat(5)
            ),
        ),
        (
            "pickers",
            format!(
                "wait 2500; hitch start; click 1202 683; wait 2500; key escape; wait 500; click 1162 683; wait 3500; key escape; wait 500; hitch stop pickers_first; hitch start; click 1202 683; wait 1500; key escape; wait 500; click 1162 683; wait 2000; key escape; wait 300; hitch stop pickers_second; {end}"
            ),
        ),
    ]
}

/// One sticker playing in the fixture's channel: the cost of a frame redrawn back to back and where it went.
fn anim_script() -> String {
    "perf start; wait 3000; perf sample anim0; perf ticks 12000 a_one_sticker; click 1202 683; wait 3500; perf ticks 12000 b_gif_trending; key escape; wait 1500; perf ticks 6000 c_idle; perf sample anim1; "
        .to_owned()
}

fn busy_compiling() -> bool {
    Command::new("tasklist")
        .args(["/FI", "IMAGENAME eq rustc.exe", "/NH"])
        .output()
        .map(|out| String::from_utf8_lossy(&out.stdout).contains("rustc.exe"))
        .unwrap_or(false)
}

/// Waits for the machine to stop compiling, so a timing run is not disturbed. Gives up after ten minutes and says so.
fn wait_quiet() -> bool {
    let started = Instant::now();
    while busy_compiling() {
        if started.elapsed() > Duration::from_secs(600) {
            println!("note: rustc is still running; the numbers of this run may be disturbed");
            return false;
        }
        sleep(Duration::from_secs(15));
    }
    true
}

/// How long to wait before the next signed-in launch: what is left of the gap since the last one.
/// How long to wait before the next signed-in launch (`GRAVECORD_PERF_GAP_SECS`, default 60); `plugins_off.rs` too.
pub(crate) fn launch_gap(last: Option<Instant>) -> Option<Duration> {
    let gap = std::env::var("GRAVECORD_PERF_GAP_SECS")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(60);
    let since = last?.elapsed();
    Duration::from_secs(gap)
        .checked_sub(since)
        .filter(|left| !left.is_zero())
}

fn build(repo: &Path, release: bool) -> Result<PathBuf> {
    let mut command = Command::new("cargo");
    command.args([
        "build",
        "-p",
        "gravecord",
        "--features",
        "capture",
        "--quiet",
    ]);
    // Six jobs unless `CARGO_BUILD_JOBS` asks for another number (a shared machine runs builds at four).
    let jobs = std::env::var("CARGO_BUILD_JOBS").unwrap_or_else(|_| "6".to_owned());
    command.args(["-j", &jobs]);
    if release {
        command.arg("--release");
    }
    let status = command.current_dir(repo).status()?;
    if !status.success() {
        bail!("gravecord did not build");
    }
    Ok(exe_of(repo, release))
}

/// A folder of the `latency` scenario's, outside the repository: its picture cache or its copies of the clips.
fn latency_dir(label: &str, what: &str) -> PathBuf {
    std::env::temp_dir().join(format!("gravecord-latency-{label}-{what}"))
}

fn exe_of(repo: &Path, release: bool) -> PathBuf {
    // Where cargo puts it: `CARGO_TARGET_DIR` when set, else the repository's `target`.
    std::env::var_os("CARGO_TARGET_DIR")
        .map_or_else(|| repo.join("target"), PathBuf::from)
        .join(if release { "release" } else { "debug" })
        .join("gravecord.exe")
}

fn kill(pid: u32) {
    let _ = Command::new("taskkill")
        .args(["/F", "/PID", &pid.to_string()])
        .output();
}

/// Runs the script once; the text of the log it wrote.
fn run_once(
    repo: &Path,
    exe: &Path,
    script: &str,
    out: &Path,
    timeout: Duration,
) -> Result<String> {
    let _ = fs::remove_file(out);
    let log = out.with_extension("log");
    let _ = fs::remove_file(&log);
    let args = vec![
        "--capture".to_owned(),
        out.display().to_string(),
        "100".to_owned(),
        "--script".to_owned(),
        script.to_owned(),
    ];
    let pid = headless::spawn(exe, &args, repo)?;
    let started = Instant::now();
    while !out.exists() {
        if started.elapsed() > timeout {
            kill(pid);
            bail!("no frame after {timeout:?}");
        }
        sleep(Duration::from_millis(500));
    }
    sleep(Duration::from_secs(2));
    kill(pid);
    fs::read_to_string(&log).context("reading the run's log")
}

/// The `key=value` fields of one log line.
fn fields(line: &str) -> BTreeMap<String, f64> {
    let mut map = BTreeMap::new();
    for word in line.split_whitespace() {
        if let Some((key, value)) = word.split_once('=')
            && let Ok(value) = value.trim_end_matches(',').parse::<f64>()
        {
            map.insert(key.to_owned(), value);
        }
    }
    map
}

/// Every number one run's log holds, by name.
fn metrics(log: &str) -> BTreeMap<String, f64> {
    let mut out = BTreeMap::new();
    let mut samples: BTreeMap<String, BTreeMap<String, f64>> = BTreeMap::new();
    let mb = |bytes: f64| bytes / 1024. / 1024.;
    for line in log.lines() {
        if let Some(rest) = line.strip_prefix("perf timeline:") {
            // The start stages (`app/src/start_trace.rs`) as `cp_st_<stage>_ms`, the first moment each was reached.
            for (key, value) in fields(rest) {
                if let Some(name) = key.strip_prefix("cp_") {
                    out.insert(format!("start.{name}"), value);
                }
            }
        } else if let Some(rest) = line.strip_prefix("perf start:") {
            let values = fields(rest);
            for key in [
                "fonts_ms",
                "window_ms",
                "ready_ms",
                "content_ms",
                "splash_done_ms",
            ] {
                out.insert(
                    format!("start.{key}"),
                    values.get(key).copied().unwrap_or(0.),
                );
            }
            for (key, value) in &values {
                if let Some(name) = key.strip_prefix("cp_") {
                    // `cp_<name>_ms` is the moment the start reached that point; the others are bytes.
                    let value = if name.ends_with("_ms") {
                        *value
                    } else {
                        mb(*value)
                    };
                    out.insert(format!("start.{name}"), value);
                }
            }
        } else if let Some(rest) = line.strip_prefix("perf sample ")
            && let Some((label, values)) = rest.split_once(':')
        {
            samples.insert(label.trim().to_owned(), fields(values));
        } else if let Some(rest) = line.strip_prefix("perf caches ")
            && let Some((label, values)) = rest.split_once(':')
        {
            let label = label.trim();
            for word in values.split_whitespace() {
                let Some((name, value)) = word.split_once('=') else {
                    continue;
                };
                if name == "cache_bytes_total" {
                    out.insert(format!("{label}.cache_mb"), mb(value.parse().unwrap_or(0.)));
                } else if let Some((items, bytes)) = value.split_once('/') {
                    out.insert(format!("{label}.{name}.items"), items.parse().unwrap_or(0.));
                    out.insert(
                        format!("{label}.{name}.mb"),
                        mb(bytes.parse().unwrap_or(0.)),
                    );
                }
            }
        } else if let Some((kind, rest)) = line
            .strip_prefix("frames scroll ")
            .map(|rest| ("scroll", rest))
            .or_else(|| {
                line.strip_prefix("frames watch ")
                    .map(|rest| ("watch", rest))
            })
            && let Some((label, values)) = rest.split_once(':')
        {
            let values = fields(values);
            for key in ["median_ms", "p95_ms", "worst_ms"] {
                if let Some(value) = values.get(key) {
                    out.insert(format!("{kind}.{}.{key}", label.trim()), *value);
                }
            }
        } else if let Some(rest) = line.strip_prefix("hitch ")
            && let Some((label, values)) = rest.split_once(':')
        {
            let values = fields(values);
            for (key, name) in [
                ("frames", "frames"),
                ("over_16.7ms", "over_16_7ms"),
                ("over_33ms", "over_33ms"),
                ("longest_ms", "longest_ms"),
            ] {
                if let Some(value) = values.get(key) {
                    out.insert(format!("hitch.{}.{name}", label.trim()), *value);
                }
            }
        } else if let Some(rest) = line.strip_prefix("frames animate ")
            && let Some((label, values)) = rest.split_once(':')
        {
            let values = fields(values);
            for key in [
                "frame_mean_ms",
                "build_mean_ms",
                "rows_per_frame",
                "gpui_request_layout_ms",
                "gpui_prepaint_ms",
                "gpui_paint_ms",
                "worst_ms",
            ] {
                if let Some(value) = values.get(key) {
                    out.insert(format!("animate.{}.{key}", label.trim()), *value);
                }
            }
        } else if let Some(rest) = line.strip_prefix("perf badge refresh:") {
            for key in ["ms_each", "guilds", "channels"] {
                if let Some(value) = fields(rest).get(key) {
                    out.insert(format!("badge.{key}"), *value);
                }
            }
        } else if let Some(rest) = line.strip_prefix("frames click ")
            && let Some((label, values)) = rest.split_once(':')
        {
            if let Some(value) = fields(values).get("ms") {
                out.insert(format!("click.{}.ms", label.trim()), *value);
            }
        } else if let Some(rest) = line.strip_prefix("latency ")
            && let Some((name, values)) = rest.split_once(':')
            && !name.contains(' ')
            && name != "off"
        {
            // The spans' report (`app/src/latency.rs`): `latency <process>.<measure>: n=.. p50_ms=.. ..`.
            for (key, value) in fields(values) {
                out.insert(format!("latency.{}.{key}", name.trim()), value);
            }
        } else if let Some(rest) = line.strip_prefix("frames type:") {
            let values = fields(rest);
            for key in ["median_ms", "p95_ms", "worst_ms"] {
                if let Some(value) = values.get(key) {
                    out.insert(format!("type.{key}"), *value);
                }
            }
        }
    }
    for (label, values) in &samples {
        if let Some(value) = values.get("working_set") {
            out.insert(format!("{label}.rss_mb"), mb(*value));
        }
        if let Some(value) = values.get("private") {
            out.insert(format!("{label}.private_mb"), mb(*value));
        }
        if let Some(value) = values.get("private_peak") {
            out.insert(format!("{label}.private_peak_mb"), mb(*value));
        }
        if let Some(value) = values.get("threads") {
            out.insert(format!("{label}.threads"), *value);
        }
        for (field, name) in [
            ("heap", "heap_mb"),
            ("heap_peak", "heap_peak_mb"),
            ("private_ws", "private_ws_mb"),
            ("commit_image", "commit_image_mb"),
            ("commit_mapped", "commit_mapped_mb"),
            ("commit_private", "commit_private_mb"),
        ] {
            if let Some(value) = values.get(field) {
                out.insert(format!("{label}.{name}"), mb(*value));
            }
        }
    }
    // CPU over each idle window, as a share of one core: the fixed pairs, and every `<label>0` .. `<label>1` pair.
    let mut windows: Vec<(String, String)> =
        [("idle0", "idle1"), ("idle1", "idle2"), ("home0", "home1")]
            .iter()
            .map(|(from, to)| ((*from).to_owned(), (*to).to_owned()))
            .collect();
    for label in samples.keys() {
        if let Some(stem) = label.strip_suffix('1')
            && !["idle", "home"].contains(&stem)
            && samples.contains_key(&format!("{stem}0"))
        {
            windows.push((format!("{stem}0"), label.clone()));
        }
    }
    for (from, to) in &windows {
        let (from, to) = (from.as_str(), to.as_str());
        if let (Some(a), Some(b)) = (samples.get(from), samples.get(to)) {
            let cpu = b["cpu_ms"] - a["cpu_ms"];
            let wall = (b["wall_ms"] - a["wall_ms"]).max(1.);
            out.insert(format!("{to}.cpu_pct"), 100. * cpu / wall);
            out.insert(
                format!("{to}.renders_per_s"),
                (b["renders"] - a["renders"]) / (wall / 1000.),
            );
        }
    }
    out
}

fn median(values: &[f64]) -> f64 {
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    let middle = sorted.len() / 2;
    if sorted.len() % 2 == 1 {
        sorted[middle]
    } else {
        (sorted[middle - 1] + sorted[middle]) / 2.
    }
}

/// The budget of a metric: its limit and its target, if it has one.
fn budget(name: &str) -> Option<(f64, Option<f64>)> {
    match name {
        // `splash_done_ms`: the connecting screen of a cold start gone (0 when the start cache drew the window). What
        // the user waits for then is the open channel's live page with its pictures, and its first messages.
        "start.splash_done_ms"
        | "start.st_frame_messages_ms"
        | "start.st_frame_live_messages_ms"
        | "start.st_frame_pictures_ms" => Some((BUDGET_START_MS, Some(TARGET_START_MS))),
        "idle1.rss_mb" | "idle2.rss_mb" | "home1.rss_mb" => {
            Some((BUDGET_IDLE_RSS_MB, Some(TARGET_IDLE_RSS_MB)))
        }
        "idle1.cpu_pct" | "idle2.cpu_pct" | "home1.cpu_pct" => Some((BUDGET_IDLE_CPU_PCT, None)),
        "type.median_ms" | "type.p95_ms" => Some((BUDGET_INPUT_MS, None)),
        n if n.starts_with("latency.") => latency_budget(n).map(|limit| (limit, None)),
        n if (n.starts_with("scroll.") || n.starts_with("watch.")) && n.ends_with(".p95_ms") => {
            Some((BUDGET_FRAME_MS, None))
        }
        _ => None,
    }
}

/// The proposed budget of a `latency.<process>.<measure>.<field>` metric.
fn latency_budget(name: &str) -> Option<f64> {
    let rest = name.strip_prefix("latency.")?;
    let (_process, measure) = rest.split_once('.')?;
    if let Some(completion) = measure.strip_prefix("wait.") {
        if completion == "pulse.to_start.max_ms" {
            return Some(BUDGET_PULSE_START_MAX_MS);
        }
        return completion
            .ends_with(".late_pct")
            .then_some(BUDGET_WAIT_LATE_PCT);
    }
    let measure = measure.strip_suffix(".p90_ms")?;
    match measure {
        "image.memory.all" => Some(BUDGET_IMAGE_MEMORY_MS),
        "image.disk.all" => Some(BUDGET_IMAGE_DISK_MS),
        "image.network.all" => Some(BUDGET_IMAGE_NETWORK_MS),
        "clip.first_thumb" => Some(BUDGET_CLIP_FIRST_THUMB_MS),
        n if n.starts_with("nav.") && n.ends_with(".view") => Some(BUDGET_NAV_VIEW_MS),
        n if n.starts_with("nav.") && n.ends_with(".messages") => Some(BUDGET_NAV_MESSAGES_MS),
        _ => None,
    }
}

pub fn run(repo: &Path, args: &[&str]) -> Result<()> {
    let options = parse(args)?;
    let exe = if let Some(exe) = options.exe.clone() {
        exe
    } else if options.build {
        build(repo, options.release)?
    } else {
        exe_of(repo, options.release)
    };
    let dir = repo.join("design").join("perf");
    fs::create_dir_all(&dir)?;
    let scripts: Vec<(String, String)> = match options.scenario.as_str() {
        "hitch" => hitch_scripts()
            .into_iter()
            .map(|(name, script)| (name.to_owned(), script))
            .collect(),
        "anim" => vec![("anim".to_owned(), anim_script())],
        "latency" => {
            let clips = options
                .clips
                .as_ref()
                .map(|_| latency_dir(&options.label, "clips"));
            ["cold", "warm"]
                .iter()
                .map(|process| {
                    (
                        (*process).to_owned(),
                        latency_script(&options, process, clips.as_deref()),
                    )
                })
                .collect()
        }
        "states" => vec![
            ("states".to_owned(), states_script(&options)),
            ("voice".to_owned(), voice_script(&options)),
            ("video".to_owned(), video_script()),
        ],
        _ if options.record.is_some() => {
            vec![("run".to_owned(), script(&options) + &record_extras())]
        }
        _ => vec![("run".to_owned(), script(&options))],
    };
    if let Some(folder) = &options.record {
        if folder.join("http.jsonl").exists() || folder.join("gateway.jsonl").exists() {
            bail!(
                "{} already holds a recording: record into a new folder",
                folder.display()
            );
        }
        if folder.starts_with(repo) {
            bail!("a recording is personal data: keep it outside the repository");
        }
        fs::create_dir_all(folder)?;
        // SAFETY: no other thread of this process exists yet, or reads the environment.
        unsafe {
            std::env::set_var("GRAVECORD_RECORD", folder);
            // The server times of the recording must not carry the connecting screen's own work, unless the run says
            // otherwise (`GRAVECORD_NO_CONNECTING=0`: a live check of the start as it ships).
            if std::env::var_os("GRAVECORD_NO_CONNECTING").is_none() {
                std::env::set_var("GRAVECORD_NO_CONNECTING", "1");
            }
        }
    }
    let profile = if options.release { "release" } else { "debug" };
    let mut runs: Vec<BTreeMap<String, f64>> = Vec::new();
    let mut disturbed = false;
    let mut last_launch: Option<Instant> = None;
    for number in 1..=options.runs {
        if options.wait {
            disturbed |= !wait_quiet();
        }
        let out = dir.join(format!("{}-run{number}.png", options.label));
        println!(
            "run {number}/{} ({profile}, scenario {})",
            options.runs, options.scenario
        );
        let mut merged = BTreeMap::new();
        if options.scenario == "latency" {
            // The spans on, and the start and picture disk caches (off in capture runs unless asked for) in a folder
            // of the scenario's own that the `cold` process finds empty and the `warm` one finds filled.
            let cache = latency_dir(&options.label, "cache");
            let _ = fs::remove_dir_all(&cache);
            fs::create_dir_all(&cache)?;
            // SAFETY: no other thread of this process reads the environment.
            unsafe {
                std::env::set_var("GRAVECORD_LATENCY", "1");
                std::env::set_var("GRAVECORD_CACHE", "1");
                std::env::set_var("GRAVECORD_CACHE_DIR", &cache);
            }
        }
        for (name, script) in &scripts {
            if let Some(from) = options
                .clips
                .as_ref()
                .filter(|_| options.scenario == "latency")
            {
                copy_clips(from, &latency_dir(&options.label, "clips"))?;
            }
            if let Some(folder) = &options.replay {
                // A server of its own for each process, so every run is answered from the start of the recording.
                let server = crate::replay::start(
                    folder,
                    0,
                    crate::replay::Options {
                        ready_delay_ms: options.ready_delay_ms,
                        no_latency: options.no_latency,
                        log: Some(
                            dir.join(format!("{}-run{number}-{name}-replay.log", options.label)),
                        ),
                    },
                )?;
                // SAFETY: the replay servers' threads never read the environment.
                unsafe {
                    std::env::set_var("GRAVECORD_REPLAY", &server.url);
                    std::env::set_var(
                        "GRAVECORD_REPLAY_ACCOUNT",
                        server.account.as_deref().unwrap_or("0"),
                    );
                }
            } else {
                // Every run signs the fixture account in, and Discord flags an account after bursts of logins, so
                // launches are spaced (`GRAVECORD_PERF_GAP_SECS`, default 60).
                if let Some(gap) = launch_gap(last_launch) {
                    sleep(gap);
                }
                last_launch = Some(Instant::now());
            }
            let log = run_once(repo, &exe, script, &out, options.timeout)?;
            let file = if scripts.len() == 1 {
                format!("{}-run{number}.txt", options.label)
            } else {
                format!("{}-run{number}-{name}.txt", options.label)
            };
            fs::write(dir.join(file), &log)?;
            let _ = fs::remove_file(&out);
            let _ = fs::remove_file(out.with_extension("layout.json"));
            let _ = fs::remove_file(out.with_extension("log"));
            merged.extend(metrics(&log));
        }
        runs.push(merged);
    }
    let mut names: Vec<&String> = runs.iter().flat_map(BTreeMap::keys).collect();
    names.sort();
    names.dedup();
    let mut report = format!(
        "# perf {} ({profile} capture build, {} runs, scenario {}, laps {}{})\n\n",
        options.label,
        options.runs,
        options.scenario,
        options.laps,
        match (&options.replay, &options.record) {
            (Some(_), _) => ", replayed",
            (_, Some(_)) => ", recorded live",
            _ => ", live",
        }
    );
    if disturbed {
        report.push_str(
            "Some run started while rustc was running: those numbers may be disturbed.\n\n",
        );
    }
    report
        .push_str("| metric | median | min | max | budget | result |\n|---|---|---|---|---|---|\n");
    for name in names {
        let values: Vec<f64> = runs
            .iter()
            .filter_map(|run| run.get(name))
            .copied()
            .collect();
        if values.is_empty() {
            continue;
        }
        let middle = median(&values);
        let low = values.iter().copied().fold(f64::INFINITY, f64::min);
        let high = values.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        let (limit, result) = match budget(name) {
            Some((limit, target)) => (
                match target {
                    Some(target) => format!("<= {limit} (target {target})"),
                    None if name.starts_with("latency.") => format!("<= {limit} (proposed)"),
                    None => format!("<= {limit}"),
                },
                if middle <= limit { "pass" } else { "FAIL" },
            ),
            None => (String::new(), ""),
        };
        report.push_str(&format!(
            "| {name} | {middle:.2} | {low:.2} | {high:.2} | {limit} | {result} |\n"
        ));
    }
    fs::write(dir.join(format!("{}.md", options.label)), &report)?;
    println!("{report}");
    println!(
        "raw logs: {}",
        dir.join(format!("{}-run*.txt", options.label)).display()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fields_read_numbers_and_skip_words() {
        let map = fields(" wall_ms=12 cpu_ms=3 label=x n=4,");
        assert_eq!(map["wall_ms"], 12.);
        assert_eq!(map["n"], 4.);
        assert!(!map.contains_key("label"));
    }

    #[test]
    fn idle_cpu_is_the_share_of_one_core() {
        let log = "perf sample idle0: wall_ms=1000 cpu_ms=100 working_set=1048576 private=0 threads=3 renders=10\n\
                   perf sample idle1: wall_ms=11000 cpu_ms=600 working_set=2097152 private=0 threads=3 renders=20\n";
        let out = metrics(log);
        assert!((out["idle1.cpu_pct"] - 5.).abs() < 1e-9);
        assert!((out["idle1.renders_per_s"] - 1.).abs() < 1e-9);
        assert!((out["idle1.rss_mb"] - 2.).abs() < 1e-9);
    }

    #[test]
    fn latency_lines_become_metrics_with_proposed_budgets() {
        let log = "latency cold.image.network.all: n=40 p50_ms=120.0 p90_ms=310.5 p99_ms=800.0 max_ms=900.0\n\
                   latency warm.wait.image: late=3 late_pct=7.5 n=40 p50_ms=9.0 p90_ms=20.0 p99_ms=30.0 max_ms=31.0\n\
                   latency image seq=4 kind=avatar source=network total_ms=12.0\n\
                   latency off: set GRAVECORD_LATENCY=1\n";
        let out = metrics(log);
        assert_eq!(out["latency.cold.image.network.all.p90_ms"], 310.5);
        assert_eq!(out["latency.warm.wait.image.late_pct"], 7.5);
        assert!(!out.keys().any(|key| key.contains("seq")));
        assert_eq!(
            budget("latency.cold.image.network.all.p90_ms"),
            Some((BUDGET_IMAGE_NETWORK_MS, None))
        );
        assert_eq!(
            budget("latency.warm.nav.dm.first.cache.view.p90_ms"),
            Some((BUDGET_NAV_VIEW_MS, None))
        );
        assert_eq!(
            budget("latency.warm.wait.image.late_pct"),
            Some((BUDGET_WAIT_LATE_PCT, None))
        );
        assert_eq!(budget("latency.cold.image.network.all.p50_ms"), None);
        assert_eq!(
            budget("latency.pulse.wait.pulse.to_start.max_ms"),
            Some((BUDGET_PULSE_START_MAX_MS, None))
        );
        assert_eq!(budget("latency.pulse.wait.update.to_start.max_ms"), None);
    }

    #[test]
    fn the_latency_scenario_needs_a_replay_and_reports_each_process() {
        assert!(parse(&["--scenario", "latency"]).is_err());
        let options = parse(&["--scenario", "latency", "--replay", "x", "--clips", "c"]).unwrap();
        let cold = latency_script(&options, "cold", Some(Path::new("C:/clips")));
        assert!(cold.contains("clips library C:/clips; "));
        assert!(
            cold.ends_with("latency report cold; latency dump; perf sample end; perf caches end")
        );
        assert!(!cold.contains("perf sample idle1"));
        let warm = latency_script(&options, "warm", None);
        assert!(warm.contains("perf sample idle1") && !warm.contains("clips"));
        assert!(warm.contains("native flood 36 109 300 4000; wait 500; latency report flood; "));
        assert!(warm.contains(
            "native leave; wait 300; latency reset; pulse 60 3000; wait 200; latency report pulse; "
        ));
    }

    #[test]
    fn median_of_even_and_odd() {
        assert_eq!(median(&[3., 1., 2.]), 2.);
        assert_eq!(median(&[4., 1., 2., 3.]), 2.5);
    }

    #[test]
    fn every_scenario_ends_with_the_final_sample() {
        let options = parse(&["--scenario", "typing"]).unwrap();
        assert!(script(&options).ends_with("perf sample end; perf caches end; perf heap"));
        assert!(parse(&["--scenario", "nope"]).is_err());
    }

    #[test]
    fn the_lean_script_fits_on_a_command_line() {
        let options = parse(&["--scenario", "lean"]).unwrap();
        let lean = script(&options);
        // CreateProcessW takes at most 32,767 characters, the executable and the other arguments included.
        assert!(lean.len() < 30_000, "{} characters", lean.len());
        assert!(lean.ends_with("perf sample end; perf caches end; perf heap"));
        assert_eq!(lean.matches("gw PRESENCE_UPDATE").count(), 60);
        let prof = script(&parse(&["--scenario", "prof"]).unwrap());
        assert!(prof.len() < 30_000, "{} characters", prof.len());
        assert_eq!(prof.matches("gw VOICE_STATE_UPDATE").count(), 32);
        // A payload never holds the steps' separator: eight events are sixteen steps.
        let events = offscreen_events(8, 125);
        assert_eq!(events.matches(';').count(), 16);
    }
}
