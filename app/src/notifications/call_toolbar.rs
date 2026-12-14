//! The four call controls below the main window's Windows taskbar thumbnail.
use crate::tray::{Action, Voice};
use windows::{
    Win32::{
        Foundation::{E_FAIL, HWND},
        UI::{
            Shell::{
                ITaskbarList3, THB_FLAGS, THB_ICON, THB_TOOLTIP, THBF_DISABLED, THBF_ENABLED,
                THBF_HIDDEN, THUMBBUTTON,
            },
            WindowsAndMessaging::{DestroyIcon, GetSystemMetrics, HICON, SM_CXICON},
        },
    },
    core::{Error, Result},
};

const ACTIONS: [Action; 4] = [
    Action::Camera,
    Action::Mute,
    Action::Deafen,
    Action::Disconnect,
];

pub(crate) fn action(id: u16) -> Option<Action> {
    ACTIONS.into_iter().find(|a| *a as u16 == id)
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Buttons {
    connected: bool,
    camera: bool,
    muted: bool,
    deafened: bool,
    mute_locked: bool,
    deaf_locked: bool,
    locale_generation: u64,
}

impl Buttons {
    pub(super) fn from_voice(v: Voice) -> Self {
        if !v.connected {
            return Self::default();
        }
        Self {
            connected: true,
            camera: v.camera,
            muted: v.self_mute || v.server_mute || v.suppressed,
            deafened: v.self_deaf || v.server_deaf,
            mute_locked: v.server_mute || v.suppressed,
            deaf_locked: v.server_deaf,
            locale_generation: dc_intl::generation(),
        }
    }
}

struct Icon(HICON);
impl Drop for Icon {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyIcon(self.0);
        }
    }
}

/// Use the call overlay's glyphs at the size requested by the shell. Tint their alpha masks
/// a neutral grey that is visible on both light and dark taskbars.
fn icon(svg: &[u8], size: u32) -> Result<Icon> {
    use resvg::{tiny_skia, usvg};
    let tree = usvg::Tree::from_data(svg, &usvg::Options::default())
        .map_err(|_| Error::new(E_FAIL, "invalid call icon"))?;
    let mut image = tiny_skia::Pixmap::new(size, size)
        .ok_or_else(|| Error::new(E_FAIL, "invalid call icon size"))?;
    let scale = size as f32 / tree.size().width();
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(scale, scale),
        &mut image.as_mut(),
    );
    for pixel in image.data_mut().as_chunks_mut::<4>().0 {
        let gray = (u16::from(pixel[3]) * 156 / 255) as u8;
        pixel[..3].fill(gray);
    }
    super::native_icon::create(size as i32, image.data()).map(Icon)
}

#[derive(Default)]
pub(super) struct Toolbar {
    applied: Option<Buttons>,
}

impl Toolbar {
    pub(super) fn apply(&mut self, api: &ITaskbarList3, hwnd: HWND, state: Buttons) -> Result<()> {
        if self.applied == Some(state) || (self.applied.is_none() && !state.connected) {
            return Ok(());
        }
        macro_rules! glyph {
            ($name:literal) => {
                include_bytes!(concat!("../../assets/icons/overlay_", $name, ".svg")).as_slice()
            };
        }
        let specs = [
            if state.camera {
                (glyph!("video"), "Turn Off Camera", true)
            } else {
                (glyph!("video_slash"), "Turn On Camera", true)
            },
            if state.muted {
                (glyph!("microphone_slash"), "Unmute", !state.mute_locked)
            } else {
                (glyph!("microphone"), "Mute", true)
            },
            if state.deafened {
                (glyph!("headphones_slash"), "Undeafen", !state.deaf_locked)
            } else {
                (glyph!("headphones"), "Deafen", true)
            },
            (glyph!("phone_hang_up"), "Disconnect", true),
        ];
        let size = unsafe { GetSystemMetrics(SM_CXICON) }.max(1) as u32;
        let mut icons = Vec::with_capacity(4);
        let mut buttons = [THUMBBUTTON::default(); 4];
        for ((button, action), (svg, label, enabled)) in buttons.iter_mut().zip(ACTIONS).zip(specs)
        {
            button.iId = action as u32;
            button.dwMask = THB_FLAGS;
            button.dwFlags = THBF_HIDDEN;
            if state.connected {
                let image = icon(svg, size)?;
                button.hIcon = image.0;
                icons.push(image);
                button.dwMask |= THB_ICON | THB_TOOLTIP;
                button.dwFlags = if enabled { THBF_ENABLED } else { THBF_DISABLED };
                let mut tip = [0; 260];
                for (dst, unit) in tip[..259].iter_mut().zip(dc_intl::tr(label).encode_utf16()) {
                    *dst = unit;
                }
                button.szTip = tip;
            }
        }
        unsafe {
            if self.applied.is_some() {
                api.ThumbBarUpdateButtons(hwnd, &buttons)?;
            } else {
                // A new session may reuse an HWND whose previous session hid its toolbar.
                api.ThumbBarAddButtons(hwnd, &buttons)
                    .or_else(|_| api.ThumbBarUpdateButtons(hwnd, &buttons))?;
            }
        }
        self.applied = Some(state);
        Ok(())
    }
}
