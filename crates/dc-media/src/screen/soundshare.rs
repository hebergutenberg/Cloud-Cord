//! Whose sound a window share sends, and why a capture of it may be refused.
//!
//! The desktop client's soundshare id for a window is `getPidFromDesktopSource` (module 253400), which asks
//! `discord_utils.node` for `getPidFromWindowHandle`: the window's process from `GetWindowThreadProcessId`, except for a
//! frame drawn by `ApplicationFrameHost.exe` or `WWAHost.exe` (a store app), where it walks the frame's child windows
//! (`EnumChildWindows`) and takes the process of the first one that another process owns; a frame without one gives 0,
//! which is no soundshare. With process loopback (`getExperimentalSoundshare`, module 754712) that pid goes to the voice
//! engine unchanged, and `discord_voice.node` captures it with `PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE`.
#![allow(unsafe_code)]

/// Image names whose top-level windows are frames around another process's content.
const FRAME_HOSTS: [&str; 2] = ["ApplicationFrameHost.exe", "WWAHost.exe"];

/// Whether the image path names a frame host: the native code looks for the name anywhere in the path
/// (`std::string::rfind` against `npos`), byte for byte.
fn framed(path: &str) -> bool {
    FRAME_HOSTS.iter().any(|host| path.contains(host))
}

/// The process `getPidFromWindowHandle` names for a window owned by `frame_pid` whose image path is `image`, given the
/// owners of its child windows in enumeration order. `None` stands for the native 0: no soundshare.
pub(super) fn frame_target(
    frame_pid: u32,
    image: Option<&str>,
    children: impl IntoIterator<Item = u32>,
) -> Option<u32> {
    if frame_pid == 0 {
        return None;
    }
    if !image.is_some_and(framed) {
        return Some(frame_pid);
    }
    // The native callback stores each child's owner and stops at the first that differs from the frame's; with none, the
    // last stored owner stands (the frame's own pid when every child is the frame's), and 0 without children.
    let mut found = 0;
    for owner in children {
        found = owner;
        if owner != 0 && owner != frame_pid {
            break;
        }
    }
    (found != 0).then_some(found)
}

/// What can be told about a process a share wants to hear, for the log when its capture is refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Access {
    /// Opened and queried like any other process of this user.
    Normal,
    /// Runs elevated while gravecord does not (a game started as administrator, or by an elevated launcher).
    Elevated,
    /// Cannot even be queried: a protected process (an anti-cheat) or one of another user or a higher integrity.
    Denied,
    /// No longer running.
    Gone,
}

#[cfg(windows)]
mod native {
    use super::*;
    use windows::Win32::Foundation::{CloseHandle, ERROR_INVALID_PARAMETER, HANDLE, HWND, LPARAM};
    use windows::Win32::Security::{
        GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation,
    };
    use windows::Win32::System::Threading::{
        GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_NAME_WIN32,
        PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
    };
    use windows::Win32::UI::WindowsAndMessaging::{EnumChildWindows, GetWindowThreadProcessId};
    use windows::core::{BOOL, PWSTR};

    /// `getPidFromWindowHandle`: the process whose sound a share of `hwnd` sends.
    pub(crate) fn window_process(hwnd: u64) -> Option<u32> {
        let window = HWND(hwnd as usize as _);
        let mut pid = 0u32;
        // SAFETY: a read-only query; a stale handle leaves `pid` at 0.
        unsafe { GetWindowThreadProcessId(window, Some(&mut pid)) };
        if pid == 0 {
            return None;
        }
        let image = image_path(pid);
        let mut children = Vec::new();
        if image.as_deref().is_some_and(framed) {
            // SAFETY: the callback only pushes into the Vec behind `lparam`, which outlives the call.
            unsafe {
                let _ = EnumChildWindows(
                    Some(window),
                    Some(child_owner),
                    LPARAM(&mut children as *mut Vec<u32> as isize),
                );
            }
        }
        frame_target(pid, image.as_deref(), children)
    }

    unsafe extern "system" fn child_owner(child: HWND, lparam: LPARAM) -> BOOL {
        // SAFETY: `lparam` is the Vec `window_process` passed, alive for the enumeration.
        let owners = unsafe { &mut *(lparam.0 as *mut Vec<u32>) };
        let mut pid = 0u32;
        // SAFETY: a read-only query of a window the enumeration handed over.
        unsafe { GetWindowThreadProcessId(child, Some(&mut pid)) };
        owners.push(pid);
        // `frame_target` picks the first foreign owner; collecting them all costs a few windows.
        BOOL(1)
    }

    /// The executable's file name, for the log.
    pub(crate) fn image_name(pid: u32) -> Option<String> {
        let path = image_path(pid)?;
        Some(path.rsplit('\\').next().unwrap_or(&path).to_owned())
    }

    fn image_path(pid: u32) -> Option<String> {
        // SAFETY: a query-only handle, closed below; the buffer is sized as passed.
        unsafe {
            let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
            let mut buffer = [0u16; 1024];
            let mut length = buffer.len() as u32;
            let read = QueryFullProcessImageNameW(
                process,
                PROCESS_NAME_WIN32,
                PWSTR(buffer.as_mut_ptr()),
                &mut length,
            );
            let _ = CloseHandle(process);
            read.ok()?;
            Some(String::from_utf16_lossy(&buffer[..length as usize]))
        }
    }

    fn token_elevated(process: HANDLE) -> Option<bool> {
        // SAFETY: a query-only token of a handle the caller owns, closed below.
        unsafe {
            let mut token = HANDLE::default();
            OpenProcessToken(process, TOKEN_QUERY, &mut token).ok()?;
            let mut elevation = TOKEN_ELEVATION::default();
            let mut length = 0;
            let read = GetTokenInformation(
                token,
                TokenElevation,
                Some((&mut elevation as *mut TOKEN_ELEVATION).cast()),
                size_of::<TOKEN_ELEVATION>() as u32,
                &mut length,
            );
            let _ = CloseHandle(token);
            read.ok()?;
            Some(elevation.TokenIsElevated != 0)
        }
    }

    pub(crate) fn access(pid: u32) -> Access {
        // SAFETY: the pseudo-handle of this process needs no closing.
        let own = token_elevated(unsafe { GetCurrentProcess() }).unwrap_or(false);
        // SAFETY: a query-only handle, closed below.
        unsafe {
            match OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) {
                Ok(process) => {
                    let elevated = token_elevated(process);
                    let _ = CloseHandle(process);
                    match elevated {
                        Some(true) if !own => Access::Elevated,
                        Some(_) => Access::Normal,
                        None => Access::Denied,
                    }
                }
                // A pid that names no process is an invalid parameter; anything else refuses this process.
                Err(error) if error.code() == ERROR_INVALID_PARAMETER.to_hresult() => Access::Gone,
                Err(_) => Access::Denied,
            }
        }
    }
}

#[cfg(windows)]
pub(crate) use native::{access, image_name, window_process};

/// A window of this process that is never shown, for tests that need a window's owner. It lasts until the thread that
/// made it destroys it or the process ends.
#[cfg(all(windows, test))]
pub(crate) fn hidden_window() -> u64 {
    use windows::Win32::UI::WindowsAndMessaging::{CreateWindowExW, WINDOW_EX_STYLE, WS_POPUP};
    use windows::core::w;
    // SAFETY: a popup without WS_VISIBLE; nothing is drawn.
    let window = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("STATIC"),
            w!("soundshare test"),
            WS_POPUP,
            0,
            0,
            16,
            16,
            None,
            None,
            None,
            None,
        )
    }
    .unwrap();
    window.0 as usize as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_ordinary_window_is_heard_through_its_own_process() {
        assert_eq!(
            frame_target(40, Some(r"C:\Games\game.exe"), [41, 42]),
            Some(40)
        );
        assert_eq!(frame_target(40, None, []), Some(40), "an unreadable image");
        assert_eq!(frame_target(0, Some("game.exe"), []), None);
    }

    /// A store app's frame: the content window of the app's own process decides, as the native walk does.
    #[test]
    fn a_store_app_frame_is_heard_through_the_app_inside_it() {
        let host = r"C:\Windows\System32\ApplicationFrameHost.exe";
        assert_eq!(frame_target(10, Some(host), [10, 77, 88]), Some(77));
        assert_eq!(
            frame_target(10, Some(r"C:\Windows\System32\WWAHost.exe"), [55]),
            Some(55)
        );
        // Only frames of its own: the last owner stored stands; no children at all is no soundshare.
        assert_eq!(frame_target(10, Some(host), [10, 10]), Some(10));
        assert_eq!(frame_target(10, Some(host), []), None);
        // The name anywhere in the path counts, as `rfind` finds it; another case does not.
        assert_eq!(
            frame_target(10, Some(r"C:\x\ApplicationFrameHost.exe.bak"), [77]),
            Some(77)
        );
        assert_eq!(
            frame_target(10, Some(r"C:\x\applicationframehost.exe"), [77]),
            Some(10)
        );
    }

    #[cfg(windows)]
    #[test]
    fn this_process_is_opened_normally_and_a_dead_pid_is_gone() {
        assert_eq!(access(std::process::id()), Access::Normal);
        // Pids are multiples of four; this one is never handed out.
        assert_eq!(access(0xFFFF_FFFD), Access::Gone);
    }

    /// The hardware test's helper processes are this test binary run again with this variable naming their part.
    #[cfg(windows)]
    const ROLE: &str = "DC_MEDIA_SOUNDSHARE_TEST_ROLE";
    #[cfg(windows)]
    const TONE_HZ: f32 = 660.0;
    #[cfg(windows)]
    const TONE_SECONDS: f32 = 2.0;

    /// A share of a window hears what a child of the window's process plays: the window's process is resolved as the
    /// desktop client resolves it and captured with its tree. The helper's window is never shown; the tone is quiet.
    #[cfg(windows)]
    #[test]
    #[ignore = "hardware: plays a quiet 2 s tone on the default output"]
    fn a_window_share_hears_a_tone_from_the_window_s_process_tree() {
        match std::env::var(ROLE).as_deref() {
            Ok("window") => helper::window(),
            Ok("tone") => helper::tone(),
            _ => hears_the_tone(false),
        }
    }

    /// The same share through the audioses export alone, the activation used when the virtual process loopback
    /// device refuses the window's process.
    #[cfg(windows)]
    #[test]
    #[ignore = "hardware: plays a quiet 2 s tone on the default output"]
    fn a_window_share_through_audioses_hears_the_tone_too() {
        hears_the_tone(true);
    }

    #[cfg(windows)]
    fn hears_the_tone(through_audioses: bool) {
        use std::io::{BufRead, Write};
        use std::sync::{Arc, Mutex};
        use std::time::{Duration, Instant};
        let mut owner = helper::spawn("window", true);
        let mut lines = std::io::BufReader::new(owner.stdout.take().unwrap()).lines();
        let hwnd = lines
            .by_ref()
            .map_while(std::result::Result::ok)
            // The harness prints the test's name on the same line first.
            .find_map(|line| {
                line.split_once("soundshare-window=")?
                    .1
                    .trim()
                    .parse::<u64>()
                    .ok()
            })
            .expect("the helper did not report its window");
        let target = window_process(hwnd);
        assert_eq!(target, Some(owner.id()), "the window's own process");
        assert_eq!(access(owner.id()), Access::Normal);
        let heard = Arc::new(Mutex::new(Vec::<(Instant, Vec<f32>)>::new()));
        let sink = heard.clone();
        let hear = move |chunk: super::super::audio::AudioChunk| {
            sink.lock().unwrap().push((Instant::now(), chunk.samples))
        };
        let capture = if through_audioses {
            super::super::audio::AudioCapture::start_process_through_audioses(owner.id(), hear)
                .expect("the audioses export captures the window's process")
        } else {
            // The share's own start: the window's process tree, no pump for gravecord's media, no fallback.
            let audio =
                super::super::worker::start_audio(super::super::SourceId::Window(hwnd), hear);
            assert!(audio.pump.is_none() && !audio.failed);
            audio
                .capture
                .expect("process loopback of the window's process")
        };
        let quiet_from = Instant::now();
        std::thread::sleep(Duration::from_millis(500));
        let quiet_packets = heard.lock().unwrap().len();
        let started = Instant::now();
        writeln!(owner.stdin.as_mut().unwrap(), "play").unwrap();
        assert!(owner.wait().unwrap().success());
        std::thread::sleep(Duration::from_millis(300));
        drop(capture);
        let heard = heard.lock().unwrap();
        let samples: Vec<f32> = heard
            .iter()
            .filter(|(at, _)| *at >= started)
            .flat_map(|(_, s)| s.iter().copied())
            .collect();
        let left: Vec<f32> = samples.iter().step_by(2).copied().collect();
        let (at_tone, total) = tone_energy(&left, TONE_HZ);
        let rms = (left.iter().map(|s| s * s).sum::<f32>() / left.len().max(1) as f32).sqrt();
        let gaps = heard
            .windows(2)
            .map(|pair| pair[1].0 - pair[0].0)
            .max()
            .unwrap_or_default();
        println!(
            "packets while quiet {quiet_packets} in {:?}, total {}, frames {} ({:.2} s), rms {rms:.4}, \
             tone share {:.2}, longest gap {gaps:?}",
            started - quiet_from,
            heard.len(),
            left.len(),
            left.len() as f32 / 48_000.0,
            at_tone / total.max(f32::EPSILON),
        );
        assert!(rms > 0.002, "the tone was not heard (rms {rms})");
        assert!(at_tone / total > 0.5, "what was heard is not the tone");
    }

    /// What the system answers for a process that does not exist: either the activation is refused, and its answer
    /// reaches the error, or it runs and hears nothing.
    #[cfg(windows)]
    #[test]
    #[ignore = "hardware: opens a process loopback capture"]
    fn a_capture_of_a_process_that_does_not_exist() {
        let gone = 0xFFFF_FFFD;
        assert_eq!(access(gone), Access::Gone);
        match super::super::audio::AudioCapture::start_process(gone, |_| {}) {
            Ok(capture) => println!(
                "process loopback of a missing process runs (failing: {})",
                capture.failing()
            ),
            Err(error) => {
                println!("process loopback of a missing process is refused: {error}");
                assert!(
                    error.to_string().contains("0x"),
                    "the system's answer: {error}"
                );
            }
        }
    }

    /// Energy at `hz` (Goertzel over the whole buffer) and the buffer's whole energy, on the same scale.
    #[cfg(windows)]
    fn tone_energy(samples: &[f32], hz: f32) -> (f32, f32) {
        let n = samples.len() as f32;
        let coefficient = 2.0 * (2.0 * std::f32::consts::PI * hz / 48_000.0).cos();
        let (mut previous, mut before) = (0.0f32, 0.0f32);
        for sample in samples {
            let current = sample + coefficient * previous - before;
            before = previous;
            previous = current;
        }
        let power = previous * previous + before * before - coefficient * previous * before;
        let total: f32 = samples.iter().map(|s| s * s).sum();
        (2.0 * power / n, total)
    }

    #[cfg(windows)]
    mod helper {
        use super::*;
        use std::io::BufRead;
        use std::os::windows::process::CommandExt;
        use std::process::{Child, Command, Stdio};
        use windows::Win32::Foundation::HWND;
        use windows::Win32::Media::Audio::{PlaySoundW, SND_MEMORY, SND_SYNC};
        use windows::Win32::UI::WindowsAndMessaging::DestroyWindow;
        use windows::core::PCWSTR;

        const CREATE_NO_WINDOW: u32 = 0x0800_0000;

        /// This test again, as `role`.
        pub(super) fn spawn(role: &str, piped: bool) -> Child {
            let name = format!(
                "{}::a_window_share_hears_a_tone_from_the_window_s_process_tree",
                module_path!()
                    .trim_start_matches("dc_media::")
                    .trim_end_matches("::helper")
            );
            let mut command = Command::new(std::env::current_exe().unwrap());
            command
                .args([
                    name.as_str(),
                    "--exact",
                    "--ignored",
                    "--nocapture",
                    "--test-threads=1",
                ])
                .env(ROLE, role)
                .creation_flags(CREATE_NO_WINDOW);
            if piped {
                command.stdin(Stdio::piped()).stdout(Stdio::piped());
            }
            command.spawn().unwrap()
        }

        /// The shared window's process: a window that is never shown, and on "play" a child that plays the tone.
        pub(super) fn window() {
            let window = HWND(super::super::hidden_window() as usize as _);
            println!("soundshare-window={}", window.0 as usize);
            let mut line = String::new();
            let _ = std::io::stdin().lock().read_line(&mut line);
            let played = spawn("tone", false).wait().unwrap().success();
            // SAFETY: created above on this thread.
            let _ = unsafe { DestroyWindow(window) };
            assert!(played);
        }

        /// The tone, quiet (-34 dBFS), through the system's own player.
        pub(super) fn tone() {
            let wav = tone_wav(TONE_HZ, TONE_SECONDS, 0.02);
            // SAFETY: the buffer outlives the synchronous call.
            let played =
                unsafe { PlaySoundW(PCWSTR(wav.as_ptr().cast()), None, SND_MEMORY | SND_SYNC) };
            assert!(played.as_bool());
        }

        /// A 48 kHz mono 16-bit WAV of a sine; kept in `u16`s so the buffer is aligned for the wide-string parameter.
        fn tone_wav(hz: f32, seconds: f32, amplitude: f32) -> Vec<u16> {
            let frames = (48_000.0 * seconds) as u32;
            let mut bytes = Vec::with_capacity(44 + frames as usize * 2);
            bytes.extend_from_slice(b"RIFF");
            bytes.extend_from_slice(&(36 + frames * 2).to_le_bytes());
            bytes.extend_from_slice(b"WAVEfmt ");
            bytes.extend_from_slice(&16u32.to_le_bytes());
            bytes.extend_from_slice(&1u16.to_le_bytes());
            bytes.extend_from_slice(&1u16.to_le_bytes());
            bytes.extend_from_slice(&48_000u32.to_le_bytes());
            bytes.extend_from_slice(&96_000u32.to_le_bytes());
            bytes.extend_from_slice(&2u16.to_le_bytes());
            bytes.extend_from_slice(&16u16.to_le_bytes());
            bytes.extend_from_slice(b"data");
            bytes.extend_from_slice(&(frames * 2).to_le_bytes());
            for n in 0..frames {
                let phase = 2.0 * std::f32::consts::PI * hz * n as f32 / 48_000.0;
                let sample = (phase.sin() * amplitude * i16::MAX as f32) as i16;
                bytes.extend_from_slice(&sample.to_le_bytes());
            }
            bytes
                .chunks(2)
                .map(|pair| u16::from_le_bytes([pair[0], *pair.get(1).unwrap_or(&0)]))
                .collect()
        }
    }
}
