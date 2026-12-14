//! Linux key numbers against the Windows virtual keys a keybind stores (`[deviceType, code, platform]` with the
//! Windows code, as the recorder writes on every platform). X11 hands over evdev codes (plus 8) and the desktop portal
//! wants xkb key names, so both directions are tables here. Pure: nothing touches the system.

use crate::{KEYBOARD_KEY, KEYBOARD_MODIFIER_KEY, MOUSE_BUTTON, Part};

const SHIFT: (u32, u32) = (160, 161);
const CTRL: (u32, u32) = (162, 163);
const ALT: (u32, u32) = (164, 165);
const LOGO: (u32, u32) = (91, 92);

/// `linux/input-event-codes.h` key codes and the Windows virtual key each one is.
const EVDEV: &[(u32, u32)] = &[
    (1, 27),    // ESC
    (2, 49),    // 1
    (3, 50),    // 2
    (4, 51),    // 3
    (5, 52),    // 4
    (6, 53),    // 5
    (7, 54),    // 6
    (8, 55),    // 7
    (9, 56),    // 8
    (10, 57),   // 9
    (11, 48),   // 0
    (12, 189),  // MINUS
    (13, 187),  // EQUAL
    (14, 8),    // BACKSPACE
    (15, 9),    // TAB
    (16, 81),   // Q
    (17, 87),   // W
    (18, 69),   // E
    (19, 82),   // R
    (20, 84),   // T
    (21, 89),   // Y
    (22, 85),   // U
    (23, 73),   // I
    (24, 79),   // O
    (25, 80),   // P
    (26, 219),  // LEFTBRACE
    (27, 221),  // RIGHTBRACE
    (28, 13),   // ENTER
    (29, 162),  // LEFTCTRL
    (30, 65),   // A
    (31, 83),   // S
    (32, 68),   // D
    (33, 70),   // F
    (34, 71),   // G
    (35, 72),   // H
    (36, 74),   // J
    (37, 75),   // K
    (38, 76),   // L
    (39, 186),  // SEMICOLON
    (40, 222),  // APOSTROPHE
    (41, 192),  // GRAVE
    (42, 160),  // LEFTSHIFT
    (43, 220),  // BACKSLASH
    (44, 90),   // Z
    (45, 88),   // X
    (46, 67),   // C
    (47, 86),   // V
    (48, 66),   // B
    (49, 78),   // N
    (50, 77),   // M
    (51, 188),  // COMMA
    (52, 190),  // DOT
    (53, 191),  // SLASH
    (54, 161),  // RIGHTSHIFT
    (55, 106),  // KPASTERISK
    (56, 164),  // LEFTALT
    (57, 32),   // SPACE
    (58, 20),   // CAPSLOCK
    (59, 112),  // F1
    (60, 113),  // F2
    (61, 114),  // F3
    (62, 115),  // F4
    (63, 116),  // F5
    (64, 117),  // F6
    (65, 118),  // F7
    (66, 119),  // F8
    (67, 120),  // F9
    (68, 121),  // F10
    (69, 144),  // NUMLOCK
    (70, 145),  // SCROLLLOCK
    (71, 103),  // KP7
    (72, 104),  // KP8
    (73, 105),  // KP9
    (74, 109),  // KPMINUS
    (75, 100),  // KP4
    (76, 101),  // KP5
    (77, 102),  // KP6
    (78, 107),  // KPPLUS
    (79, 97),   // KP1
    (80, 98),   // KP2
    (81, 99),   // KP3
    (82, 96),   // KP0
    (83, 110),  // KPDOT
    (86, 226),  // 102ND
    (87, 122),  // F11
    (88, 123),  // F12
    (96, 13),   // KPENTER
    (97, 163),  // RIGHTCTRL
    (98, 111),  // KPSLASH
    (99, 44),   // SYSRQ
    (100, 165), // RIGHTALT
    (102, 36),  // HOME
    (103, 38),  // UP
    (104, 33),  // PAGEUP
    (105, 37),  // LEFT
    (106, 39),  // RIGHT
    (107, 35),  // END
    (108, 40),  // DOWN
    (109, 34),  // PAGEDOWN
    (110, 45),  // INSERT
    (111, 46),  // DELETE
    (113, 173), // MUTE
    (114, 174), // VOLUMEDOWN
    (115, 175), // VOLUMEUP
    (117, 226), // KPEQUAL, the recorder's "numpad ="
    (119, 19),  // PAUSE
    (125, 91),  // LEFTMETA
    (126, 92),  // RIGHTMETA
    (127, 93),  // COMPOSE (the menu key)
    (163, 176), // NEXTSONG
    (164, 179), // PLAYPAUSE
    (165, 177), // PREVIOUSSONG
    (166, 178), // STOPCD
    (183, 124), // F13
    (184, 125), // F14
    (185, 126), // F15
    (186, 127), // F16
    (187, 128), // F17
    (188, 129), // F18
    (189, 130), // F19
    (190, 131), // F20
    (191, 132), // F21
    (192, 133), // F22
    (193, 134), // F23
    (194, 135), // F24
];

/// The Windows virtual key of an evdev key code; `None` for keys a keybind cannot name.
pub fn windows_key(evdev: u32) -> Option<u32> {
    EVDEV
        .iter()
        .find(|(code, _)| *code == evdev)
        .map(|(_, vk)| *vk)
}

/// The Windows button number (right 1, middle 2, X1 3, X2 4) of an X11 button; the primary button and the wheel are
/// none, as the recorder ignores them.
pub fn windows_button(x11: u32) -> Option<u32> {
    match x11 {
        3 => Some(1),
        2 => Some(2),
        8 => Some(3),
        9 => Some(4),
        _ => None,
    }
}

/// The xkb key name the desktop portal reads in a `preferred_trigger`, for a key that is not a modifier.
fn keysym_name(vk: u32) -> Option<String> {
    let name = match vk {
        65..=90 => return Some(char::from(vk as u8).to_ascii_lowercase().to_string()),
        48..=57 => return Some(char::from(vk as u8).to_string()),
        112..=135 => return Some(format!("F{}", vk - 111)),
        96..=105 => return Some(format!("KP_{}", vk - 96)),
        8 => "BackSpace",
        9 => "Tab",
        13 => "Return",
        19 => "Pause",
        20 => "Caps_Lock",
        27 => "Escape",
        32 => "space",
        33 => "Prior",
        34 => "Next",
        35 => "End",
        36 => "Home",
        37 => "Left",
        38 => "Up",
        39 => "Right",
        40 => "Down",
        44 => "Print",
        45 => "Insert",
        46 => "Delete",
        93 => "Menu",
        106 => "KP_Multiply",
        107 => "KP_Add",
        109 => "KP_Subtract",
        110 => "KP_Decimal",
        111 => "KP_Divide",
        144 => "Num_Lock",
        145 => "Scroll_Lock",
        173 => "XF86AudioMute",
        174 => "XF86AudioLowerVolume",
        175 => "XF86AudioRaiseVolume",
        176 => "XF86AudioNext",
        177 => "XF86AudioPrev",
        178 => "XF86AudioStop",
        179 => "XF86AudioPlay",
        186 => "semicolon",
        187 => "equal",
        188 => "comma",
        189 => "minus",
        190 => "period",
        191 => "slash",
        192 => "grave",
        219 => "bracketleft",
        220 => "backslash",
        221 => "bracketright",
        222 => "apostrophe",
        226 => "less",
        _ => return None,
    };
    Some(name.to_owned())
}

fn is(pair: (u32, u32), code: u32) -> bool {
    code == pair.0 || code == pair.1
}

/// The portal's form of a keybind (`CTRL+ALT+m`, modifiers in the order the specification lists them), or `None` when
/// it cannot say it: a mouse button, a gamepad, more than one main key, or modifiers alone. The desktop then lets the
/// user choose the trigger.
pub fn portal_trigger(shortcut: &[Part]) -> Option<String> {
    let mut modifiers = [false; 4];
    let mut main = None;
    for &[kind, code, _] in shortcut {
        if kind == MOUSE_BUTTON || (kind != KEYBOARD_KEY && kind != KEYBOARD_MODIFIER_KEY) {
            return None;
        }
        let slot = [CTRL, ALT, SHIFT, LOGO]
            .iter()
            .position(|&pair| is(pair, code))
            .or(match code {
                17 => Some(0),
                18 => Some(1),
                16 => Some(2),
                _ => None,
            });
        match slot {
            Some(slot) => modifiers[slot] = true,
            None if main.is_none() => main = Some(keysym_name(code)?),
            None => return None,
        }
    }
    let main = main?;
    let mut trigger = String::new();
    for (held, name) in modifiers.iter().zip(["CTRL", "ALT", "SHIFT", "LOGO"]) {
        if *held {
            trigger.push_str(name);
            trigger.push('+');
        }
    }
    trigger.push_str(&main);
    Some(trigger)
}

/// Whether any part of the keybind is a mouse button, which the portal cannot bind.
pub fn has_mouse_part(shortcut: &[Part]) -> bool {
    shortcut.iter().any(|part| part[0] == MOUSE_BUTTON)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(code: u32) -> Part {
        [KEYBOARD_KEY, code, 1]
    }

    #[test]
    fn evdev_codes_become_the_recorder_s_windows_keys() {
        assert_eq!(windows_key(30), Some(65), "A");
        assert_eq!(windows_key(29), Some(162), "left control");
        assert_eq!(windows_key(100), Some(165), "right alt");
        assert_eq!(windows_key(67), Some(120), "F9");
        assert_eq!(windows_key(96), Some(13), "keypad enter is enter");
        assert_eq!(windows_key(0), None);
        assert_eq!(windows_button(1), None, "the primary button is ignored");
        assert_eq!(windows_button(8), Some(3));
    }

    #[test]
    fn every_evdev_key_is_listed_once() {
        for (at, (code, _)) in EVDEV.iter().enumerate() {
            assert!(
                EVDEV[at + 1..].iter().all(|(other, _)| other != code),
                "{code} twice"
            );
        }
    }

    #[test]
    fn triggers_name_the_modifiers_in_order_and_the_key_by_its_xkb_name() {
        assert_eq!(
            portal_trigger(&[key(164), key(162), key(77)]).as_deref(),
            Some("CTRL+ALT+m")
        );
        assert_eq!(
            portal_trigger(&[[KEYBOARD_MODIFIER_KEY, 161, 1], key(120)]).as_deref(),
            Some("SHIFT+F9")
        );
        assert_eq!(portal_trigger(&[key(192)]).as_deref(), Some("grave"));
        assert_eq!(
            portal_trigger(&[key(91), key(32)]).as_deref(),
            Some("LOGO+space")
        );
        assert_eq!(portal_trigger(&[key(102)]).as_deref(), Some("KP_6"));
    }

    #[test]
    fn triggers_the_portal_cannot_say_are_left_to_the_desktop() {
        assert_eq!(portal_trigger(&[]), None);
        assert_eq!(portal_trigger(&[key(162)]), None, "a lone modifier");
        assert_eq!(portal_trigger(&[key(65), key(66)]), None, "two main keys");
        assert_eq!(portal_trigger(&[[MOUSE_BUTTON, 3, 1]]), None);
        assert_eq!(portal_trigger(&[key(229)]), None, "no xkb name");
    }
}
