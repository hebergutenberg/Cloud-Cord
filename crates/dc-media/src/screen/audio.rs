//! System audio for a screen share: WASAPI process loopback that excludes this process tree, so the call's own sound
//! is never sent back (no echo); on Linux, per-application PulseAudio monitors (`audio_linux.rs`). Never the microphone. Adapted from Serein's `screen/audio_windows.rs`
//! (`crates/discord-voice`, MIT OR Apache-2.0); the epoch gating for encryption transitions is dropped, since this
//! crate hands chunks to a callback and has no transport.
//!
//! Chunks are 48 kHz stereo interleaved `f32`, sanitized to finite values in `[-1, 1]`.
#![allow(unsafe_code)]

use crate::{Error, Result};

pub const SAMPLE_RATE: u32 = 48_000;
pub const CHANNELS: usize = 2;
/// The most samples (both channels) one chunk may hold: 100 ms.
pub const MAX_AUDIO_SAMPLES: usize = 9_600;

/// One packet of system audio.
#[derive(Clone, Debug, PartialEq)]
pub struct AudioChunk {
    /// Interleaved stereo, 48 kHz, so `samples.len()` is even.
    pub samples: Vec<f32>,
}

/// Which applications a screen share's sound comes from, where the system can tell them apart (Linux). On Windows the
/// shared window's process decides, and this is not read.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AudioSelection {
    pub mode: AudioMode,
    /// Applications by executable name (`firefox`, `Discord`), compared without case.
    pub apps: Vec<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AudioMode {
    /// Every application but gravecord and those listed.
    #[default]
    System,
    /// Only the applications listed.
    Only,
}

impl AudioSelection {
    /// Whether the application running `binary` is heard.
    pub fn takes(&self, binary: &str) -> bool {
        let listed = self.apps.iter().any(|app| app.eq_ignore_ascii_case(binary));
        match self.mode {
            AudioMode::System => !listed,
            AudioMode::Only => listed,
        }
    }
}

static SELECTION: std::sync::Mutex<Option<AudioSelection>> = std::sync::Mutex::new(None);

/// Chooses whose sound screen shares send, including one already running (it follows within half a second).
pub fn set_audio_selection(selection: AudioSelection) {
    *SELECTION.lock().unwrap_or_else(|e| e.into_inner()) = Some(selection);
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) fn audio_selection() -> AudioSelection {
    SELECTION
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
        .unwrap_or_default()
}

/// An application playing sound now, by the executable a selection names it with.
#[derive(Clone, Debug)]
pub struct AudioApplication {
    pub binary: String,
    /// Its desktop entry's name, else the name its sound stream gives.
    pub name: String,
    /// At most 64x64, RGBA.
    pub icon: Option<crate::Picture>,
}

/// Whether this platform tells applications' sound apart, so the sound can be chosen per application.
pub const CHOOSES_APPLICATIONS: bool = cfg!(target_os = "linux");

/// The applications playing sound, but never gravecord; empty where [`CHOOSES_APPLICATIONS`] is false.
pub fn audio_applications() -> Vec<AudioApplication> {
    #[cfg(target_os = "linux")]
    {
        super::enumerate::audio_applications()
    }
    #[cfg(not(target_os = "linux"))]
    {
        Vec::new()
    }
}

/// An application that is not playing now, by executable: its desktop entry's name and icon, or `name` without one.
pub fn describe_application(binary: &str, name: &str) -> AudioApplication {
    #[cfg(target_os = "linux")]
    {
        super::enumerate::describe(binary.to_owned(), name.to_owned(), None)
    }
    #[cfg(not(target_os = "linux"))]
    {
        AudioApplication {
            binary: binary.to_owned(),
            name: name.to_owned(),
            icon: None,
        }
    }
}

/// Clamps to `[-1, 1]` and turns NaN and infinities into silence.
pub(crate) fn sanitize(samples: &mut [f32]) {
    for sample in samples {
        *sample = if sample.is_finite() {
            sample.clamp(-1.0, 1.0)
        } else {
            0.0
        };
    }
}

/// Running capture; dropping it stops the thread and joins it.
pub struct AudioCapture {
    #[cfg(windows)]
    inner: native::Running,
    #[cfg(target_os = "linux")]
    inner: super::audio_linux::Running,
}

impl AudioCapture {
    /// Starts capturing system audio, calling `on_chunk` on the capture thread. Fails when the build lacks process
    /// loopback (Windows 10 build 20348 or newer is required).
    #[cfg(windows)]
    pub fn start(on_chunk: impl FnMut(AudioChunk) + Send + 'static) -> Result<Self> {
        Ok(Self {
            inner: native::Running::start(
                Box::new(on_chunk),
                native::Mode::ExcludeOwnTree,
                native::Activation::for_mode(native::Mode::ExcludeOwnTree),
            )?,
        })
    }

    /// Starts capturing only what the process `pid` and its children play (process loopback in include mode): a
    /// game's own sound, without the call or anything else on the machine. Clips use it for a game without a stream.
    #[cfg(windows)]
    pub fn start_process(
        pid: u32,
        on_chunk: impl FnMut(AudioChunk) + Send + 'static,
    ) -> Result<Self> {
        Ok(Self {
            inner: native::Running::start(
                Box::new(on_chunk),
                native::Mode::OnlyProcessTree(pid),
                native::Activation::for_mode(native::Mode::OnlyProcessTree(pid)),
            )?,
        })
    }

    /// [`Self::start_process`] through the audioses export alone, the fallback a refused virtual device leads to.
    #[cfg(all(windows, test))]
    pub(crate) fn start_process_through_audioses(
        pid: u32,
        on_chunk: impl FnMut(AudioChunk) + Send + 'static,
    ) -> Result<Self> {
        Ok(Self {
            inner: native::Running::start(
                Box::new(on_chunk),
                native::Mode::OnlyProcessTree(pid),
                &[native::Activation::Audioses],
            )?,
        })
    }

    /// Starts capturing what the applications of the [`set_audio_selection`] choice play, never this one, each
    /// application's stream on its own (never a whole output, which would carry the call).
    #[cfg(target_os = "linux")]
    pub fn start(on_chunk: impl FnMut(AudioChunk) + Send + 'static) -> Result<Self> {
        Ok(Self {
            inner: super::audio_linux::Running::start(
                Box::new(on_chunk),
                super::audio_linux::Target::Selected,
            )?,
        })
    }

    /// Starts capturing only what the process `pid` and its children play.
    #[cfg(target_os = "linux")]
    pub fn start_process(
        pid: u32,
        on_chunk: impl FnMut(AudioChunk) + Send + 'static,
    ) -> Result<Self> {
        Ok(Self {
            inner: super::audio_linux::Running::start(
                Box::new(on_chunk),
                super::audio_linux::Target::Tree(pid),
            )?,
        })
    }

    #[cfg(not(any(windows, target_os = "linux")))]
    pub fn start_process(
        _pid: u32,
        _on_chunk: impl FnMut(AudioChunk) + Send + 'static,
    ) -> Result<Self> {
        Err(Error::Unsupported("process audio capture"))
    }

    #[cfg(not(any(windows, target_os = "linux")))]
    pub fn start(_on_chunk: impl FnMut(AudioChunk) + Send + 'static) -> Result<Self> {
        Err(Error::Unsupported("system audio capture"))
    }

    /// Whether a capture that ran has broken and is being opened again.
    pub fn failing(&self) -> bool {
        #[cfg(windows)]
        {
            self.inner.failing()
        }
        #[cfg(not(windows))]
        {
            false
        }
    }

    /// Whether the capture thread has ended (a failure, since only dropping stops it).
    pub fn finished(&self) -> bool {
        #[cfg(any(windows, target_os = "linux"))]
        {
            self.inner.finished()
        }
        #[cfg(not(any(windows, target_os = "linux")))]
        {
            true
        }
    }
}

#[cfg(windows)]
mod native {
    use super::*;
    use std::{
        mem::{ManuallyDrop, size_of},
        os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
        sync::{
            Arc,
            atomic::{AtomicBool, AtomicU32, Ordering},
            mpsc::{SyncSender, sync_channel},
        },
        time::{Duration, Instant},
    };
    use windows::{
        Win32::{
            Foundation::{
                E_ABORT, E_FAIL, E_INVALIDARG, E_NOINTERFACE, E_NOTIMPL, ERROR_TIMEOUT, HANDLE,
                WAIT_OBJECT_0, WAIT_TIMEOUT,
            },
            Media::Audio::*,
            System::{
                Com::{
                    BLOB, COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize,
                    StructuredStorage::{
                        PROPVARIANT, PROPVARIANT_0, PROPVARIANT_0_0, PROPVARIANT_0_0_0,
                    },
                },
                LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW},
                Threading::{CreateEventW, WaitForSingleObject},
                Variant::VT_BLOB,
            },
        },
        core::{HRESULT, Interface, PCSTR, Ref, implement, w},
    };

    type Callback = Box<dyn FnMut(AudioChunk) + Send>;

    pub(super) struct Running {
        thread: Option<std::thread::JoinHandle<()>>,
        stop: Arc<AtomicBool>,
        /// Failures in a row of a capture that ran, while it is opened again.
        broken: Arc<AtomicU32>,
    }

    /// Whose sound is captured.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(super) enum Mode {
        /// Everything on the machine except this process tree (Go Live: no echo of the call).
        ExcludeOwnTree,
        /// Only this process and its children.
        OnlyProcessTree(u32),
    }

    impl Running {
        pub(super) fn start(
            callback: Callback,
            mode: Mode,
            activations: &'static [Activation],
        ) -> Result<Self> {
            let stop = Arc::new(AtomicBool::new(false));
            let (started, result) = sync_channel(1);
            let thread_stop = stop.clone();
            let broken = Arc::new(AtomicU32::new(0));
            let thread_broken = broken.clone();
            let thread = std::thread::Builder::new()
                .name("dc-media-audio".into())
                .spawn(move || {
                    let _audio_prio = crate::throttle::AudioPriority::acquire();
                    let mut callback = callback;
                    let ran = run(
                        &thread_stop,
                        &mut callback,
                        started,
                        mode,
                        activations,
                        &thread_broken,
                    );
                    if ran.is_err() {
                        thread_stop.store(true, Ordering::Release);
                    }
                })
                .map_err(|_| Error::unavailable("System audio worker could not start"))?;
            let running = Self {
                thread: Some(thread),
                stop,
                broken,
            };
            // Covers one activation that never completes plus the fallbacks after it.
            match result.recv_timeout(ACTIVATION_WAIT + Duration::from_secs(3)) {
                Ok(Ok(())) => Ok(running),
                // The system's answer, such as access denied for a process it will not let be captured.
                Ok(Err(error)) => {
                    let message = error.message();
                    Err(Error::unavailable(if message.contains("0x") {
                        format!("Process loopback refused: {message}")
                    } else {
                        format!(
                            "Process loopback refused: {message} ({:#010x})",
                            error.code().0
                        )
                    }))
                }
                Err(_) => Err(Error::unavailable(
                    "System audio capture did not answer in time",
                )),
            }
        }

        pub(super) fn failing(&self) -> bool {
            self.broken.load(Ordering::Acquire) > 0
        }

        pub(super) fn finished(&self) -> bool {
            self.thread
                .as_ref()
                .is_none_or(std::thread::JoinHandle::is_finished)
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

    #[implement(IActivateAudioInterfaceCompletionHandler)]
    struct Completion {
        send: SyncSender<()>,
        // Keeps the activation blob alive even if cancellation wins the completion race.
        _params: Arc<AUDIOCLIENT_ACTIVATION_PARAMS>,
    }

    impl IActivateAudioInterfaceCompletionHandler_Impl for Completion_Impl {
        fn ActivateCompleted(
            &self,
            _: Ref<'_, IActivateAudioInterfaceAsyncOperation>,
        ) -> windows::core::Result<()> {
            let _ = self.send.try_send(());
            Ok(())
        }
    }

    pub(super) fn activation_params(mode: Mode) -> AUDIOCLIENT_ACTIVATION_PARAMS {
        let (pid, loopback) = match mode {
            Mode::ExcludeOwnTree => (
                std::process::id(),
                PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE,
            ),
            Mode::OnlyProcessTree(pid) => (pid, PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE),
        };
        AUDIOCLIENT_ACTIVATION_PARAMS {
            ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
            Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
                ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
                    TargetProcessId: pid,
                    ProcessLoopbackMode: loopback,
                },
            },
        }
    }

    /// What a capture that never ran answers its starter: running, or why the system refused it.
    type Started = SyncSender<windows::core::Result<()>>;

    fn run(
        stop: &AtomicBool,
        callback: &mut Callback,
        started: Started,
        mode: Mode,
        activations: &[Activation],
        broken: &AtomicU32,
    ) -> windows::core::Result<()> {
        // This dedicated thread initializes and releases all COM objects in one MTA.
        // SAFETY: balanced with CoUninitialize below.
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok()? };
        let mut started = Some(started);
        let result = keep_capturing(stop, &mut started, mode, RESTART_DELAY, broken, |started| {
            capture(stop, callback, started, mode, activations, broken)
        });
        if let (Err(error), Some(started)) = (&result, started.take()) {
            let _ = started.try_send(Err(error.clone()));
        }
        // SAFETY: matches the CoInitializeEx above, after every COM object of `capture` was dropped.
        unsafe { CoUninitialize() };
        result
    }

    /// Runs `capture` until `stop`. A capture that never started is refused to the caller (`started` still holds
    /// its answer); one that ran and broke (the output device changed or went away, a packet out of bounds) opens
    /// again after `delay`, as the native engine retries a soundshare that failed (`willRetry` of
    /// `handleSoundshareFailed`, module 31595). `broken` counts the failures in a row; `capture` clears it once it
    /// runs.
    fn keep_capturing<T>(
        stop: &AtomicBool,
        started: &mut Option<T>,
        mode: Mode,
        delay: Duration,
        broken: &AtomicU32,
        mut capture: impl FnMut(&mut Option<T>) -> windows::core::Result<()>,
    ) -> windows::core::Result<()> {
        while !stop.load(Ordering::Acquire) {
            match capture(started) {
                Ok(()) => {}
                Err(error) if started.is_some() => return Err(error),
                Err(_) if stop.load(Ordering::Acquire) => break,
                Err(error) => {
                    if broken.fetch_add(1, Ordering::AcqRel) == 0 {
                        tracing::warn!(%error, ?mode, "system audio capture broke; opening it again");
                    }
                    wait_unless_stopped(stop, delay);
                }
            }
        }
        Ok(())
    }

    /// How long a broken capture waits before it opens again.
    const RESTART_DELAY: Duration = Duration::from_millis(500);

    fn wait_unless_stopped(stop: &AtomicBool, delay: Duration) {
        let until = Instant::now() + delay;
        while !stop.load(Ordering::Acquire) && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// How a process loopback client is obtained, in the order the native engine tries them for a process tree
    /// (`discord_voice.node`, `loopback_controller`): the documented virtual device first, then the older audioses
    /// export when that activation is refused.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(super) enum Activation {
        /// `ActivateAudioInterfaceAsync` on `VAD\Process_Loopback`.
        Virtual,
        /// audioses ordinal 3 (`ActivateApplicationLoopbackFromPid`), present when ordinal 7 is.
        Audioses,
    }

    impl Activation {
        /// Whose sound each activation can capture: the audioses export takes only a process tree.
        pub(super) fn for_mode(mode: Mode) -> &'static [Activation] {
            match mode {
                Mode::ExcludeOwnTree => &[Activation::Virtual],
                Mode::OnlyProcessTree(_) => &[Activation::Virtual, Activation::Audioses],
            }
        }
    }

    /// The stream format a client is initialized with. The native engine asks for 16-bit PCM, stereo 48 kHz, with
    /// a 10 ms buffer (`IAudioClient::Initialize` at 0x2431cb); 32-bit float with the system's buffer is what this
    /// crate asked for before, and is tried on a fresh activation when the first is refused.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(super) enum Format {
        Pcm16,
        Float,
    }

    const FORMATS: [Format; 2] = [Format::Pcm16, Format::Float];

    impl Format {
        fn wave(self) -> WAVEFORMATEX {
            let (tag, bits) = match self {
                Format::Pcm16 => (1, 16), // WAVE_FORMAT_PCM
                Format::Float => (3, 32), // WAVE_FORMAT_IEEE_FLOAT
            };
            let block = CHANNELS as u16 * bits / 8;
            WAVEFORMATEX {
                wFormatTag: tag,
                nChannels: CHANNELS as u16,
                nSamplesPerSec: SAMPLE_RATE,
                nAvgBytesPerSec: SAMPLE_RATE * u32::from(block),
                nBlockAlign: block,
                wBitsPerSample: bits,
                cbSize: 0,
            }
        }

        /// `hnsBufferDuration`, in 100 ns units.
        fn buffer(self) -> i64 {
            match self {
                Format::Pcm16 => 100_000,
                Format::Float => 0,
            }
        }

        fn label(self) -> &'static str {
            match self {
                Format::Pcm16 => "IAudioClient::Initialize (16-bit PCM, 10 ms)",
                Format::Float => "IAudioClient::Initialize (32-bit float)",
            }
        }

        fn sample_bytes(self) -> usize {
            match self {
                Format::Pcm16 => 2,
                Format::Float => 4,
            }
        }
    }

    /// Prefixes an error with the step that returned it, keeping its code.
    fn at(step: &'static str) -> impl FnOnce(windows::core::Error) -> windows::core::Error {
        move |error| refusal(error.code(), format!("{step}: {}", error.message()))
    }

    /// An error whose text ends with its code, since the system's text is localized and empty for some codes.
    fn refusal(code: HRESULT, text: impl std::fmt::Display) -> windows::core::Error {
        windows::core::Error::new(code, format!("{text} ({:#010x})", code.0))
    }

    /// How long the asynchronous activation may take before it counts as refused.
    const ACTIVATION_WAIT: Duration = Duration::from_secs(3);
    /// Pause before every opening is tried once more, when all of them were refused quickly: the audio service may
    /// not have the target's sessions ready yet.
    const RETRY_DELAY: Duration = Duration::from_millis(300);
    /// A round of openings that took longer than this is not repeated.
    const QUICK_ROUND: Duration = Duration::from_secs(1);

    struct Opened<C> {
        client: C,
        activation: Activation,
        format: Format,
        frames: u32,
        /// The refusals before this opening, `; `-separated; empty when the first one ran.
        refused: String,
    }

    /// Tries `activations` in order, each with every format on its own fresh activation, and a second round after
    /// `delay` when the first was refused within [`QUICK_ROUND`]. An activation that is refused skips its remaining
    /// formats. The error carries the first refusal's code and every distinct refusal, each named by its step.
    fn first_opening<C>(
        stop: &AtomicBool,
        activations: &[Activation],
        delay: Duration,
        mut activate: impl FnMut(Activation) -> windows::core::Result<C>,
        mut initialize: impl FnMut(&C, Format) -> windows::core::Result<u32>,
    ) -> windows::core::Result<Opened<C>> {
        let mut refusals: Vec<windows::core::Error> = Vec::new();
        for round in 0..2 {
            if round > 0 {
                wait_unless_stopped(stop, delay);
            }
            let began = Instant::now();
            'activations: for &activation in activations {
                for format in FORMATS {
                    if stop.load(Ordering::Acquire) {
                        return Err(refusal(E_ABORT, "stopped"));
                    }
                    let client = match activate(activation) {
                        Ok(client) => client,
                        Err(error) => {
                            refusals.push(error);
                            continue 'activations;
                        }
                    };
                    match initialize(&client, format) {
                        Ok(frames) => {
                            return Ok(Opened {
                                client,
                                activation,
                                format,
                                frames,
                                refused: distinct(&refusals),
                            });
                        }
                        Err(error) => refusals.push(error),
                    }
                }
            }
            if began.elapsed() > QUICK_ROUND {
                break;
            }
        }
        let code = refusals.first().map_or(E_FAIL, windows::core::Error::code);
        Err(windows::core::Error::new(code, distinct(&refusals)))
    }

    /// Each distinct refusal's text, in order, `; `-separated.
    fn distinct(refusals: &[windows::core::Error]) -> String {
        let mut seen: Vec<String> = Vec::new();
        for refusal in refusals {
            let message = refusal.message();
            if !seen.contains(&message) {
                seen.push(message);
            }
        }
        seen.join("; ")
    }

    fn activate(
        stop: &AtomicBool,
        mode: Mode,
        activation: Activation,
    ) -> windows::core::Result<IAudioClient> {
        match (activation, mode) {
            (Activation::Virtual, _) => activate_virtual(stop, mode),
            (Activation::Audioses, Mode::OnlyProcessTree(pid)) => activate_audioses(pid),
            (Activation::Audioses, Mode::ExcludeOwnTree) => Err(refusal(
                E_INVALIDARG,
                "ActivateApplicationLoopbackFromPid: only a process tree can be included",
            )),
        }
    }

    fn activate_virtual(stop: &AtomicBool, mode: Mode) -> windows::core::Result<IAudioClient> {
        let params = Arc::new(activation_params(mode));
        let (send, done) = sync_channel(1);
        let completion: IActivateAudioInterfaceCompletionHandler = Completion {
            send,
            _params: params.clone(),
        }
        .into();
        // The blob points into `params`; PROPVARIANT's Drop would call PropVariantClear and try to free that Arc
        // allocation with CoTaskMemFree. The completion handler owns `params` for the whole async activation.
        let variant = ManuallyDrop::new(PROPVARIANT {
            Anonymous: PROPVARIANT_0 {
                Anonymous: ManuallyDrop::new(PROPVARIANT_0_0 {
                    vt: VT_BLOB,
                    Anonymous: PROPVARIANT_0_0_0 {
                        blob: BLOB {
                            cbSize: size_of::<AUDIOCLIENT_ACTIVATION_PARAMS>() as u32,
                            pBlobData: Arc::as_ptr(&params).cast_mut().cast(),
                        },
                    },
                    ..Default::default()
                }),
            },
        });
        // SAFETY: the operation retains the agile completion handler and the immutable blob.
        let operation = unsafe {
            ActivateAudioInterfaceAsync(
                VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
                &IAudioClient::IID,
                Some(&*variant),
                &completion,
            )
        }
        .map_err(at("ActivateAudioInterfaceAsync"))?;
        let deadline = Instant::now() + ACTIVATION_WAIT;
        loop {
            if stop.load(Ordering::Acquire) {
                return Err(refusal(E_ABORT, "stopped"));
            }
            if Instant::now() >= deadline {
                return Err(refusal(
                    HRESULT::from_win32(ERROR_TIMEOUT.0),
                    "ActivateAudioInterfaceAsync: no completion within 3 s",
                ));
            }
            if done.recv_timeout(Duration::from_millis(50)).is_ok() {
                break;
            }
        }
        let mut status = HRESULT(0);
        let mut activated = None;
        // SAFETY: completion has fired; GetActivateResult returns an owned COM reference.
        unsafe { operation.GetActivateResult(&mut status, &mut activated) }
            .map_err(at("GetActivateResult"))?;
        status.ok().map_err(at("process loopback activation"))?;
        activated
            .ok_or_else(|| refusal(E_NOINTERFACE, "process loopback activation: no interface"))?
            .cast()
            .map_err(at("IAudioClient query"))
    }

    /// The audioses export the native engine falls back to when the virtual device refuses a process tree. Ordinal
    /// 7 only marks an audioses that has it; ordinal 3 takes the process id and returns an IAudioClient.
    fn activate_audioses(pid: u32) -> windows::core::Result<IAudioClient> {
        type FromPid = unsafe extern "system" fn(u32, *mut *mut std::ffi::c_void) -> HRESULT;
        let missing = |what: &str| {
            refusal(
                E_NOTIMPL,
                format!("ActivateApplicationLoopbackFromPid: {what}"),
            )
        };
        // SAFETY: audioses is loaded from System32 and kept loaded for the life of the process (no FreeLibrary);
        // the ordinal's signature is the one the native engine calls.
        unsafe {
            let library = LoadLibraryExW(w!("audioses.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32)
                .map_err(at("ActivateApplicationLoopbackFromPid: audioses"))?;
            GetProcAddress(library, PCSTR(7 as *const u8))
                .ok_or_else(|| missing("audioses is too old"))?;
            let from_pid = GetProcAddress(library, PCSTR(3 as *const u8))
                .ok_or_else(|| missing("no export"))?;
            let from_pid: FromPid = std::mem::transmute(from_pid);
            let mut raw = std::ptr::null_mut();
            from_pid(pid, &mut raw)
                .ok()
                .map_err(at("ActivateApplicationLoopbackFromPid"))?;
            if raw.is_null() {
                return Err(missing("no interface"));
            }
            Ok(IAudioClient::from_raw(raw))
        }
    }

    /// Initializes `client` for event-driven loopback in `format` and answers its buffer size in frames.
    fn initialize(client: &IAudioClient, format: Format) -> windows::core::Result<u32> {
        let wave = format.wave();
        // SAFETY: `wave` outlives the call; the system converts whatever the output plays to stereo 48 kHz.
        unsafe {
            client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_LOOPBACK
                    | AUDCLNT_STREAMFLAGS_EVENTCALLBACK
                    | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
                format.buffer(),
                0,
                &wave,
                None,
            )
        }
        .map_err(at(format.label()))?;
        // SAFETY: the client was initialized above.
        unsafe { client.GetBufferSize() }.map_err(at("IAudioClient::GetBufferSize"))
    }

    /// One capture from activation to its end. `broken` counts the failures in a row before it, and is cleared
    /// once it runs again.
    fn capture(
        stop: &AtomicBool,
        callback: &mut Callback,
        started: &mut Option<Started>,
        mode: Mode,
        activations: &[Activation],
        broken: &AtomicU32,
    ) -> windows::core::Result<()> {
        if stop.load(Ordering::Acquire) {
            return Err(refusal(E_ABORT, "stopped"));
        }
        let Opened {
            client,
            activation,
            format,
            frames,
            refused,
        } = first_opening(
            stop,
            activations,
            RETRY_DELAY,
            |activation| activate(stop, mode, activation),
            initialize,
        )?;
        // SAFETY: plain event creation; wrapped at once so it is closed after the clients are released.
        let event =
            unsafe { CreateEventW(None, false, false, None) }.map_err(at("CreateEventW"))?;
        // SAFETY: the handle was just created and is owned here.
        let event = unsafe { OwnedHandle::from_raw_handle(event.0) };
        // SAFETY: queries and wiring of the initialized client; the event outlives the stream.
        let capture: IAudioCaptureClient = unsafe {
            let capture = client
                .GetService()
                .map_err(at("IAudioClient::GetService"))?;
            client
                .SetEventHandle(HANDLE(event.as_raw_handle()))
                .map_err(at("IAudioClient::SetEventHandle"))?;
            capture
        };
        // SAFETY: Start/Stop bracket the packet loop on this thread.
        unsafe { client.Start() }.map_err(at("IAudioClient::Start"))?;
        if refused.is_empty() {
            tracing::info!(
                ?activation,
                ?format,
                frames,
                ?mode,
                "system audio capture opened"
            );
        } else {
            tracing::warn!(
                ?activation,
                ?format,
                frames,
                ?mode,
                %refused,
                "system audio capture opened after refusals"
            );
        }
        if let Some(started) = started.take() {
            let _ = started.try_send(Ok(()));
        }
        let attempts = broken.swap(0, Ordering::AcqRel);
        if attempts > 0 {
            tracing::info!(attempts, ?mode, "system audio capture runs again");
        }
        let result = packets(stop, callback, &capture, &event, format);
        // Always stop before releasing the capture client and event, including after packet errors.
        // SAFETY: the stream was started above.
        let stopped = unsafe { client.Stop() };
        result.and(stopped)
    }

    /// The most frames one packet may hold before the capture counts as broken: one second.
    const MAX_PACKET_FRAMES: usize = SAMPLE_RATE as usize;

    /// Turns one packet into samples, `None` when it is not whole samples of `format`.
    fn decode(bytes: &[u8], format: Format) -> Option<Vec<f32>> {
        if !bytes.len().is_multiple_of(format.sample_bytes() * CHANNELS) {
            return None;
        }
        let samples = match format {
            Format::Pcm16 => bytes
                .chunks_exact(2)
                .map(|b| f32::from(i16::from_le_bytes([b[0], b[1]])) / 32_768.0)
                .collect(),
            Format::Float => bytes
                .chunks_exact(4)
                .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
                .collect(),
        };
        Some(samples)
    }

    /// Hands `samples` on in chunks of at most [`MAX_AUDIO_SAMPLES`].
    fn deliver(callback: &mut Callback, mut samples: Vec<f32>) {
        sanitize(&mut samples);
        if samples.len() <= MAX_AUDIO_SAMPLES {
            callback(AudioChunk { samples });
            return;
        }
        for part in samples.chunks(MAX_AUDIO_SAMPLES) {
            callback(AudioChunk {
                samples: part.to_vec(),
            });
        }
    }

    fn packets(
        stop: &AtomicBool,
        callback: &mut Callback,
        capture: &IAudioCaptureClient,
        event: &OwnedHandle,
        format: Format,
    ) -> windows::core::Result<()> {
        while !stop.load(Ordering::Acquire) {
            // SAFETY: the event handle is open for the whole loop.
            match unsafe { WaitForSingleObject(HANDLE(event.as_raw_handle()), 50) } {
                WAIT_TIMEOUT => continue,
                WAIT_OBJECT_0 => {}
                _ => {
                    return Err(refusal(E_FAIL, "capture event wait failed"));
                }
            }
            // Bound work per wakeup as well as the bytes in each packet.
            for _ in 0..32 {
                // SAFETY: packet access follows the GetBuffer/ReleaseBuffer protocol; the bytes are copied before
                // ReleaseBuffer.
                unsafe {
                    if stop.load(Ordering::Acquire) || capture.GetNextPacketSize()? == 0 {
                        break;
                    }
                    let (mut data, mut frames, mut flags) = (std::ptr::null_mut(), 0, 0);
                    capture.GetBuffer(&mut data, &mut frames, &mut flags, None, None)?;
                    let frames_held = frames as usize;
                    let silent = flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0;
                    let valid = frames_held <= MAX_PACKET_FRAMES && (silent || !data.is_null());
                    let samples = match (valid, frames_held, silent) {
                        (false, ..) | (true, 0, _) => None,
                        (true, _, true) => Some(vec![0.0; frames_held * CHANNELS]),
                        (true, _, false) => decode(
                            std::slice::from_raw_parts(
                                data,
                                frames_held * CHANNELS * format.sample_bytes(),
                            ),
                            format,
                        ),
                    };
                    capture.ReleaseBuffer(frames)?;
                    if !valid {
                        return Err(refusal(
                            E_FAIL,
                            format!("capture packet out of bounds ({frames} frames)"),
                        ));
                    }
                    if let Some(samples) = samples {
                        deliver(callback, samples);
                    }
                }
            }
        }
        Ok(())
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// A capture that ran and then broke opens again, and keeps the sound coming; one that never started is
        /// refused at once.
        #[test]
        fn a_capture_that_breaks_opens_again() {
            let stop = AtomicBool::new(false);
            let mut started = Some(());
            let mut opened = 0;
            let broken = AtomicU32::new(0);
            let mut seen_broken = Vec::new();
            let result = keep_capturing(
                &stop,
                &mut started,
                Mode::ExcludeOwnTree,
                Duration::ZERO,
                &broken,
                |started| {
                    opened += 1;
                    seen_broken.push(broken.load(Ordering::Acquire));
                    match opened {
                        // Starts, then the device goes away.
                        1 => {
                            started.take();
                            Err(E_FAIL.into())
                        }
                        // Opening again fails once while the new device settles.
                        2 => Err(E_FAIL.into()),
                        // Runs until stopped.
                        _ => {
                            broken.store(0, Ordering::Release);
                            stop.store(true, Ordering::Release);
                            Ok(())
                        }
                    }
                },
            );
            assert!(result.is_ok());
            assert_eq!(opened, 3);
            assert_eq!(seen_broken, [0, 1, 2]);
            assert_eq!(broken.load(Ordering::Acquire), 0);

            let stop = AtomicBool::new(false);
            let mut never = Some(());
            let mut tries = 0;
            let refused = keep_capturing(
                &stop,
                &mut never,
                Mode::OnlyProcessTree(4242),
                Duration::ZERO,
                &AtomicU32::new(0),
                |_| {
                    tries += 1;
                    Err(E_FAIL.into())
                },
            );
            assert!(refused.is_err());
            assert_eq!(tries, 1);
        }

        #[test]
        fn the_stream_capture_excludes_our_entire_process_tree() {
            let params = activation_params(Mode::ExcludeOwnTree);
            assert_eq!(
                params.ActivationType,
                AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK
            );
            // SAFETY: the union was built as ProcessLoopbackParams.
            let process = unsafe { params.Anonymous.ProcessLoopbackParams };
            assert_eq!(process.TargetProcessId, std::process::id());
            assert_eq!(
                process.ProcessLoopbackMode,
                PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE
            );
        }

        fn refused(step: &str, code: windows::core::HRESULT) -> windows::core::Error {
            windows::core::Error::new(code, step)
        }

        /// The virtual device first in the native engine's format; a refused Initialize tries the older format on a
        /// fresh activation, and a refused activation moves on to the audioses export.
        #[test]
        fn openings_follow_the_native_engine_then_the_older_format() {
            let stop = AtomicBool::new(false);
            let mut tried = Vec::new();
            let opened = first_opening(
                &stop,
                &[Activation::Virtual, Activation::Audioses],
                Duration::ZERO,
                |activation| {
                    tried.push(format!("{activation:?}"));
                    Ok(activation)
                },
                |activation, format| match (activation, format) {
                    (Activation::Virtual, Format::Pcm16) => Err(refused("initialize pcm", E_FAIL)),
                    (Activation::Virtual, Format::Float) => Ok(480),
                    _ => unreachable!(),
                },
            )
            .ok()
            .unwrap();
            assert_eq!(tried, ["Virtual", "Virtual"]);
            assert_eq!(
                (opened.activation, opened.format, opened.frames),
                (Activation::Virtual, Format::Float, 480)
            );
            assert_eq!(opened.refused, "initialize pcm");

            let mut initialized = Vec::new();
            let opened = first_opening(
                &stop,
                &[Activation::Virtual, Activation::Audioses],
                Duration::ZERO,
                |activation| match activation {
                    Activation::Virtual => Err(refused("activation", E_FAIL)),
                    Activation::Audioses => Ok(activation),
                },
                |activation, format| {
                    initialized.push((*activation, format));
                    Ok(480)
                },
            )
            .ok()
            .unwrap();
            assert_eq!(opened.activation, Activation::Audioses);
            assert_eq!(initialized, [(Activation::Audioses, Format::Pcm16)]);
        }

        /// Refused everywhere and quickly: every opening is tried once more after the pause, and the error keeps the
        /// first refusal's code and names each distinct step.
        #[test]
        fn quick_refusals_are_tried_once_more_and_name_their_steps() {
            let stop = AtomicBool::new(false);
            let mut activations = 0;
            let error = first_opening(
                &stop,
                &[Activation::Virtual, Activation::Audioses],
                Duration::ZERO,
                |activation| {
                    activations += 1;
                    match activation {
                        Activation::Virtual => Ok(()),
                        Activation::Audioses => Err(refused("audioses export", E_NOTIMPL)),
                    }
                },
                |_, format| Err(refused(format.label(), E_FAIL)),
            )
            .err()
            .unwrap();
            // Virtual twice (one per format) and audioses once, in each of the two rounds.
            assert_eq!(activations, 6);
            assert_eq!(error.code(), E_FAIL);
            let message = error.message();
            assert_eq!(
                message,
                "IAudioClient::Initialize (16-bit PCM, 10 ms); IAudioClient::Initialize (32-bit float); \
                 audioses export"
            );
        }

        /// A capture that is refused answers its starter with each refused step and its code, across the capture
        /// thread.
        #[test]
        fn a_refused_start_names_the_step_and_its_code() {
            let error = Running::start(
                Box::new(|_| {}),
                Mode::ExcludeOwnTree,
                &[Activation::Audioses],
            )
            .err()
            .expect("the audioses export never takes the whole machine")
            .to_string();
            assert!(
                error.contains("ActivateApplicationLoopbackFromPid: only a process tree")
                    && error.contains("(0x80070057)"),
                "{error}"
            );
        }

        /// The native engine's stream format: 16-bit PCM stereo at 48 kHz in a 10 ms buffer.
        #[test]
        fn the_first_format_is_the_native_engine_s() {
            let wave = Format::Pcm16.wave();
            assert_eq!(
                (
                    wave.wFormatTag,
                    wave.nChannels,
                    wave.nSamplesPerSec,
                    wave.nAvgBytesPerSec,
                    wave.nBlockAlign,
                    wave.wBitsPerSample,
                    wave.cbSize
                ),
                (1, 2, 48_000, 192_000, 4, 16, 0)
            );
            assert_eq!(Format::Pcm16.buffer(), 100_000);
            let wave = Format::Float.wave();
            assert_eq!(
                (wave.wFormatTag, wave.nBlockAlign, wave.nAvgBytesPerSec),
                (3, 8, 384_000)
            );
        }

        #[test]
        fn packets_decode_to_float_samples() {
            let pcm: Vec<u8> = [i16::MIN, 0, 16_384, i16::MAX]
                .iter()
                .flat_map(|s| s.to_le_bytes())
                .collect();
            let samples = decode(&pcm, Format::Pcm16).unwrap();
            assert_eq!(samples[..3], [-1.0, 0.0, 0.5]);
            assert!((samples[3] - 1.0).abs() < 1e-4);
            let float: Vec<u8> = [0.25f32, -0.5]
                .iter()
                .flat_map(|s| s.to_le_bytes())
                .collect();
            assert_eq!(decode(&float, Format::Float).unwrap(), [0.25, -0.5]);
            // Half a frame is not a packet.
            assert!(decode(&pcm[..2], Format::Pcm16).is_none());
        }

        /// A packet longer than a chunk may hold is handed on whole, in chunks.
        #[test]
        fn a_long_packet_is_split_into_chunks() {
            let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
            let sink = seen.clone();
            let mut callback: Callback =
                Box::new(move |chunk: AudioChunk| sink.lock().unwrap().push(chunk.samples.len()));
            deliver(&mut callback, vec![0.1; MAX_AUDIO_SAMPLES * 2 + 4]);
            assert_eq!(
                *seen.lock().unwrap(),
                [MAX_AUDIO_SAMPLES, MAX_AUDIO_SAMPLES, 4]
            );
        }

        /// Which openings this machine accepts for this process tree, and the buffer each one gets.
        #[test]
        #[ignore = "hardware: opens process loopback clients"]
        fn every_opening_on_this_machine() {
            // SAFETY: balanced below on this thread.
            unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok().unwrap() };
            let stop = AtomicBool::new(false);
            for mode in [
                Mode::ExcludeOwnTree,
                Mode::OnlyProcessTree(std::process::id()),
            ] {
                for &activation in Activation::for_mode(mode) {
                    for format in FORMATS {
                        let answer = activate(&stop, mode, activation)
                            .and_then(|client| initialize(&client, format));
                        println!("{mode:?} {activation:?} {format:?}: {answer:?}");
                        assert!(answer.is_ok());
                    }
                }
            }
            // SAFETY: every client above was released.
            unsafe { CoUninitialize() };
        }

        #[test]
        fn a_game_capture_takes_only_that_process_tree() {
            let params = activation_params(Mode::OnlyProcessTree(42));
            // SAFETY: the union was built as ProcessLoopbackParams.
            let process = unsafe { params.Anonymous.ProcessLoopbackParams };
            assert_eq!(process.TargetProcessId, 42);
            assert_eq!(
                process.ProcessLoopbackMode,
                PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn samples_are_clamped_and_made_finite() {
        let mut samples = [
            0.5,
            -2.0,
            3.0,
            f32::NAN,
            f32::INFINITY,
            f32::NEG_INFINITY,
            -1.0,
        ];
        sanitize(&mut samples);
        assert_eq!(samples, [0.5, -1.0, 1.0, 0.0, 0.0, 0.0, -1.0]);
    }
}
