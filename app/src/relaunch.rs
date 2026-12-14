//! Reloading the client: the official desktop menu's "Reload" (`Ctrl+R`) reloads the page of the focused window. This
//! client has no page to reload, so the process starts over: a new copy is launched and waits for this one to exit
//! before it claims the single instance, as the updater's `--launch` does.
use std::ffi::OsString;
use std::time::Duration;

/// The environment variable that tells a relaunched copy which process to wait for.
const WAIT_FOR_PID: &str = "CLOUDCORD_RELAUNCH_AFTER";
/// How long the new copy waits for the old one to exit before it carries on anyway.
const WAIT_LIMIT: Duration = Duration::from_secs(15);

/// Starts a new copy of this executable with the same arguments, to take over once this process has exited. The
/// caller quits the app right after. A capture run never relaunches.
pub fn start_successor() -> std::io::Result<()> {
    if crate::storage::is_capture_run() {
        return Err(std::io::Error::other("a capture run does not relaunch"));
    }
    let exe = std::env::current_exe()?;
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let mut command = std::process::Command::new(exe);
    command
        .args(args)
        .env(WAIT_FOR_PID, std::process::id().to_string());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        command.creation_flags(CREATE_NEW_PROCESS_GROUP);
    }
    command.spawn().map(drop)
}

/// A relaunched copy blocks here, before the instance claim, until the process that started it has exited.
pub fn wait_for_predecessor() {
    let Some(value) = std::env::var_os(WAIT_FOR_PID) else {
        return;
    };
    // Children of this process must not wait for it again.
    unsafe { std::env::remove_var(WAIT_FOR_PID) };
    if let Some(pid) = value.to_str().and_then(parse_pid) {
        wait_for_exit(pid);
    }
}

fn parse_pid(text: &str) -> Option<u32> {
    text.trim().parse().ok().filter(|pid| *pid != 0)
}

#[cfg(windows)]
fn wait_for_exit(pid: u32) {
    use windows::Win32::{
        Foundation::CloseHandle,
        System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject},
    };
    // A process that cannot be opened has already exited.
    let Ok(handle) = (unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, pid) }) else {
        return;
    };
    unsafe {
        WaitForSingleObject(handle, WAIT_LIMIT.as_millis() as u32);
        let _ = CloseHandle(handle);
    }
}

#[cfg(not(windows))]
fn wait_for_exit(pid: u32) {
    let alive = std::path::PathBuf::from(format!("/proc/{pid}"));
    let started = std::time::Instant::now();
    while alive.exists() && started.elapsed() < WAIT_LIMIT {
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pid_variable_parses_and_rejects_junk() {
        assert_eq!(parse_pid("4242"), Some(4242));
        assert_eq!(parse_pid(" 7 "), Some(7));
        assert_eq!(parse_pid("0"), None);
        assert_eq!(parse_pid("abc"), None);
        assert_eq!(parse_pid(""), None);
    }
}
