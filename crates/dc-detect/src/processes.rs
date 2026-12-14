//! The running process list, read only.
//!
//! Serein (`vendor/serein/crates/platform/src/processes.rs`) runs `tasklist` and keeps only image names; this
//! reads the same table through Toolhelp and asks each process for its full image path (`QueryFullProcessImageNameW`
//! with limited-information access), so `obs/obs.exe` style entries and the registered games page's path hover can
//! work. Processes that refuse the query keep their image name. Yapfast has no process scanner.

use std::collections::{HashMap, HashSet};

/// Bounds the work and memory a hostile process table can force (the bound Serein uses).
pub const MAX_PROCESSES: usize = 4096;

/// One running process.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Process {
    pub pid: u32,
    /// The image file name, `game.exe`.
    pub name: String,
    /// The full image path as the system reports it, or the file name when the query is refused.
    pub path: String,
    /// Process command line when readable (used to disambiguate detectable entries that specify `arguments`).
    pub cmdline: Option<String>,
    /// Whether the process runs elevated (admin privileges) on Windows (module 119191 / 397369).
    pub elevated: bool,
}

/// Every process this user may see.
pub fn running_processes() -> std::io::Result<Vec<Process>> {
    native::running_processes()
}

/// Process ids that own a visible, titled, unowned top-level window: what the registered games page offers for
/// "Add it!" (the official candidate games are processes with a window).
pub fn visible_window_pids() -> HashSet<u32> {
    native::visible_window_pids()
}

/// The process that owns the foreground window, when there is one: the game being played.
pub fn foreground_pid() -> Option<u32> {
    native::foreground_pid()
}

/// The window a process draws its picture in: its largest visible, titled, unowned top-level window (`windowHandle` of
/// the official client's visible game), as a handle value. `None` when the process has no such window.
pub fn main_window(pid: u32) -> Option<u64> {
    native::main_window(pid)
}

/// How long ago `pid` started, when readable.
pub fn process_age(pid: u32) -> Option<std::time::Duration> {
    native::process_age(pid)
}

/// Whether `pid` is elevated (running with administrator privileges) on Windows.
pub fn is_process_elevated(pid: u32) -> bool {
    native::is_process_elevated(pid)
}

/// Whether this process itself runs elevated on Windows.
pub fn is_current_process_elevated() -> bool {
    native::is_current_process_elevated()
}

/// Steam App IDs currently running on Windows according to Valve's registry state.
pub fn steam_running_app_ids() -> Vec<u32> {
    native::steam_running_app_ids()
}

/// Non-empty visible top-level window titles keyed by owning PID.
pub fn window_titles_by_pid() -> HashMap<u32, String> {
    native::window_titles_by_pid()
}

#[cfg(windows)]
mod native {
    use super::{MAX_PROCESSES, Process};
    use std::collections::{HashMap, HashSet};
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::Threading::{
        OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GW_OWNER, GetForegroundWindow, GetWindow, GetWindowRect, GetWindowTextLengthW,
        GetWindowThreadProcessId, IsWindowVisible,
    };

    fn wide(buffer: &[u16]) -> String {
        let end = buffer
            .iter()
            .position(|unit| *unit == 0)
            .unwrap_or(buffer.len());
        String::from_utf16_lossy(&buffer[..end])
    }

    fn query_token_elevated(handle: HANDLE) -> Option<bool> {
        use windows_sys::Win32::Security::{
            GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation,
        };
        use windows_sys::Win32::System::Threading::OpenProcessToken;
        unsafe {
            let mut token: HANDLE = std::ptr::null_mut();
            if OpenProcessToken(handle, TOKEN_QUERY, &mut token) == 0 || token.is_null() {
                return None;
            }
            let mut elevation = TOKEN_ELEVATION { TokenIsElevated: 0 };
            let mut len: u32 = 0;
            let ok = GetTokenInformation(
                token,
                TokenElevation,
                (&mut elevation as *mut TOKEN_ELEVATION).cast(),
                std::mem::size_of::<TOKEN_ELEVATION>() as u32,
                &mut len,
            );
            CloseHandle(token);
            (ok != 0).then_some(elevation.TokenIsElevated != 0)
        }
    }

    pub fn is_current_process_elevated() -> bool {
        use windows_sys::Win32::System::Threading::GetCurrentProcess;
        static SELF_ELEVATED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *SELF_ELEVATED.get_or_init(|| {
            // SAFETY: pseudo-handle for current process, never closed.
            let handle = unsafe { GetCurrentProcess() };
            query_token_elevated(handle).unwrap_or(false)
        })
    }

    pub fn is_process_elevated(pid: u32) -> bool {
        use windows_sys::Win32::Foundation::{ERROR_ACCESS_DENIED, GetLastError};
        // SAFETY: read-only handle queried and closed immediately.
        unsafe {
            let handle: HANDLE = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if handle.is_null() {
                return GetLastError() == ERROR_ACCESS_DENIED && !is_current_process_elevated();
            }
            let result = match query_token_elevated(handle) {
                Some(elevated) => elevated,
                None => GetLastError() == ERROR_ACCESS_DENIED && !is_current_process_elevated(),
            };
            CloseHandle(handle);
            result
        }
    }

    fn nt_device_to_drive_path(nt_path: &str) -> String {
        use windows_sys::Win32::Storage::FileSystem::QueryDosDeviceW;
        for letter in b'A'..=b'Z' {
            let drive = [u16::from(letter), u16::from(b':'), 0];
            let mut target = [0u16; 260];
            // SAFETY: null-terminated 3-char drive device string and writable 260-u16 buffer.
            let len = unsafe { QueryDosDeviceW(drive.as_ptr(), target.as_mut_ptr(), target.len() as u32) };
            if len > 0 {
                let prefix = wide(&target[..len as usize]);
                if !prefix.is_empty()
                    && let Some(rest) = nt_path.strip_prefix(&prefix)
                {
                    return format!("{}:{rest}", letter as char);
                }
            }
        }
        nt_path.to_owned()
    }

    fn nt_process_image_path(pid: u32) -> Option<String> {
        use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
        #[repr(C)]
        struct UnicodeString {
            length: u16,
            maximum_length: u16,
            buffer: *mut u16,
        }
        #[repr(C)]
        struct SystemProcessIdInformation {
            process_id: usize,
            image_name: UnicodeString,
        }
        type NtQuerySystemInformationFn = unsafe extern "system" fn(
            u32,
            *mut core::ffi::c_void,
            u32,
            *mut u32,
        ) -> i32;
        static FN: std::sync::OnceLock<Option<NtQuerySystemInformationFn>> =
            std::sync::OnceLock::new();
        let query = (*FN.get_or_init(|| {
            // SAFETY: querying ntdll export address by null-terminated ANSI name.
            unsafe {
                let name: Vec<u16> = "ntdll.dll\0".encode_utf16().collect();
                let module = GetModuleHandleW(name.as_ptr());
                if module.is_null() {
                    return None;
                }
                let proc = GetProcAddress(module, c"NtQuerySystemInformation".as_ptr().cast());
                proc.map(|p| std::mem::transmute::<_, NtQuerySystemInformationFn>(p))
            }
        }))?;
        let mut buffer = [0u16; 1024];
        let mut info = SystemProcessIdInformation {
            process_id: pid as usize,
            image_name: UnicodeString {
                length: 0,
                maximum_length: (buffer.len() * std::mem::size_of::<u16>()) as u16,
                buffer: buffer.as_mut_ptr(),
            },
        };
        const SYSTEM_PROCESS_ID_INFORMATION: u32 = 88;
        // SAFETY: valid initialized SystemProcessIdInformation pointing into stack buffer.
        let status = unsafe {
            query(
                SYSTEM_PROCESS_ID_INFORMATION,
                (&mut info as *mut SystemProcessIdInformation).cast(),
                std::mem::size_of::<SystemProcessIdInformation>() as u32,
                std::ptr::null_mut(),
            )
        };
        if status < 0 || info.image_name.length == 0 {
            return None;
        }
        let units = (usize::from(info.image_name.length) / 2).min(buffer.len());
        let raw = String::from_utf16_lossy(&buffer[..units]);
        Some(nt_device_to_drive_path(&raw))
    }

    fn process_command_line(handle: HANDLE) -> Option<String> {
        use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
        #[repr(C)]
        struct UnicodeString {
            length: u16,
            maximum_length: u16,
            buffer: *mut u16,
        }
        type NtQueryInformationProcessFn = unsafe extern "system" fn(
            HANDLE,
            u32,
            *mut core::ffi::c_void,
            u32,
            *mut u32,
        ) -> i32;
        static FN: std::sync::OnceLock<Option<NtQueryInformationProcessFn>> =
            std::sync::OnceLock::new();
        let query = (*FN.get_or_init(|| {
            // SAFETY: querying ntdll export address by null-terminated ANSI name.
            unsafe {
                let name: Vec<u16> = "ntdll.dll\0".encode_utf16().collect();
                let module = GetModuleHandleW(name.as_ptr());
                if module.is_null() {
                    return None;
                }
                let proc = GetProcAddress(module, c"NtQueryInformationProcess".as_ptr().cast());
                proc.map(|p| std::mem::transmute::<_, NtQueryInformationProcessFn>(p))
            }
        }))?;
        const PROCESS_COMMAND_LINE_INFORMATION: u32 = 60;
        let mut storage = [0u64; 512];
        let mut ret_len: u32 = 0;
        // SAFETY: valid open process handle and 8-byte aligned buffer >= sizeof(UNICODE_STRING).
        let status = unsafe {
            query(
                handle,
                PROCESS_COMMAND_LINE_INFORMATION,
                storage.as_mut_ptr().cast(),
                (storage.len() * std::mem::size_of::<u64>()) as u32,
                &mut ret_len,
            )
        };
        if status < 0 {
            return None;
        }
        // SAFETY: NtQueryInformationProcess(ProcessCommandLineInformation) writes UNICODE_STRING at start of buffer.
        let header = unsafe { &*(storage.as_ptr().cast::<UnicodeString>()) };
        let byte_len = usize::from(header.length);
        if byte_len < std::mem::size_of::<u16>() || header.buffer.is_null() {
            return None;
        }
        let storage_start = storage.as_ptr() as usize;
        let storage_end = storage_start + std::mem::size_of_val(&storage);
        let buf_addr = header.buffer as usize;
        let buf_end = buf_addr.checked_add(byte_len)?;
        if buf_addr < storage_start
            || buf_end > storage_end
            || !buf_addr.is_multiple_of(std::mem::align_of::<u16>())
        {
            return None;
        }
        let units = byte_len / std::mem::size_of::<u16>();
        // SAFETY: verified above that `header.buffer` points within `storage`, is u16-aligned, and fits `units`.
        let slice = unsafe { std::slice::from_raw_parts(header.buffer, units) };
        Some(String::from_utf16_lossy(slice))
    }

    fn image_path_and_cmdline(pid: u32) -> (Option<String>, Option<String>) {
        // SAFETY: the handle is checked, used for queries and closed immediately.
        let (direct, cmdline) = unsafe {
            let handle: HANDLE = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if handle.is_null() {
                (None, None)
            } else {
                let mut buffer = [0u16; 1024];
                let mut length = buffer.len() as u32;
                let ok = QueryFullProcessImageNameW(handle, 0, buffer.as_mut_ptr(), &mut length);
                let path = (ok != 0 && length > 0).then(|| wide(&buffer[..length as usize]));
                let cmdline = process_command_line(handle);
                CloseHandle(handle);
                (path, cmdline)
            }
        };
        (direct.or_else(|| nt_process_image_path(pid)), cmdline)
    }

    pub fn running_processes() -> std::io::Result<Vec<Process>> {
        // SAFETY: the snapshot handle is checked and closed; the entry is initialised with its size as the API asks.
        unsafe {
            let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if snapshot == INVALID_HANDLE_VALUE {
                return Err(std::io::Error::last_os_error());
            }
            let mut entry: PROCESSENTRY32W = std::mem::zeroed();
            entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
            let mut out = Vec::new();
            let mut more = Process32FirstW(snapshot, &mut entry) != 0;
            while more && out.len() < MAX_PROCESSES {
                let name = wide(&entry.szExeFile);
                let pid = entry.th32ProcessID;
                if pid != 0 && !name.is_empty() {
                    let (path, cmdline) = image_path_and_cmdline(pid);
                    let path = path.unwrap_or_else(|| name.clone());
                    let elevated = is_process_elevated(pid);
                    out.push(Process {
                        pid,
                        name,
                        path,
                        cmdline,
                        elevated,
                    });
                }
                more = Process32NextW(snapshot, &mut entry) != 0;
            }
            CloseHandle(snapshot);
            Ok(out)
        }
    }

    /// Top-level visible window info: `(pid, area, titled)`, excluding cloaked or tool windows.
    unsafe fn window_info(window: *mut core::ffi::c_void) -> Option<(u32, i64, bool)> {
        use windows_sys::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            GWL_EXSTYLE, GetWindowLongW, IsIconic, WS_EX_APPWINDOW, WS_EX_TOOLWINDOW,
        };
        // SAFETY: caller passes a valid window handle enumerated by `EnumWindows`.
        unsafe {
            if IsWindowVisible(window) == 0 || !GetWindow(window, GW_OWNER).is_null() {
                return None;
            }
            let mut cloaked = 0u32;
            if DwmGetWindowAttribute(
                window,
                DWMWA_CLOAKED as u32,
                (&mut cloaked as *mut u32).cast(),
                core::mem::size_of::<u32>() as u32,
            ) == 0
                && cloaked != 0
            {
                return None;
            }
            let ex_style = GetWindowLongW(window, GWL_EXSTYLE) as u32;
            if (ex_style & WS_EX_TOOLWINDOW) != 0 && (ex_style & WS_EX_APPWINDOW) == 0 {
                return None;
            }
            let mut pid = 0u32;
            GetWindowThreadProcessId(window, &mut pid);
            if pid == 0 {
                return None;
            }
            let titled = GetWindowTextLengthW(window) > 0;
            if IsIconic(window) != 0 {
                return titled.then_some((pid, 1, true));
            }
            let mut rect: RECT = std::mem::zeroed();
            if GetWindowRect(window, &mut rect) == 0 {
                return None;
            }
            let width = i64::from(rect.right - rect.left);
            let height = i64::from(rect.bottom - rect.top);
            if width < 64 || height < 64 {
                return None;
            }
            Some((pid, width * height, titled))
        }
    }

    unsafe extern "system" fn each_window(window: *mut core::ffi::c_void, param: isize) -> i32 {
        // SAFETY: `param` is the address of the set `visible_window_pids` passes to `EnumWindows` below.
        unsafe {
            let pids = &mut *(param as *mut HashSet<u32>);
            if let Some((pid, area, titled)) = window_info(window)
                && (titled || area >= 320 * 200)
            {
                pids.insert(pid);
            }
        }
        1
    }

    struct Search {
        pid: u32,
        best: Option<(bool, i64, u64)>,
    }

    unsafe extern "system" fn each_candidate(window: *mut core::ffi::c_void, param: isize) -> i32 {
        // SAFETY: `param` is the address of the `Search` that `main_window` passes to `EnumWindows` below.
        unsafe {
            let search = &mut *(param as *mut Search);
            let Some((pid, area, titled)) = window_info(window) else {
                return 1;
            };
            if pid != search.pid {
                return 1;
            }
            if search
                .best
                .is_none_or(|(best_titled, best_area, _)| (titled, area) > (best_titled, best_area))
            {
                search.best = Some((titled, area, window as usize as u64));
            }
        }
        1
    }

    pub fn main_window(pid: u32) -> Option<u64> {
        let mut search = Search { pid, best: None };
        // SAFETY: the callback only touches `search`, which outlives the call.
        unsafe {
            EnumWindows(Some(each_candidate), &mut search as *mut Search as isize);
        }
        search.best.map(|(_, _, window)| window)
    }

    pub fn foreground_pid() -> Option<u32> {
        // SAFETY: both calls only read window state.
        unsafe {
            let window = GetForegroundWindow();
            if window.is_null() {
                return None;
            }
            let mut pid = 0u32;
            GetWindowThreadProcessId(window, &mut pid);
            (pid != 0).then_some(pid)
        }
    }

    pub fn visible_window_pids() -> HashSet<u32> {
        let mut pids = HashSet::new();
        // SAFETY: the callback only touches the set behind the pointer, which outlives the call.
        unsafe {
            EnumWindows(Some(each_window), &mut pids as *mut HashSet<u32> as isize);
        }
        pids
    }

    /// How long the process has been running, from `GetProcessTimes` (`None` if access is denied).
    pub fn process_age(pid: u32) -> Option<std::time::Duration> {
        use std::mem::zeroed;
        use std::time::{Duration, SystemTime, UNIX_EPOCH};
        use windows_sys::Win32::Foundation::FILETIME;
        use windows_sys::Win32::System::Threading::GetProcessTimes;

        // SAFETY: `handle` is checked, used only for `GetProcessTimes`, and closed before return.
        unsafe {
            let handle: HANDLE = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if handle.is_null() {
                return None;
            }
            let mut created: FILETIME = zeroed();
            let mut exited: FILETIME = zeroed();
            let mut kernel: FILETIME = zeroed();
            let mut user: FILETIME = zeroed();
            let ok = GetProcessTimes(handle, &mut created, &mut exited, &mut kernel, &mut user);
            CloseHandle(handle);
            if ok == 0 {
                return None;
            }
            let created_ticks =
                (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime);
            let now_unix = SystemTime::now().duration_since(UNIX_EPOCH).ok()?;
            // Windows FILETIME epoch (1601-01-01) to Unix epoch (1970-01-01) in 100-ns intervals.
            const UNIX_EPOCH_IN_100NS: u64 = 116_444_736_000_000_000;
            let now_ticks = UNIX_EPOCH_IN_100NS
                .saturating_add(now_unix.as_secs().saturating_mul(10_000_000))
                .saturating_add(u64::from(now_unix.subsec_nanos() / 100));
            let age_100ns = now_ticks.saturating_sub(created_ticks);
            Some(Duration::from_nanos(age_100ns.saturating_mul(100)))
        }
    }

    fn reg_read_u32(hkey: windows_sys::Win32::System::Registry::HKEY, value_name: &[u16]) -> Option<u32> {
        use windows_sys::Win32::System::Registry::{REG_DWORD, RegQueryValueExW};
        let mut kind = 0u32;
        let mut data = 0u32;
        let mut size = std::mem::size_of::<u32>() as u32;
        // SAFETY: valid open HKEY and aligned u32 output buffer.
        let status = unsafe {
            RegQueryValueExW(
                hkey,
                value_name.as_ptr(),
                std::ptr::null(),
                &mut kind,
                (&mut data as *mut u32).cast(),
                &mut size,
            )
        };
        (status == 0 && kind == REG_DWORD && size == 4).then_some(data)
    }

    pub fn steam_running_app_ids() -> Vec<u32> {
        use windows_sys::Win32::System::Registry::{
            HKEY_CURRENT_USER, KEY_READ, RegCloseKey, RegOpenKeyExW,
        };
        let mut ids = Vec::new();
        // SAFETY: read-only HKCU Steam key opened and closed promptly.
        // Only read `RunningAppID` (reset by Steam to 0 when no game is running); per-app
        // `Apps\<id>\Running` flags are routinely left stuck at 1 after crashes or unclean exits.
        unsafe {
            let steam_subkey: Vec<u16> = "Software\\Valve\\Steam\0".encode_utf16().collect();
            let mut steam_key = std::ptr::null_mut();
            if RegOpenKeyExW(
                HKEY_CURRENT_USER,
                steam_subkey.as_ptr(),
                0,
                KEY_READ,
                &mut steam_key,
            ) == 0
            {
                let val_name: Vec<u16> = "RunningAppID\0".encode_utf16().collect();
                if let Some(app_id) = reg_read_u32(steam_key, &val_name)
                    && app_id != 0
                {
                    ids.push(app_id);
                }
                let _ = RegCloseKey(steam_key);
            }
        }
        ids
    }

    unsafe extern "system" fn each_window_title(
        window: *mut core::ffi::c_void,
        param: isize,
    ) -> i32 {
        use windows_sys::Win32::UI::WindowsAndMessaging::GetWindowTextW;
        // SAFETY: `param` points to `&mut HashMap<u32, String>` passed to `EnumWindows`.
        unsafe {
            let titles = &mut *(param as *mut HashMap<u32, String>);
            if let Some((pid, _, true)) = window_info(window) {
                let mut buf = [0u16; 256];
                let len = GetWindowTextW(window, buf.as_mut_ptr(), buf.len() as i32);
                if len > 0 {
                    let title = wide(&buf[..len as usize]);
                    if !title.trim().is_empty() {
                        titles.entry(pid).or_insert(title);
                    }
                }
            }
        }
        1
    }

    pub fn window_titles_by_pid() -> HashMap<u32, String> {
        let mut titles = HashMap::new();
        // SAFETY: callback reads visible windows into `titles` for the duration of `EnumWindows`.
        unsafe {
            EnumWindows(Some(each_window_title), (&mut titles as *mut HashMap<u32, String>) as isize);
        }
        titles
    }
}

/// Linux: the process table is `/proc`. A process's image is where its `exe` link points (a kernel thread or another
/// user's process has none readable, and keeps the short `comm` name); windows are the display server's, so the window
/// questions have no answer here.
#[cfg(target_os = "linux")]
mod native {
    use super::{MAX_PROCESSES, Process};
    use std::collections::{HashMap, HashSet};
    use std::path::Path;

    pub fn running_processes() -> std::io::Result<Vec<Process>> {
        let mut found = Vec::new();
        for entry in std::fs::read_dir("/proc")?.flatten() {
            if found.len() >= MAX_PROCESSES {
                break;
            }
            let Some(pid) = entry
                .file_name()
                .to_str()
                .and_then(|name| name.parse::<u32>().ok())
            else {
                continue;
            };
            let dir = entry.path();
            let (name, path) = match std::fs::read_link(dir.join("exe")) {
                Ok(exe) => {
                    let path = exe
                        .to_string_lossy()
                        .trim_end_matches(" (deleted)")
                        .to_owned();
                    let name = Path::new(&path)
                        .file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                        .unwrap_or_else(|| path.clone());
                    (name, path)
                }
                Err(_) => {
                    let Ok(comm) = std::fs::read_to_string(dir.join("comm")) else {
                        continue;
                    };
                    let name = comm.trim_end().to_owned();
                    (name.clone(), name)
                }
            };
            if name.is_empty() {
                continue;
            }
            found.push(Process {
                pid,
                name,
                path,
                cmdline: None,
                elevated: false,
            });
        }
        Ok(found)
    }

    pub fn visible_window_pids() -> HashSet<u32> {
        HashSet::new()
    }

    pub fn foreground_pid() -> Option<u32> {
        None
    }

    pub fn main_window(_pid: u32) -> Option<u64> {
        None
    }

    /// `/proc/<pid>` is made when the process starts.
    pub fn process_age(pid: u32) -> Option<std::time::Duration> {
        std::fs::metadata(format!("/proc/{pid}"))
            .and_then(|meta| meta.modified())
            .ok()?
            .elapsed()
            .ok()
    }

    pub fn is_process_elevated(_pid: u32) -> bool {
        false
    }

    pub fn is_current_process_elevated() -> bool {
        false
    }

    pub fn steam_running_app_ids() -> Vec<u32> {
        Vec::new()
    }

    pub fn window_titles_by_pid() -> HashMap<u32, String> {
        HashMap::new()
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
mod native {
    use super::Process;
    use std::collections::{HashMap, HashSet};

    pub fn running_processes() -> std::io::Result<Vec<Process>> {
        Ok(Vec::new())
    }

    pub fn visible_window_pids() -> HashSet<u32> {
        HashSet::new()
    }

    pub fn foreground_pid() -> Option<u32> {
        None
    }

    pub fn main_window(_pid: u32) -> Option<u64> {
        None
    }

    pub fn process_age(_pid: u32) -> Option<std::time::Duration> {
        None
    }

    pub fn is_process_elevated(_pid: u32) -> bool {
        false
    }

    pub fn is_current_process_elevated() -> bool {
        false
    }

    pub fn steam_running_app_ids() -> Vec<u32> {
        Vec::new()
    }

    pub fn window_titles_by_pid() -> HashMap<u32, String> {
        HashMap::new()
    }
}

#[cfg(all(test, any(windows, target_os = "linux")))]
mod tests {
    use super::*;

    /// The scanner finds this very test process by its pid, with a path that ends in its own image name.
    #[test]
    fn the_scanner_finds_its_own_process() {
        let list = running_processes().expect("the process table reads");
        let me = std::process::id();
        let mine = list
            .iter()
            .find(|process| process.pid == me)
            .expect("this process is listed");
        let exe = std::env::current_exe().unwrap();
        assert!(
            mine.path
                .to_lowercase()
                .ends_with(&exe.file_name().unwrap().to_string_lossy().to_lowercase())
        );
        assert!(list.len() <= MAX_PROCESSES);
    }

    #[test]
    fn process_age_reads_current_process() {
        assert!(super::process_age(std::process::id()).is_some());
    }
}
