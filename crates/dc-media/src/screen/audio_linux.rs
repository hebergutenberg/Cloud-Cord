//! System audio for a screen share on Linux, through PulseAudio's client API (PipeWire's pipewire-pulse serves it):
//! one monitor stream per application playback stream (`pa_stream_set_monitor_stream`), mixed. The ScreenCast portal
//! grants video only, so audio is taken per application instead of per window: for a shared application only its
//! process tree, for a screen every application but this one, so the call never comes back as an echo. Never a
//! microphone and never a whole output's monitor. Adapted from Serein's `screen/audio_linux.rs`
//! (`crates/discord-voice`, MIT OR Apache-2.0), without its encryption epochs and with the process-tree target.
#![allow(unsafe_code)] // The PulseAudio C boundary, owned by one worker thread; no callback outlives its owner.

use super::audio::{AudioChunk, AudioSelection, MAX_AUDIO_SAMPLES};
use libpulse_sys as pulse;
use std::{
    cell::Cell,
    collections::VecDeque,
    ffi::{CStr, CString, c_void},
    ptr::{null, null_mut},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

const UNAVAILABLE: &str = "Application audio needs PulseAudio or PipeWire's pulse server";
const MAX_INPUTS: usize = 32;
const MAX_LISTED: usize = 256;
/// 10 ms of 48 kHz stereo.
const FRAME_SAMPLES: usize = 960;
const TICK: Duration = Duration::from_millis(10);
/// How long one application's monitor may take to connect: playback indices are recycled as applications restart
/// their streams, so an attach can name one already gone, and is retried from a fresh listing.
const CONNECT: Duration = Duration::from_secs(1);
/// How often the playback streams are listed again, to pick up applications that start playing.
const LISTING: Duration = Duration::from_millis(500);
const TIMEOUT: Duration = Duration::from_secs(3);

/// Whose playback a capture takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Target {
    /// Every application but this one.
    AllButOwn,
    /// One process and its children (a browser plays from a child process).
    Tree(u32),
    /// The applications of the current [`super::audio::audio_selection`], read again at each listing.
    Selected,
}

/// The capture thread; dropping it stops and joins it.
pub(super) struct Running {
    thread: Option<JoinHandle<()>>,
    stop: Arc<AtomicBool>,
    finished: Arc<AtomicBool>,
}

impl Running {
    pub(super) fn start(
        on_chunk: Box<dyn FnMut(AudioChunk) + Send>,
        target: Target,
    ) -> crate::Result<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let finished = Arc::new(AtomicBool::new(false));
        let (worker_stop, worker_finished) = (stop.clone(), finished.clone());
        let (started_send, started) = std::sync::mpsc::sync_channel(1);
        let thread = std::thread::Builder::new()
            .name("dc-media-screen-audio".into())
            .spawn(move || {
                let mut on_chunk = on_chunk;
                if let Err(error) = run(&mut on_chunk, target, &worker_stop, &started_send) {
                    let _ = started_send.try_send(Err(error));
                    tracing::warn!("screen share audio stopped: {error}");
                }
                worker_finished.store(true, Ordering::Release);
            })
            .map_err(|_| crate::Error::unavailable(UNAVAILABLE))?;
        let running = Self {
            thread: Some(thread),
            stop,
            finished,
        };
        // The server connection is the only part that can fail at once; wait for it so a missing server is refused here.
        match started.recv_timeout(TIMEOUT + Duration::from_secs(1)) {
            Ok(Ok(())) => Ok(running),
            Ok(Err(error)) => Err(crate::Error::unavailable(error)),
            Err(_) => Err(crate::Error::unavailable(UNAVAILABLE)),
        }
    }

    pub(super) fn finished(&self) -> bool {
        self.finished.load(Ordering::Acquire)
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// This process, by pid and executable name: the name also covers Flatpak, whose sandbox has its own pid namespace.
#[derive(Clone)]
struct Own {
    pid: u32,
    binary: String,
}

impl Own {
    fn current() -> Result<Self, &'static str> {
        let path = std::env::current_exe().map_err(|_| UNAVAILABLE)?;
        let binary = path
            .file_name()
            .and_then(|v| v.to_str())
            .filter(|v| v.len() <= 256)
            .ok_or(UNAVAILABLE)?;
        Ok(Self {
            pid: std::process::id(),
            binary: binary.to_owned(),
        })
    }
}

/// Whether a playback stream may be taken: an identifiable application, never this one, and for a [`Target::Tree`]
/// only that process or one of its descendants.
fn allowed(
    own: &Own,
    target: Target,
    selection: &AudioSelection,
    pid: Option<&str>,
    binary: Option<&str>,
    parent: impl Fn(u32) -> Option<u32>,
) -> Option<u32> {
    let pid = pid
        .filter(|v| v.len() <= 10)
        .and_then(|v| v.parse::<u32>().ok())
        .filter(|&pid| pid > 1)?;
    let binary = binary.filter(|v| !v.is_empty() && v.len() <= 256)?;
    if pid == own.pid || binary.eq_ignore_ascii_case(&own.binary) || descends(pid, own.pid, &parent)
    {
        return None;
    }
    match target {
        Target::AllButOwn => Some(pid),
        Target::Tree(root) => (pid == root || descends(pid, root, &parent)).then_some(pid),
        Target::Selected => selection.takes(binary).then_some(pid),
    }
}

/// Whether `pid` is a descendant of `root`, by walking at most 64 parents.
fn descends(pid: u32, root: u32, parent: &impl Fn(u32) -> Option<u32>) -> bool {
    let mut current = pid;
    for _ in 0..64 {
        match parent(current) {
            Some(next) if next == root => return true,
            Some(next) if next > 1 && next != current => current = next,
            _ => return false,
        }
    }
    false
}

/// The parent pid from `/proc/<pid>/stat` (the field after the parenthesised name, which may itself hold spaces).
fn proc_parent(pid: u32) -> Option<u32> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    stat.rsplit_once(')')?
        .1
        .split_whitespace()
        .nth(1)?
        .parse()
        .ok()
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Input {
    index: u32,
    client: u32,
    sink: u32,
    pid: u32,
    monitor: Option<CString>,
}

fn property<'a>(info: &'a pulse::pa_sink_input_info, key: &CStr) -> Option<&'a str> {
    let mut data = null();
    let mut size = 0;
    // SAFETY: the callback's info and proplist live until this returns; the length Pulse gives is checked before the
    // borrowed slice is made.
    unsafe {
        if info.proplist.is_null()
            || pulse::pa_proplist_get(info.proplist, key.as_ptr(), &mut data, &mut size) < 0
            || data.is_null()
            || size == 0
            || size > 257
        {
            return None;
        }
        std::str::from_utf8(std::slice::from_raw_parts(data.cast::<u8>(), size).strip_suffix(&[0])?)
            .ok()
    }
}

fn input(
    info: &pulse::pa_sink_input_info,
    own: &Own,
    target: Target,
    selection: &AudioSelection,
) -> Option<Input> {
    if info.index == pulse::PA_INVALID_INDEX
        || info.sink == pulse::PA_INVALID_INDEX
        || info.client == pulse::PA_INVALID_INDEX
    {
        return None;
    }
    let pid = allowed(
        own,
        target,
        selection,
        property(info, c"application.process.id"),
        property(info, c"application.process.binary"),
        proc_parent,
    )?;
    Some(Input {
        index: info.index,
        client: info.client,
        sink: info.sink,
        pid,
        monitor: None,
    })
}

struct Listing {
    own: Own,
    target: Target,
    selection: AudioSelection,
    inputs: Vec<Input>,
    monitors: Vec<(u32, CString)>,
    seen_inputs: usize,
    seen_sinks: usize,
    inputs_done: bool,
    sinks_done: bool,
    failed: bool,
}

struct Enumeration {
    inputs: *mut pulse::pa_operation,
    sinks: *mut pulse::pa_operation,
    listing: Box<Listing>,
    started: Instant,
}

impl Enumeration {
    fn start(native: &Native, own: &Own, target: Target) -> Result<Self, &'static str> {
        let mut listing = Box::new(Listing {
            own: own.clone(),
            target,
            selection: super::audio::audio_selection(),
            inputs: Vec::with_capacity(MAX_INPUTS),
            monitors: Vec::with_capacity(MAX_INPUTS),
            seen_inputs: 0,
            seen_sinks: 0,
            inputs_done: false,
            sinks_done: false,
            failed: false,
        });
        // SAFETY: the boxed listing lives until Drop cancels both operations; callbacks run only during this
        // worker's mainloop dispatch.
        let inputs = unsafe {
            pulse::pa_context_get_sink_input_info_list(
                native.context,
                Some(listed_input),
                (&mut *listing as *mut Listing).cast(),
            )
        };
        if inputs.is_null() {
            return Err(UNAVAILABLE);
        }
        // SAFETY: as above.
        let sinks = unsafe {
            pulse::pa_context_get_sink_info_list(
                native.context,
                Some(listed_sink),
                (&mut *listing as *mut Listing).cast(),
            )
        };
        if sinks.is_null() {
            // SAFETY: the operation made above, cancelled before the listing goes.
            unsafe {
                pulse::pa_operation_cancel(inputs);
                pulse::pa_operation_unref(inputs);
            }
            return Err(UNAVAILABLE);
        }
        Ok(Self {
            inputs,
            sinks,
            listing,
            started: Instant::now(),
        })
    }

    fn take(&mut self) -> Result<Option<Vec<Input>>, &'static str> {
        let listing = &mut self.listing;
        if listing.failed || self.started.elapsed() > TIMEOUT {
            return Err(UNAVAILABLE);
        }
        if !listing.inputs_done || !listing.sinks_done {
            return Ok(None);
        }
        for input in &mut listing.inputs {
            input.monitor = listing
                .monitors
                .iter()
                .find_map(|(sink, monitor)| (*sink == input.sink).then(|| monitor.clone()));
        }
        // A stream on a sink without a monitor cannot be taken; it is left out, not the share.
        listing.inputs.retain(|input| input.monitor.is_some());
        Ok(Some(std::mem::take(&mut listing.inputs)))
    }
}

impl Drop for Enumeration {
    fn drop(&mut self) {
        // SAFETY: cancelling both operations prevents callbacks after the listing is freed.
        unsafe {
            pulse::pa_operation_cancel(self.inputs);
            pulse::pa_operation_unref(self.inputs);
            pulse::pa_operation_cancel(self.sinks);
            pulse::pa_operation_unref(self.sinks);
        }
    }
}

extern "C" fn listed_input(
    _: *mut pulse::pa_context,
    info: *const pulse::pa_sink_input_info,
    eol: i32,
    data: *mut c_void,
) {
    // SAFETY: registered with Enumeration's boxed listing, cancelled before it is freed.
    let result = unsafe { &mut *data.cast::<Listing>() };
    if eol != 0 {
        result.failed |= eol < 0;
        result.inputs.sort_by_key(|v| v.index);
        result.inputs_done = true;
        return;
    }
    result.seen_inputs = result.seen_inputs.saturating_add(1);
    if result.seen_inputs > MAX_LISTED || info.is_null() {
        result.failed = true;
        return;
    }
    // SAFETY: Pulse keeps info valid for this callback.
    if let Some(input) = input(
        unsafe { &*info },
        &result.own,
        result.target,
        &result.selection,
    ) && result.inputs.len() < MAX_INPUTS
    {
        result.inputs.push(input);
    }
}

extern "C" fn listed_sink(
    _: *mut pulse::pa_context,
    info: *const pulse::pa_sink_info,
    eol: i32,
    data: *mut c_void,
) {
    // SAFETY: registered with Enumeration's boxed listing, cancelled before it is freed.
    let result = unsafe { &mut *data.cast::<Listing>() };
    if eol != 0 {
        result.failed |= eol < 0;
        result.sinks_done = true;
        return;
    }
    result.seen_sinks = result.seen_sinks.saturating_add(1);
    if result.seen_sinks > MAX_LISTED || info.is_null() {
        result.failed = true;
        return;
    }
    // SAFETY: Pulse owns the sink info for this callback; the monitor name is copied, since connecting uses it later.
    let info = unsafe { &*info };
    if info.index == pulse::PA_INVALID_INDEX || info.monitor_source_name.is_null() {
        return;
    }
    // SAFETY: checked non-null above; a C string Pulse owns for this callback.
    let monitor = unsafe { CStr::from_ptr(info.monitor_source_name) };
    if !monitor.to_bytes().is_empty()
        && monitor.to_bytes().len() <= 256
        && result.monitors.len() < MAX_LISTED
    {
        result.monitors.push((info.index, monitor.to_owned()));
    }
}

#[derive(Default)]
struct Events {
    revision: Cell<u64>,
    subscribed: Cell<Option<bool>>,
}

struct Native {
    mainloop: *mut pulse::pa_mainloop,
    context: *mut pulse::pa_context,
    subscription: *mut pulse::pa_operation,
    events: Box<Events>,
}

impl Native {
    fn new() -> Result<Self, &'static str> {
        // SAFETY: every handle is owned by this worker; Drop releases partially built ones too. No daemon is spawned.
        unsafe {
            let mut native = Self {
                mainloop: pulse::pa_mainloop_new(),
                context: null_mut(),
                subscription: null_mut(),
                events: Box::default(),
            };
            if native.mainloop.is_null() {
                return Err(UNAVAILABLE);
            }
            native.context = pulse::pa_context_new(
                pulse::pa_mainloop_get_api(native.mainloop),
                c"gravecord screen audio".as_ptr(),
            );
            if native.context.is_null()
                || pulse::pa_context_connect(
                    native.context,
                    null(),
                    pulse::PA_CONTEXT_NOAUTOSPAWN,
                    null(),
                ) < 0
            {
                return Err(UNAVAILABLE);
            }
            pulse::pa_context_set_subscribe_callback(
                native.context,
                Some(changed),
                (&mut *native.events as *mut Events).cast(),
            );
            Ok(native)
        }
    }

    /// Dispatches for at most `timeout_ms` milliseconds (`pa_mainloop_prepare` takes microseconds).
    fn poll(&mut self, timeout_ms: i32) -> Result<pulse::pa_context_state_t, &'static str> {
        let timeout_us = timeout_ms.saturating_mul(1000);
        // SAFETY: the mainloop and context stay valid; only this call dispatches callbacks.
        unsafe {
            if pulse::pa_mainloop_prepare(self.mainloop, timeout_us) < 0
                || pulse::pa_mainloop_poll(self.mainloop) < 0
                || pulse::pa_mainloop_dispatch(self.mainloop) < 0
            {
                return Err(UNAVAILABLE);
            }
            Ok(pulse::pa_context_get_state(self.context))
        }
    }

    fn subscribe(&mut self) -> Result<(), &'static str> {
        if self.subscription.is_null() {
            // SAFETY: the boxed events are detached and the operation cancelled in Drop before they are freed.
            self.subscription = unsafe {
                pulse::pa_context_subscribe(
                    self.context,
                    pulse::PA_SUBSCRIPTION_MASK_SINK_INPUT,
                    Some(subscribed),
                    (&mut *self.events as *mut Events).cast(),
                )
            };
            if self.subscription.is_null() {
                return Err(UNAVAILABLE);
            }
        }
        Ok(())
    }
}

impl Drop for Native {
    fn drop(&mut self) {
        // SAFETY: streams and listings are dropped first; callbacks are detached before their data, the mainloop last.
        unsafe {
            if !self.subscription.is_null() {
                pulse::pa_operation_cancel(self.subscription);
                pulse::pa_operation_unref(self.subscription);
            }
            if !self.context.is_null() {
                pulse::pa_context_set_subscribe_callback(self.context, None, null_mut());
                pulse::pa_context_disconnect(self.context);
                pulse::pa_context_unref(self.context);
            }
            if !self.mainloop.is_null() {
                pulse::pa_mainloop_free(self.mainloop);
            }
        }
    }
}

extern "C" fn changed(
    _: *mut pulse::pa_context,
    _: pulse::pa_subscription_event_type_t,
    _: u32,
    data: *mut c_void,
) {
    // SAFETY: Native owns these events and detaches the callback before Drop.
    let events = unsafe { &*data.cast::<Events>() };
    events.revision.set(events.revision.get().wrapping_add(1));
}

extern "C" fn subscribed(_: *mut pulse::pa_context, ok: i32, data: *mut c_void) {
    // SAFETY: Native owns these events and cancels the operation before Drop.
    unsafe { &*data.cast::<Events>() }
        .subscribed
        .set(Some(ok != 0));
}

/// One application stream's monitor.
struct Monitor {
    stream: *mut pulse::pa_stream,
    pending: Pending,
    input: Input,
    started: Instant,
    /// A later listing still showed the same application at this index, so it was not recycled under the monitor.
    verified: bool,
}

impl Monitor {
    fn start(native: &Native, input: Input) -> Result<Self, &'static str> {
        let Some(source) = input.monitor.clone() else {
            return Err(UNAVAILABLE);
        };
        let spec = pulse::pa_sample_spec {
            format: pulse::PA_SAMPLE_FLOAT32LE,
            channels: 2,
            rate: 48_000,
        };
        // SAFETY: Pulse copies the spec; Native outlives the stream, which Monitor owns from here on every path.
        let stream = unsafe {
            pulse::pa_stream_new(
                native.context,
                c"gravecord screen share audio".as_ptr(),
                &spec,
                null(),
            )
        };
        if stream.is_null() {
            return Err(UNAVAILABLE);
        }
        let monitor = Self {
            stream,
            pending: Pending::default(),
            input,
            started: Instant::now(),
            verified: false,
        };
        let attr = pulse::pa_buffer_attr {
            maxlength: (MAX_AUDIO_SAMPLES * 4) as u32,
            fragsize: (FRAME_SAMPLES * 4) as u32,
            tlength: u32::MAX,
            prebuf: u32::MAX,
            minreq: u32::MAX,
        };
        // The one playback stream on its sink's monitor; DONT_MOVE forbids a fallback to a microphone or another
        // monitor. SAFETY: an unconnected stream; the monitor stream is set before connecting.
        unsafe {
            if pulse::pa_stream_set_monitor_stream(stream, monitor.input.index) < 0
                || pulse::pa_stream_connect_record(
                    stream,
                    source.as_ptr(),
                    &attr,
                    pulse::PA_STREAM_DONT_MOVE | pulse::PA_STREAM_ADJUST_LATENCY,
                ) < 0
            {
                return Err(UNAVAILABLE);
            }
        }
        Ok(monitor)
    }

    fn state(&self) -> pulse::pa_stream_state_t {
        // SAFETY: a live stream this owns.
        unsafe { pulse::pa_stream_get_state(self.stream) }
    }

    fn read(&mut self) -> Result<(), &'static str> {
        // SAFETY: a ready stream; peeked memory is borrowed until the next drop, and lengths are checked first.
        unsafe {
            if pulse::pa_stream_get_monitor_stream(self.stream) != self.input.index {
                return Err(UNAVAILABLE);
            }
            for _ in 0..4 {
                let mut data = null();
                let mut size = 0;
                if pulse::pa_stream_peek(self.stream, &mut data, &mut size) < 0 {
                    return Err(UNAVAILABLE);
                }
                if size == 0 {
                    break;
                }
                if size > MAX_AUDIO_SAMPLES * 4 || !size.is_multiple_of(8) {
                    return Err(UNAVAILABLE);
                }
                if data.is_null() {
                    self.pending.hole(size / 4);
                } else {
                    self.pending
                        .push(std::slice::from_raw_parts(data.cast::<u8>(), size));
                }
                if pulse::pa_stream_drop(self.stream) < 0 {
                    return Err(UNAVAILABLE);
                }
            }
            Ok(())
        }
    }
}

impl Drop for Monitor {
    fn drop(&mut self) {
        // SAFETY: a stream this owns; the context outlives it.
        unsafe {
            pulse::pa_stream_disconnect(self.stream);
            pulse::pa_stream_unref(self.stream);
        }
    }
}

/// One stream's samples waiting to be mixed, at most 100 ms.
#[derive(Default)]
struct Pending {
    samples: VecDeque<f32>,
}

impl Pending {
    fn make_room(&mut self, samples: usize) {
        let excess = (self.samples.len() + samples).saturating_sub(MAX_AUDIO_SAMPLES);
        self.samples.drain(..excess.min(self.samples.len()));
    }

    fn hole(&mut self, samples: usize) {
        let samples = samples.min(MAX_AUDIO_SAMPLES);
        self.make_room(samples);
        self.samples.extend(std::iter::repeat_n(0.0, samples));
    }

    fn push(&mut self, bytes: &[u8]) {
        let bytes = &bytes[bytes.len().saturating_sub(MAX_AUDIO_SAMPLES * 4)..];
        self.make_room(bytes.len() / 4);
        self.samples
            .extend(bytes.as_chunks::<4>().0.iter().map(|b| {
                let value = f32::from_le_bytes(*b);
                if value.is_finite() {
                    value.clamp(-1.0, 1.0)
                } else {
                    0.0
                }
            }));
    }

    fn mix(&mut self, output: &mut [f32; FRAME_SAMPLES]) {
        for out in output {
            *out += self.samples.pop_front().unwrap_or(0.0);
        }
    }
}

fn run(
    on_chunk: &mut Box<dyn FnMut(AudioChunk) + Send>,
    target: Target,
    stop: &AtomicBool,
    started_send: &std::sync::mpsc::SyncSender<Result<(), &'static str>>,
) -> Result<(), &'static str> {
    let own = Own::current()?;
    let mut native = Native::new()?;
    let mut listing: Option<Enumeration> = None;
    let mut monitors: Vec<Monitor> = Vec::new();
    // Streams whose monitor was refused: their sound is left out, not the share.
    let mut excluded: Vec<Input> = Vec::new();
    let mut revision = native.events.revision.get();
    let started = Instant::now();
    let mut connected = false;
    let mut next_listing = started;
    let mut last_tick = started;
    while !stop.load(Ordering::Acquire) {
        // A fixed cadence: a late tick catches up one frame per pass, a stall of 100 ms or more drops what queued.
        let timeout_ms = if monitors.iter().any(|monitor| monitor.verified) {
            TICK.saturating_sub(last_tick.elapsed())
                .as_micros()
                .div_ceil(1000) as i32
        } else {
            10
        };
        match native.poll(timeout_ms)? {
            pulse::PA_CONTEXT_READY => {}
            pulse::PA_CONTEXT_FAILED | pulse::PA_CONTEXT_TERMINATED => return Err(UNAVAILABLE),
            _ if started.elapsed() > TIMEOUT => return Err(UNAVAILABLE),
            _ => continue,
        }
        native.subscribe()?;
        match native.events.subscribed.get() {
            Some(true) => {}
            Some(false) => return Err(UNAVAILABLE),
            None if started.elapsed() > TIMEOUT => return Err(UNAVAILABLE),
            None => continue,
        }
        if !std::mem::replace(&mut connected, true) {
            let _ = started_send.try_send(Ok(()));
        }
        // A change only brings the next listing forward; it never tears a running monitor down.
        let current = native.events.revision.get();
        if current != revision {
            revision = current;
            next_listing = Instant::now();
        }
        if let Some(request) = listing.as_mut()
            && let Some(inputs) = request.take()?
        {
            listing = None;
            let inputs: Vec<Input> = inputs
                .into_iter()
                .filter(|input| !excluded.contains(input))
                .collect();
            // Applications that stopped, and indices that now belong to another.
            monitors.retain(|monitor| inputs.contains(&monitor.input));
            for monitor in &mut monitors {
                if !monitor.verified && monitor.state() == pulse::PA_STREAM_READY {
                    monitor.verified = true;
                }
            }
            for input in inputs {
                if monitors.len() >= MAX_INPUTS
                    || monitors.iter().any(|monitor| monitor.input == input)
                {
                    continue;
                }
                match Monitor::start(&native, input.clone()) {
                    Ok(monitor) => monitors.push(monitor),
                    Err(_) => {
                        if excluded.len() < MAX_INPUTS && !excluded.contains(&input) {
                            excluded.push(input);
                        }
                    }
                }
            }
        }
        // A monitor that failed or never connected named an index its application already replaced: retry from the
        // next listing.
        let before = monitors.len();
        monitors.retain(|monitor| {
            let state = monitor.state();
            !matches!(state, pulse::PA_STREAM_FAILED | pulse::PA_STREAM_TERMINATED)
                && (state == pulse::PA_STREAM_READY || monitor.started.elapsed() <= CONNECT)
        });
        if monitors.len() != before {
            next_listing = Instant::now();
        }
        if listing.is_none() && Instant::now() >= next_listing {
            listing = Some(Enumeration::start(&native, &own, target)?);
            next_listing = Instant::now() + LISTING;
        }
        if !monitors.iter().any(|monitor| monitor.verified) || last_tick.elapsed() < TICK {
            continue;
        }
        let stalled = last_tick.elapsed() >= Duration::from_millis(100);
        last_tick = if stalled {
            Instant::now()
        } else {
            last_tick + TICK
        };
        let mut mixed = [0.0; FRAME_SAMPLES];
        monitors.retain_mut(|monitor| {
            if !monitor.verified || monitor.state() != pulse::PA_STREAM_READY {
                return true;
            }
            if monitor.read().is_err() {
                next_listing = Instant::now();
                return false;
            }
            if stalled {
                monitor.pending.samples.clear();
            }
            monitor.pending.mix(&mut mixed);
            true
        });
        if !stop.load(Ordering::Acquire) {
            on_chunk(AudioChunk {
                samples: mixed.into_iter().map(|v| v.clamp(-1.0, 1.0)).collect(),
            });
        }
    }
    Ok(())
}

/// An application playing sound now, as the Applications tab lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Application {
    /// The top process of the application (a browser's main process, not the child that plays).
    pub pid: u32,
    /// The executable its stream names, which an [`AudioSelection`] lists.
    pub binary: String,
    pub name: String,
    /// The freedesktop icon name its stream gives, if any.
    pub icon: Option<String>,
}

struct Roster {
    own: Own,
    found: Vec<Application>,
    seen: usize,
    done: bool,
    failed: bool,
}

/// The applications playing sound, but never this one, through a short-lived connection; empty when there is no pulse
/// server. Bounded by [`TIMEOUT`].
pub(super) fn applications() -> Vec<Application> {
    let Ok(own) = Own::current() else {
        return Vec::new();
    };
    let Ok(mut native) = Native::new() else {
        return Vec::new();
    };
    let started = Instant::now();
    let mut roster = Box::new(Roster {
        own,
        found: Vec::new(),
        seen: 0,
        done: false,
        failed: false,
    });
    let mut operation: *mut pulse::pa_operation = null_mut();
    while started.elapsed() < TIMEOUT && !roster.done && !roster.failed {
        match native.poll(20) {
            Ok(pulse::PA_CONTEXT_READY) => {}
            Ok(pulse::PA_CONTEXT_FAILED | pulse::PA_CONTEXT_TERMINATED) | Err(_) => break,
            Ok(_) => continue,
        }
        if operation.is_null() {
            // SAFETY: the boxed roster outlives the operation, which is cancelled below before it is freed.
            operation = unsafe {
                pulse::pa_context_get_sink_input_info_list(
                    native.context,
                    Some(listed_application),
                    (&mut *roster as *mut Roster).cast(),
                )
            };
            if operation.is_null() {
                break;
            }
        }
    }
    if !operation.is_null() {
        // SAFETY: an operation made above; cancelling stops its callback before the roster is freed.
        unsafe {
            pulse::pa_operation_cancel(operation);
            pulse::pa_operation_unref(operation);
        }
    }
    if !roster.done {
        return Vec::new();
    }
    let mut found = std::mem::take(&mut roster.found);
    found.sort_by_key(|application| application.name.to_lowercase());
    found
}

extern "C" fn listed_application(
    _: *mut pulse::pa_context,
    info: *const pulse::pa_sink_input_info,
    eol: i32,
    data: *mut c_void,
) {
    // SAFETY: registered with the boxed roster of `applications`, cancelled before it is freed.
    let roster = unsafe { &mut *data.cast::<Roster>() };
    if eol != 0 {
        roster.failed |= eol < 0;
        roster.done = true;
        return;
    }
    roster.seen = roster.seen.saturating_add(1);
    if roster.seen > MAX_LISTED || info.is_null() {
        roster.failed = true;
        return;
    }
    // SAFETY: Pulse keeps info valid for this callback.
    let info = unsafe { &*info };
    let Some(binary) = property(info, c"application.process.binary").map(str::to_owned) else {
        return;
    };
    let Some(pid) = allowed(
        &roster.own,
        Target::AllButOwn,
        &AudioSelection::default(),
        property(info, c"application.process.id"),
        property(info, c"application.process.binary"),
        proc_parent,
    ) else {
        return;
    };
    let pid = top_process(pid, proc_parent, proc_binary);
    let name = property(info, c"application.name")
        .or_else(|| property(info, c"application.process.binary"))
        .filter(|name| !name.trim().is_empty())
        .map(str::to_owned);
    let Some(name) = name else {
        return;
    };
    if roster
        .found
        .iter()
        .any(|known| known.pid == pid || known.binary.eq_ignore_ascii_case(&binary))
        || roster.found.len() >= MAX_INPUTS
    {
        return;
    }
    roster.found.push(Application {
        pid,
        binary,
        name,
        icon: property(info, c"application.icon_name")
            .filter(|icon| !icon.is_empty() && !icon.contains('/'))
            .map(str::to_owned),
    });
}

/// The highest ancestor running the same executable: a browser plays from a child, and its tree is what is shared.
fn top_process(
    pid: u32,
    parent: impl Fn(u32) -> Option<u32>,
    binary: impl Fn(u32) -> Option<String>,
) -> u32 {
    let Some(name) = binary(pid) else {
        return pid;
    };
    let mut top = pid;
    for _ in 0..64 {
        match parent(top) {
            Some(next) if next > 1 && next != top && binary(next).as_deref() == Some(&name) => {
                top = next
            }
            _ => break,
        }
    }
    top
}

fn proc_binary(pid: u32) -> Option<String> {
    let exe = std::fs::read_link(format!("/proc/{pid}/exe")).ok()?;
    Some(exe.file_name()?.to_str()?.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn own() -> Own {
        Own {
            pid: 42,
            binary: "gravecord".to_owned(),
        }
    }

    /// 100 <- 101 <- 102 (102's parent is 101, whose parent is 100); 42 <- 43 is this process and its child.
    fn parent(pid: u32) -> Option<u32> {
        match pid {
            102 => Some(101),
            101 => Some(100),
            43 => Some(42),
            _ => Some(1),
        }
    }

    #[test]
    fn a_screen_takes_every_application_but_this_one_and_its_children() {
        let all = Target::AllButOwn;
        assert_eq!(
            allowed(
                &own(),
                all,
                &AudioSelection::default(),
                Some("100"),
                Some("firefox"),
                parent
            ),
            Some(100)
        );
        assert_eq!(
            allowed(
                &own(),
                all,
                &AudioSelection::default(),
                Some("42"),
                Some("anything"),
                parent
            ),
            None
        );
        assert_eq!(
            allowed(
                &own(),
                all,
                &AudioSelection::default(),
                Some("43"),
                Some("helper"),
                parent
            ),
            None
        );
        assert_eq!(
            allowed(
                &own(),
                all,
                &AudioSelection::default(),
                Some("7"),
                Some("Gravecord"),
                parent
            ),
            None,
            "by name, for Flatpak"
        );
        assert_eq!(
            allowed(
                &own(),
                all,
                &AudioSelection::default(),
                None,
                Some("firefox"),
                parent
            ),
            None,
            "unidentified"
        );
        assert_eq!(
            allowed(
                &own(),
                all,
                &AudioSelection::default(),
                Some("1"),
                Some("init"),
                parent
            ),
            None
        );
        assert_eq!(
            allowed(
                &own(),
                all,
                &AudioSelection::default(),
                Some("100"),
                None,
                parent
            ),
            None
        );
    }

    #[test]
    fn an_application_share_takes_only_its_process_tree() {
        let tree = Target::Tree(100);
        assert_eq!(
            allowed(
                &own(),
                tree,
                &AudioSelection::default(),
                Some("100"),
                Some("chrome"),
                parent
            ),
            Some(100)
        );
        assert_eq!(
            allowed(
                &own(),
                tree,
                &AudioSelection::default(),
                Some("102"),
                Some("chrome"),
                parent
            ),
            Some(102)
        );
        assert_eq!(
            allowed(
                &own(),
                tree,
                &AudioSelection::default(),
                Some("200"),
                Some("mpv"),
                parent
            ),
            None
        );
    }

    #[test]
    fn a_selection_excludes_or_includes_applications_by_executable() {
        use super::super::audio::AudioMode;
        let exclude = AudioSelection {
            mode: AudioMode::System,
            apps: vec!["Firefox".to_owned()],
        };
        let only = AudioSelection {
            mode: AudioMode::Only,
            apps: vec!["mpv".to_owned()],
        };
        let take = |selection: &AudioSelection, binary| {
            allowed(
                &own(),
                Target::Selected,
                selection,
                Some("100"),
                Some(binary),
                parent,
            )
        };
        assert_eq!(take(&exclude, "firefox"), None);
        assert_eq!(take(&exclude, "mpv"), Some(100));
        assert_eq!(take(&only, "mpv"), Some(100));
        assert_eq!(take(&only, "firefox"), None);
        assert_eq!(
            allowed(
                &own(),
                Target::Selected,
                &only,
                Some("42"),
                Some("mpv"),
                parent
            ),
            None,
            "never gravecord, whatever is chosen"
        );
    }

    #[test]
    fn the_parent_is_read_past_a_name_with_spaces_and_parentheses() {
        let pid = std::process::id();
        let parent = proc_parent(pid).expect("own parent");
        assert!(parent >= 1 && parent != pid);
    }

    #[test]
    fn an_application_is_its_highest_process_of_the_same_executable() {
        let binary = |pid: u32| match pid {
            100..=102 => Some("chrome".to_owned()),
            43 => Some("helper".to_owned()),
            _ => Some("systemd".to_owned()),
        };
        assert_eq!(top_process(102, parent, binary), 100);
        assert_eq!(top_process(43, parent, binary), 43);
    }

    #[test]
    fn pending_audio_is_bounded_and_mixed_by_sum() {
        let mut pending = Pending::default();
        pending.hole(MAX_AUDIO_SAMPLES * 2);
        assert_eq!(pending.samples.len(), MAX_AUDIO_SAMPLES);
        let mut pending = Pending::default();
        let bytes: Vec<u8> = [0.25f32, f32::NAN, 2.0, -0.5]
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        pending.push(&bytes);
        let mut out = [0.1; FRAME_SAMPLES];
        pending.mix(&mut out);
        for (got, want) in out[..5].iter().zip([0.35, 0.1, 1.1, -0.4, 0.1]) {
            assert!((got - want).abs() < 1e-6, "{got} != {want}");
        }
    }
}
