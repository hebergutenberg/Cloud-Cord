//! COM and Media Foundation start-up held by the thread that owns the objects.
//!
//! Adapted from the `Runtime` guards in Serein's `crates/discord-voice/src/camera/windows.rs` and
//! `crates/platform/src/video/media_foundation.rs` (MIT OR Apache-2.0). Locals holding COM objects must be declared
//! after the guard so they release first; the guard is `!Send` because both calls belong to one thread.
#![allow(unsafe_code)]

use crate::{Error, Result};
use std::{marker::PhantomData, rc::Rc};
use windows::Win32::{
    Foundation::RPC_E_CHANGED_MODE,
    Media::MediaFoundation::{MF_VERSION, MFSTARTUP_NOSOCKET, MFShutdown, MFStartup},
    System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize},
};

/// `com` is whether this guard joined COM and so leaves it again on drop.
pub(crate) struct Runtime {
    com: bool,
    _thread: PhantomData<Rc<()>>,
}

impl Runtime {
    pub(crate) fn open() -> Result<Self> {
        // SAFETY: balanced by Drop on the same thread; a failed MFStartup undoes the COM call before returning.
        unsafe {
            let joined = CoInitializeEx(None, COINIT_MULTITHREADED);
            // A thread already in a single-threaded apartment (the UI thread, which gpui joins through
            // `OleInitialize`) answers RPC_E_CHANGED_MODE. COM is usable there as it is, and Media Foundation starts
            // in either apartment, so the guard runs on it without joining or leaving COM.
            let com = if joined == RPC_E_CHANGED_MODE {
                false
            } else {
                joined.ok().map_err(|e| {
                    Error::unavailable(format!("COM could not start on this thread: {e}"))
                })?;
                true
            };
            if let Err(e) = MFStartup(MF_VERSION, MFSTARTUP_NOSOCKET) {
                if com {
                    CoUninitialize();
                }
                return Err(Error::unavailable(format!(
                    "Windows Media Foundation is unavailable (Windows N needs the Media Feature Pack): {e}"
                )));
            }
            Ok(Self {
                com,
                _thread: PhantomData,
            })
        }
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        // SAFETY: balanced with `open` on this thread, after every COM object of the owner has dropped.
        unsafe {
            let _ = MFShutdown();
            if self.com {
                CoUninitialize();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Com::COINIT_APARTMENTTHREADED;

    /// The UI thread is a single-threaded apartment (gpui calls `OleInitialize`); Media Foundation still has to start
    /// there, and the thread's own COM must survive the guard.
    #[test]
    fn opens_on_a_single_threaded_apartment_and_leaves_its_com_alone() {
        std::thread::spawn(|| {
            // SAFETY: balanced below on this thread.
            unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }
                .ok()
                .expect("STA");
            {
                let runtime = Runtime::open();
                assert!(runtime.is_ok(), "{:?}", runtime.err());
            }
            // The apartment is still the thread's: joining it again as STA is S_FALSE, not RPC_E_CHANGED_MODE.
            // SAFETY: balanced below; two CoUninitialize for two successful CoInitializeEx.
            let again = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
            assert!(again.is_ok(), "{again:?}");
            unsafe {
                CoUninitialize();
                CoUninitialize();
            }
        })
        .join()
        .unwrap();
    }
}
