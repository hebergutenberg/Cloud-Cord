//! What gravecord plays itself that a share of the screen carries.
//!
//! The desktop client's whole-screen soundshare is process loopback excluding the process tree that loads
//! `discord_voice.node` (its main renderer): the call's playout and the in-call soundboard stay out, while
//! the browser's own audio (a video embed, a voice message, a UI sound) plays from another process and is
//! captured. gravecord is one process, so excluding its tree drops that media along with the call. The players of
//! such media write what they play here, each on a [`Lane`] of its own, and the share mixes it into the loopback
//! sound it sends. The call's playout never writes here.
//!
//! Lanes are lock-free single-producer rings, safe to write from a speaker callback. Nothing is written while no share
//! listens.

use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use super::audio::{AudioChunk, CHANNELS, MAX_AUDIO_SAMPLES, sanitize};

/// A lane holds up to 200 ms (both channels), twice what the share keeps waiting.
const LANE_SAMPLES: usize = 2 * MAX_AUDIO_SAMPLES;
/// The share mixes in at most this much backlog (100 ms); a player running ahead of the loopback's clock loses the
/// oldest excess instead of drifting later and later.
const BACKLOG: usize = MAX_AUDIO_SAMPLES;
/// 10 ms of both channels: the step in which app sound goes out on its own while the loopback is silent.
const STEP: usize = 960;
/// A lane is mixed once it holds 30 ms, and again after it ran dry: a player writing in bursts (a sound paced by a
/// 10 ms sleep) would otherwise leave holes in 10 ms loopback packets.
const PRIME: usize = 3 * STEP;
/// Less than [`PRIME`] that has not grown for this long is the end of a sound, mixed as it is.
const STALL: Duration = Duration::from_millis(30);
/// The loopback delivers a packet every 10 ms or so while anything plays; this long without one, app sound is
/// sent on its own clock.
const LOOPBACK_IDLE: Duration = Duration::from_millis(30);

/// One lane as the share reads it.
struct Entry {
    consumer: rtrb::Consumer<f32>,
    primed: bool,
    /// What it held when last looked at, and when that last grew.
    seen: usize,
    grew_at: Option<Instant>,
}

impl Entry {
    fn new(consumer: rtrb::Consumer<f32>) -> Self {
        Self {
            consumer,
            primed: false,
            seen: 0,
            grew_at: None,
        }
    }

    /// The samples ready to mix now (both channels), priming the lane when it holds enough or stopped growing.
    fn ready(&mut self, now: Instant) -> usize {
        let slots = self.consumer.slots() / CHANNELS * CHANNELS;
        if slots > self.seen || self.grew_at.is_none() {
            self.grew_at = Some(now);
        }
        self.seen = slots;
        let stalled = self
            .grew_at
            .is_some_and(|at| now.saturating_duration_since(at) >= STALL);
        if !self.primed && (slots >= PRIME || (slots > 0 && stalled)) {
            self.primed = true;
        }
        if self.primed { slots } else { 0 }
    }

    fn skip(&mut self, count: usize) {
        if let Ok(chunk) = self.consumer.read_chunk(count) {
            chunk.commit_all();
        }
    }
}

/// The lanes and whether anyone listens.
pub(crate) struct Bus {
    listeners: AtomicUsize,
    /// The listener that takes from the lanes (0: none yet). Two listeners at once (a recording beside a stream)
    /// would each drain half of what the other needs, so one takes it all and the other hears none of it.
    owner: AtomicUsize,
    next_id: AtomicUsize,
    lanes: Mutex<Vec<Entry>>,
}

static BUS: Bus = Bus::new();

impl Bus {
    pub(crate) const fn new() -> Self {
        Self {
            listeners: AtomicUsize::new(0),
            owner: AtomicUsize::new(0),
            next_id: AtomicUsize::new(1),
            lanes: Mutex::new(Vec::new()),
        }
    }

    fn lanes(&self) -> std::sync::MutexGuard<'_, Vec<Entry>> {
        self.lanes.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn lane(&'static self) -> Lane {
        let (producer, consumer) = rtrb::RingBuffer::new(LANE_SAMPLES);
        let listening = self.listening();
        let mut lanes = self.lanes();
        // A closed lane goes here too, so lanes do not pile up while no share runs; a share still gets the end of
        // what it was playing.
        lanes.retain(|lane| {
            !lane.consumer.is_abandoned() || (listening && !lane.consumer.is_empty())
        });
        lanes.push(Entry::new(consumer));
        drop(lanes);
        Lane {
            bus: self,
            producer,
        }
    }

    /// Starts listening. What lanes held from an earlier share is dropped, so a share starts with what plays now.
    pub(crate) fn listen(&'static self) -> Listening {
        let mut lanes = self.lanes();
        for lane in lanes.iter_mut() {
            lane.skip(lane.consumer.slots());
            lane.primed = false;
            lane.seen = 0;
        }
        self.listeners.fetch_add(1, Ordering::AcqRel);
        Listening {
            bus: self,
            id: self.next_id.fetch_add(1, Ordering::Relaxed),
        }
    }

    fn listening(&self) -> bool {
        self.listeners.load(Ordering::Acquire) > 0
    }
}

/// One player's way into shares: 48 kHz, written as it is heard.
pub struct Lane {
    bus: &'static Bus,
    producer: rtrb::Producer<f32>,
}

impl Lane {
    /// A new lane on the process's bus.
    pub fn new() -> Self {
        BUS.lane()
    }

    /// Whether a share listens now; a writer with work to do for a lane can skip it otherwise.
    pub fn listening(&self) -> bool {
        self.bus.listening()
    }

    /// One mono sample at 48 kHz, heard on both channels. Dropped while no share listens or the lane is full.
    pub fn push_mono(&mut self, sample: f32) {
        if self.bus.listening() && self.producer.slots() >= CHANNELS {
            let _ = self.producer.push(sample);
            let _ = self.producer.push(sample);
        }
    }

    /// Interleaved stereo at 48 kHz. Dropped while no share listens; what does not fit is dropped.
    pub fn push_stereo(&mut self, samples: &[f32]) {
        if !self.bus.listening() {
            return;
        }
        let room = self.producer.slots() / CHANNELS * CHANNELS;
        let count = (samples.len() / CHANNELS * CHANNELS).min(room);
        if let Ok(mut chunk) = self.producer.write_chunk(count) {
            let (first, second) = chunk.as_mut_slices();
            let (head, tail) = samples[..count].split_at(first.len());
            first.copy_from_slice(head);
            second.copy_from_slice(tail);
            chunk.commit_all();
        }
    }
}

impl Default for Lane {
    fn default() -> Self {
        Self::new()
    }
}

/// A share taking what the lanes carry. Dropping it stops the writing.
pub(crate) struct Listening {
    bus: &'static Bus,
    id: usize,
}

impl Listening {
    /// Whether this listener takes from the lanes: the first one to ask while none does.
    fn owns(&self) -> bool {
        match self
            .bus
            .owner
            .compare_exchange(0, self.id, Ordering::AcqRel, Ordering::Acquire)
        {
            Ok(_) => true,
            Err(owner) => owner == self.id,
        }
    }

    /// The samples (both channels) ready in the fullest lane.
    fn ready(&self, now: Instant) -> usize {
        if !self.owns() {
            return 0;
        }
        self.bus
            .lanes()
            .iter_mut()
            .map(|lane| lane.ready(now))
            .max()
            .unwrap_or(0)
    }

    /// Adds what each primed lane holds, up to `samples.len()`, to `samples`, then keeps each lane's backlog within
    /// [`BACKLOG`]. A lane that could not fill `samples` primes again; one whose player is gone is forgotten once
    /// empty.
    fn mix_into(&self, samples: &mut [f32], now: Instant) {
        if !self.owns() {
            sanitize(samples);
            return;
        }
        let mut lanes = self.bus.lanes();
        lanes.retain(|lane| !(lane.consumer.is_abandoned() && lane.consumer.is_empty()));
        for lane in lanes.iter_mut() {
            let ready = lane.ready(now);
            let count = ready.min(samples.len()) / CHANNELS * CHANNELS;
            if let Ok(chunk) = lane.consumer.read_chunk(count) {
                let (first, second) = chunk.as_slices();
                for (out, value) in samples.iter_mut().zip(first.iter().chain(second)) {
                    *out += *value;
                }
                chunk.commit_all();
            }
            if lane.primed && count < samples.len() {
                lane.primed = false;
            }
            let excess = lane.consumer.slots().saturating_sub(BACKLOG) / CHANNELS * CHANNELS;
            lane.skip(excess);
            lane.seen = lane.consumer.slots() / CHANNELS * CHANNELS;
        }
        sanitize(samples);
    }
}

impl Drop for Listening {
    fn drop(&mut self) {
        let _ = self
            .bus
            .owner
            .compare_exchange(self.id, 0, Ordering::AcqRel, Ordering::Acquire);
        self.bus.listeners.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Puts app sound into what the loopback captures: into each of its packets while it delivers them, and on its own,
/// 10 ms per 10 ms, while it is silent (a loopback with nothing else playing may deliver nothing at all).
pub(crate) struct Merge {
    listening: Listening,
    last_loopback: Option<Instant>,
    /// When the next 10 ms of app sound alone is due, while it goes out on its own.
    due: Option<Instant>,
}

impl Merge {
    pub(crate) fn new(listening: Listening) -> Self {
        Self {
            listening,
            last_loopback: None,
            due: None,
        }
    }

    /// A loopback packet: app sound is added to it.
    pub(crate) fn loopback(&mut self, chunk: &mut AudioChunk, now: Instant) {
        self.listening.mix_into(&mut chunk.samples, now);
        self.last_loopback = Some(now);
        self.due = None;
    }

    /// No packet came for a moment: once the loopback has been quiet for [`LOOPBACK_IDLE`], app sound alone, as much
    /// as has come due since it started going out on its own (whole 10 ms steps, at most 100 ms).
    pub(crate) fn idle(&mut self, now: Instant) -> Option<AudioChunk> {
        if self
            .last_loopback
            .is_some_and(|at| now.saturating_duration_since(at) < LOOPBACK_IDLE)
        {
            return None;
        }
        if self.listening.ready(now) == 0 {
            self.due = None;
            return None;
        }
        let step = Duration::from_millis(10);
        let due = self.due.get_or_insert(now);
        let mut steps = 0;
        while *due <= now && steps < MAX_AUDIO_SAMPLES / STEP {
            *due += step;
            steps += 1;
        }
        if *due <= now {
            // Far behind (the thread was held up): start over from now rather than burst.
            *due = now + step;
        }
        if steps == 0 {
            return None;
        }
        let mut samples = vec![0.0; steps * STEP];
        self.listening.mix_into(&mut samples, now);
        Some(AudioChunk { samples })
    }
}

/// Processes whose sound is gravecord's own but plays outside what the share hears: the browser process of an
/// embedded web view (a provider's video player, an Activity). gravecord starts it, so the excluding loopback leaves
/// its tree out; a share captures each such tree on its own and mixes it in like any other app sound. Counted, since
/// web views share one browser process.
static EMBEDDED: Mutex<Vec<(u32, usize)>> = Mutex::new(Vec::new());

fn embedded() -> std::sync::MutexGuard<'static, Vec<(u32, usize)>> {
    EMBEDDED.lock().unwrap_or_else(|e| e.into_inner())
}

/// An embedded web view's browser process, heard on shares while this is held. Dropping it forgets the process
/// once no other web view holds it, so a pid the system hands to another program later is never captured.
pub struct EmbeddedProcess {
    pid: u32,
}

impl EmbeddedProcess {
    /// Records `pid`; `None` for a pid that cannot be another process (0, 1 or this one).
    pub fn register(pid: u32) -> Option<Self> {
        if pid <= 1 || pid == std::process::id() {
            return None;
        }
        let mut known = embedded();
        match known.iter_mut().find(|(known, _)| *known == pid) {
            Some((_, count)) => *count += 1,
            None => known.push((pid, 1)),
        }
        Some(Self { pid })
    }
}

impl Drop for EmbeddedProcess {
    fn drop(&mut self) {
        let mut known = embedded();
        if let Some(at) = known.iter().position(|(pid, _)| *pid == self.pid) {
            known[at].1 -= 1;
            if known[at].1 == 0 {
                known.remove(at);
            }
        }
    }
}

fn embedded_processes() -> Vec<u32> {
    let mut pids: Vec<u32> = embedded().iter().map(|(pid, _)| *pid).collect();
    for child in launched_children() {
        if !pids.contains(&child) {
            pids.push(child);
        }
    }
    pids
}

/// Programs this process started: a browser a link opened while none ran (`ShellExecuteW` makes it a child), a game
/// started from here. Process loopback counts them in this process tree, so the share's excluding capture leaves
/// their sound out, while the desktop client's whole-screen soundshare excludes only the process of its voice engine,
/// which starts none of them. Each is captured on its own like an embedded web view. On Linux a share hears
/// applications by the sound choice instead.
#[cfg(windows)]
#[allow(unsafe_code)]
fn launched_children() -> Vec<u32> {
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };
    // SAFETY: a process snapshot owned here and closed below; entries are sized as the API asks.
    unsafe {
        let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return Vec::new();
        };
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut entries = Vec::new();
        let mut found = Process32FirstW(snapshot, &mut entry).is_ok();
        while found {
            entries.push((entry.th32ProcessID, entry.th32ParentProcessID));
            found = Process32NextW(snapshot, &mut entry).is_ok();
        }
        let _ = windows::Win32::Foundation::CloseHandle(snapshot);
        children_of(std::process::id(), &entries)
    }
}

#[cfg(not(windows))]
fn launched_children() -> Vec<u32> {
    Vec::new()
}

/// The processes of `entries` (pid, parent pid) whose parent is `parent`; never `parent` itself, 0 or 1.
#[cfg_attr(not(windows), allow(dead_code))]
fn children_of(parent: u32, entries: &[(u32, u32)]) -> Vec<u32> {
    entries
        .iter()
        .filter(|(pid, of)| *of == parent && *pid != parent && *pid > 1)
        .map(|(pid, _)| *pid)
        .collect()
}

/// Captures of the embedded processes and of the programs this process started, each into a lane of its own, on a
/// thread of their own (a capture can take seconds to start). A capture that could not start is not tried again while
/// its process stays listed; one whose process is no longer listed stops.
fn follow_embedded(stop: &std::sync::atomic::AtomicBool) {
    let mut running: Vec<(u32, Option<super::audio::AudioCapture>)> = Vec::new();
    while !stop.load(Ordering::Acquire) {
        let wanted = embedded_processes();
        running.retain(|(pid, capture)| {
            wanted.contains(pid) && capture.as_ref().is_none_or(|c| !c.finished())
        });
        for pid in wanted {
            if stop.load(Ordering::Acquire) {
                break;
            }
            if running.iter().any(|(known, _)| *known == pid) {
                continue;
            }
            let mut lane = Lane::new();
            let capture = super::audio::AudioCapture::start_process(pid, move |chunk| {
                lane.push_stereo(&chunk.samples)
            })
            .ok();
            running.push((pid, capture));
        }
        let wake = Instant::now() + EMBEDDED_CHECK;
        while !stop.load(Ordering::Acquire) && Instant::now() < wake {
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

/// A running merge: the thread that hands the share its sound. Dropping it stops the thread.
pub(crate) struct Pump {
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    threads: Vec<std::thread::JoinHandle<()>>,
}

impl Drop for Pump {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        for thread in self.threads.drain(..) {
            let _ = thread.join();
        }
    }
}

/// How often the pump looks for an embedded web view that started after the share.
const EMBEDDED_CHECK: Duration = Duration::from_secs(1);

/// Starts merging app sound into the share's audio: returns the pump and the callback to give the loopback capture
/// in place of `audio`, which then receives loopback and app sound together on the pump's thread.
pub(crate) fn merge(
    mut audio: impl FnMut(AudioChunk) + Send + 'static,
) -> std::io::Result<(Pump, impl FnMut(AudioChunk) + Send + 'static)> {
    let (send, receive) = std::sync::mpsc::sync_channel::<AudioChunk>(32);
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let thread_stop = stop.clone();
    let listening = BUS.listen();
    let thread = std::thread::Builder::new()
        .name("dc-media-app-audio".into())
        .spawn(move || {
            let _audio_prio = crate::throttle::AudioPriority::acquire();
            let mut merge = Merge::new(listening);
            while !thread_stop.load(Ordering::Acquire) {
                match receive.recv_timeout(Duration::from_millis(10)) {
                    Ok(mut chunk) => {
                        merge.loopback(&mut chunk, Instant::now());
                        audio(chunk);
                    }
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                        if let Some(chunk) = merge.idle(Instant::now()) {
                            audio(chunk);
                        }
                    }
                    // The capture is gone (stopped, or it never started).
                    Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                }
            }
        })?;
    let mut pump = Pump {
        stop: stop.clone(),
        threads: vec![thread],
    };
    let embedded_stop = stop;
    pump.threads.push(
        std::thread::Builder::new()
            .name("dc-media-app-audio-embedded".into())
            .spawn(move || follow_embedded(&embedded_stop))?,
    );
    let loopback = move |chunk: AudioChunk| {
        let _ = send.try_send(chunk);
    };
    Ok((pump, loopback))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bus() -> &'static Bus {
        Box::leak(Box::new(Bus::new()))
    }

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn nothing_is_kept_while_no_share_listens() {
        let bus = bus();
        let mut lane = bus.lane();
        assert!(!lane.listening());
        lane.push_mono(0.5);
        lane.push_stereo(&[0.5; 960]);
        assert!(bus.lanes().iter().all(|lane| lane.consumer.is_empty()));
    }

    #[test]
    fn a_share_hears_each_lane_summed_into_the_loopback() {
        let bus = bus();
        let (mut video, mut message) = (bus.lane(), bus.lane());
        let listening = bus.listen();
        let now = Instant::now();
        for _ in 0..PRIME / 2 {
            video.push_mono(0.25);
        }
        message.push_stereo(&[0.125, -0.125].repeat(PRIME / 2));
        let mut loopback = vec![0.5; PRIME];
        listening.mix_into(&mut loopback, now);
        for frame in loopback.as_chunks::<2>().0 {
            assert_eq!(frame, &[0.875, 0.625]);
        }
        // Taken once: the lanes are empty after.
        let mut next = vec![0.0; STEP];
        listening.mix_into(&mut next, now);
        assert!(next.iter().all(|s| *s == 0.0));
    }

    /// A recording beside a stream: the first takes the app sound whole, the second hears none of it until the
    /// first stops, instead of each getting every other piece.
    #[test]
    fn one_listener_at_a_time_takes_the_app_sound() {
        let bus = bus();
        let mut lane = bus.lane();
        let first = bus.listen();
        let second = bus.listen();
        let now = Instant::now();
        lane.push_stereo(&[0.25; PRIME]);
        let mut a = vec![0.0; PRIME];
        first.mix_into(&mut a, now);
        let mut b = vec![0.0; PRIME];
        lane.push_stereo(&[0.25; PRIME]);
        second.mix_into(&mut b, now);
        assert!(a.iter().all(|s| *s == 0.25));
        assert!(b.iter().all(|s| *s == 0.0));
        drop(first);
        second.mix_into(&mut b, now);
        assert!(b.iter().all(|s| *s == 0.25), "the second takes over");
    }

    #[test]
    fn closed_lanes_do_not_pile_up_without_a_share() {
        let bus = bus();
        for _ in 0..10 {
            drop(bus.lane());
        }
        let _open = bus.lane();
        assert_eq!(bus.lanes().len(), 1);
    }

    /// Less than 30 ms waits for more; once it stops growing it is the end of a sound and goes out as it is.
    #[test]
    fn a_short_tail_waits_for_more_then_goes_out_clamped() {
        let bus = bus();
        let mut lane = bus.lane();
        let listening = bus.listen();
        let start = Instant::now();
        lane.push_stereo(&[0.9, 0.9]);
        let mut loopback = vec![0.5; 4];
        listening.mix_into(&mut loopback, start);
        assert_eq!(loopback, [0.5; 4]);
        let mut loopback = vec![0.5; 4];
        listening.mix_into(&mut loopback, start + ms(10));
        assert_eq!(loopback, [0.5; 4]);
        let mut loopback = vec![0.5; 4];
        listening.mix_into(&mut loopback, start + STALL);
        assert_eq!(loopback, [1.0, 1.0, 0.5, 0.5]);
    }

    /// A player writing 20 ms every 20 ms against 10 ms packets: after priming, every packet is full.
    #[test]
    fn a_bursty_player_leaves_no_holes() {
        let bus = bus();
        let mut lane = bus.lane();
        let listening = bus.listen();
        let start = Instant::now();
        let mut holes = 0;
        for tick in 0..100u64 {
            if tick % 2 == 0 {
                lane.push_stereo(&[0.25; 2 * STEP]);
            }
            let mut packet = vec![0.0; STEP];
            listening.mix_into(&mut packet, start + ms(10 * tick));
            if tick >= 2 {
                holes += packet.iter().filter(|s| **s == 0.0).count();
            }
        }
        assert_eq!(holes, 0);
    }

    #[test]
    fn a_player_ahead_of_the_share_loses_its_oldest_excess() {
        let bus = bus();
        let mut lane = bus.lane();
        let listening = bus.listen();
        let samples: Vec<f32> = (0..LANE_SAMPLES).map(|n| n as f32 / 1e6).collect();
        lane.push_stereo(&samples);
        let mut loopback = vec![0.0; STEP];
        listening.mix_into(&mut loopback, Instant::now());
        let lanes = bus.lanes();
        assert_eq!(lanes[0].consumer.slots(), BACKLOG);
        // What stays is the newest.
        assert_eq!(
            *lanes[0].consumer.peek().unwrap(),
            samples[LANE_SAMPLES - BACKLOG]
        );
    }

    #[test]
    fn a_new_share_starts_from_what_plays_now_and_a_closed_lane_goes() {
        let bus = bus();
        let mut lane = bus.lane();
        let first = bus.listen();
        lane.push_stereo(&[0.5; PRIME]);
        drop(first);
        lane.push_stereo(&[0.5; PRIME]);
        let second = bus.listen();
        let now = Instant::now();
        let mut loopback = vec![0.0; PRIME];
        second.mix_into(&mut loopback, now);
        assert!(loopback.iter().all(|s| *s == 0.0), "the old share's sound");
        lane.push_stereo(&[0.25; PRIME]);
        drop(lane);
        second.mix_into(&mut loopback, now);
        assert!(
            loopback.iter().all(|s| *s == 0.25),
            "drained before it goes"
        );
        second.mix_into(&mut loopback, now);
        assert!(bus.lanes().is_empty());
    }

    #[test]
    fn app_sound_goes_out_alone_in_real_time_only_while_the_loopback_is_silent() {
        let bus = bus();
        let mut lane = bus.lane();
        let mut merge = Merge::new(bus.listen());
        let start = Instant::now();
        // Nothing waiting: nothing to send.
        assert!(merge.idle(start).is_none());
        lane.push_stereo(&[0.25; 6 * STEP]);
        // Before any packet the loopback counts as silent: 10 ms goes out now, and 10 ms per 10 ms after.
        let alone = merge.idle(start).unwrap();
        assert_eq!(alone.samples.len(), STEP);
        assert!(alone.samples.iter().all(|s| *s == 0.25));
        assert!(merge.idle(start + ms(5)).is_none());
        assert_eq!(merge.idle(start + ms(25)).unwrap().samples.len(), 2 * STEP);
        // While packets come, app sound rides in them and never goes out on its own.
        let mut packet = AudioChunk {
            samples: vec![0.0; STEP],
        };
        merge.loopback(&mut packet, start + ms(30));
        assert_eq!(packet.samples[0], 0.25);
        assert!(merge.idle(start + ms(45)).is_none());
        // A quiet loopback hands the clock back to the app sound.
        assert_eq!(merge.idle(start + ms(60)).unwrap().samples.len(), STEP);
    }

    /// Only direct children are captured on their own: their children ride in their tree.
    #[test]
    fn programs_this_process_started_are_captured_on_their_own() {
        let entries = [
            (100, 4),
            (200, 100),
            (201, 100),
            (300, 200),
            (400, 7),
            (100, 100),
            (1, 100),
        ];
        assert_eq!(children_of(100, &entries), vec![200, 201]);
        assert!(children_of(999, &entries).is_empty());
    }

    #[cfg(windows)]
    #[test]
    fn a_started_child_process_is_found() {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let mut child = std::process::Command::new("cmd")
            .args(["/C", "ping -n 4 127.0.0.1 >NUL"])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .unwrap();
        let found = launched_children().contains(&child.id());
        let _ = child.kill();
        let _ = child.wait();
        assert!(found);
    }

    #[test]
    fn an_embedded_process_is_heard_while_a_web_view_holds_it() {
        assert!(EmbeddedProcess::register(std::process::id()).is_none());
        assert!(EmbeddedProcess::register(1).is_none());
        let first = EmbeddedProcess::register(424_242).unwrap();
        let second = EmbeddedProcess::register(424_242).unwrap();
        let count = || {
            embedded_processes()
                .iter()
                .filter(|pid| **pid == 424_242)
                .count()
        };
        assert_eq!(count(), 1);
        drop(first);
        assert_eq!(count(), 1, "the other web view still holds it");
        drop(second);
        assert_eq!(count(), 0);
    }
}
