//! Which keys and mouse buttons are down, and whether they make up a keybind. Pure state: the Windows hook feeds it
//! raw events and nothing here touches the system.
//!
//! A keybind is the official `[deviceType, code, platform]` list (module 650583): keyboard codes are Windows virtual
//! keys, mouse codes are the native input's button numbers. Push to talk is held while every part of the keybind is
//! down (`CC` in module 596339 tracks held binds), and released as soon as one is let go.

/// `KEYBOARD_KEY`, `MOUSE_BUTTON`, `KEYBOARD_MODIFIER_KEY`, `GAMEPAD_BUTTON` (650583 `zY`).
pub const KEYBOARD_KEY: u32 = 0;
pub const MOUSE_BUTTON: u32 = 1;
pub const KEYBOARD_MODIFIER_KEY: u32 = 2;
pub const GAMEPAD_BUTTON: u32 = 3;

/// One part of a keybind: `[deviceType, code, platform]`.
pub type Part = [u32; 3];

/// Left and right of each modifier: shift, control, alt, windows.
const MODIFIER_PAIRS: [(u32, u32); 4] = [(160, 161), (162, 163), (164, 165), (91, 92)];

/// Shift, control, alt and windows, in any of their left, right or generic codes.
fn is_modifier(code: u32) -> bool {
    matches!(code, 16..=18) || MODIFIER_PAIRS.iter().any(|&(l, r)| code == l || code == r)
}

/// Whether shortcut key `code` is satisfied by the currently held virtual-key codes.
///
/// Side-specific modifiers (`160..=165`, `91`, `92`) match strictly; legacy generic codes
/// (`16`, `17`, `18`) match either side for backward compatibility.
pub fn key_matches(code: u32, held: &[u32]) -> bool {
    match code {
        16 => held.contains(&16) || held.contains(&160) || held.contains(&161),
        17 => held.contains(&17) || held.contains(&162) || held.contains(&163),
        18 => held.contains(&18) || held.contains(&164) || held.contains(&165),
        _ => held.contains(&code),
    }
}

/// A part that is not a modifier key: a letter, a function key, a mouse button.
fn is_main(part: &Part) -> bool {
    match part[0] {
        KEYBOARD_KEY | KEYBOARD_MODIFIER_KEY => !is_modifier(part[1]),
        MOUSE_BUTTON => true,
        _ => false,
    }
}

#[derive(Clone, Debug, Default)]
pub struct Matcher {
    shortcut: Vec<Part>,
    keys: Vec<u32>,
    buttons: Vec<u32>,
    held: bool,
    /// Set when a modifier+main combo fires; cleared only when a main part releases or the state resets,
    /// so a bouncing modifier cannot refire the combo.
    latched: bool,
    /// When true on a modifier+main combo, only a main-part press (`is_main`) can transition `held` from false
    /// to true; pressing a modifier while the main key is held or stuck will not fire the shortcut.
    trigger_on_main: bool,
}

impl Matcher {
    pub fn new(shortcut: Vec<Part>) -> Self {
        Self {
            shortcut,
            ..Self::default()
        }
    }

    pub fn is_held(&self) -> bool {
        self.held
    }

    /// Requires a main key/button press (`is_main`) to trigger a modifier+main combo, preventing modifier-only
    /// spam from firing action keybinds like `Alt+C`.
    pub fn set_trigger_on_main(&mut self, enabled: bool) {
        self.trigger_on_main = enabled;
    }

    /// A new keybind. Returns the new held state when it changed.
    pub fn set_shortcut(&mut self, shortcut: Vec<Part>) -> Option<bool> {
        if self.shortcut == shortcut {
            return None;
        }
        self.shortcut = shortcut;
        self.latched = false;
        self.refresh(false, false)
    }

    /// A key went down or up (a Windows virtual key code).
    pub fn key(&mut self, code: u32, down: bool) -> Option<bool> {
        set(&mut self.keys, code, down);
        self.refresh(true, down && !is_modifier(code))
    }

    /// A mouse button went down or up (the native button number).
    pub fn button(&mut self, code: u32, down: bool) -> Option<bool> {
        set(&mut self.buttons, code, down);
        self.refresh(true, down)
    }

    /// Currently depressed virtual key codes.
    pub fn held_keys(&self) -> &[u32] {
        &self.keys
    }

    /// Force a key state to released without modifying other held keys.
    pub fn force_up(&mut self, code: u32) -> Option<bool> {
        self.key(code, false)
    }

    /// Forget everything that was down, as when the hook stops.
    pub fn release_all(&mut self) -> Option<bool> {
        self.keys.clear();
        self.buttons.clear();
        self.latched = false;
        self.refresh(true, false)
    }

    fn key_down(&self, code: u32) -> bool {
        key_matches(code, &self.keys)
    }

    fn part_down(&self, [kind, code, _]: &Part) -> bool {
        match *kind {
            KEYBOARD_KEY | KEYBOARD_MODIFIER_KEY => self.key_down(*code),
            MOUSE_BUTTON => self.buttons.contains(code),
            // No gamepad input is read.
            _ => false,
        }
    }

    /// A combo is held while every part is down and releases as soon as any part goes up (matching push-to-talk
    /// behaviour), while a modifier+main combo latches on down until a main part goes up so a modifier bounce while
    /// the main key stays held cannot refire the combo.
    fn refresh(&mut self, latch: bool, triggered_by_main: bool) -> Option<bool> {
        let all =
            !self.shortcut.is_empty() && self.shortcut.iter().all(|part| self.part_down(part));
        let combo =
            self.shortcut.iter().any(is_main) && self.shortcut.iter().any(|part| !is_main(part));
        let mains_down = combo
            && self
                .shortcut
                .iter()
                .filter(|part| is_main(part))
                .all(|part| self.part_down(part));
        if !latch || !mains_down {
            self.latched = false;
        }
        let held = if all {
            if self.held {
                true
            } else if combo && (self.latched || (self.trigger_on_main && !triggered_by_main)) {
                false
            } else {
                if combo {
                    self.latched = true;
                }
                true
            }
        } else {
            false
        };
        (std::mem::replace(&mut self.held, held) != held).then_some(held)
    }
}

fn set(list: &mut Vec<u32>, code: u32, down: bool) {
    match (down, list.iter().position(|held| *held == code)) {
        (true, None) => list.push(code),
        (false, Some(at)) => {
            list.remove(at);
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CTRL: u32 = 162;
    const F9: u32 = 120;

    fn ctrl_f9() -> Matcher {
        Matcher::new(vec![[KEYBOARD_KEY, CTRL, 1], [KEYBOARD_KEY, F9, 1]])
    }

    #[test]
    fn held_while_every_part_is_down_and_released_with_the_first_to_go() {
        let mut matcher = ctrl_f9();
        assert_eq!(matcher.key(CTRL, true), None);
        assert_eq!(matcher.key(F9, true), Some(true));
        assert!(matcher.is_held());
        // Key repeat sends more downs: no new change.
        assert_eq!(matcher.key(F9, true), None);
        assert_eq!(matcher.key(65, true), None, "other keys do not matter");
        // Releasing the modifier ends push-to-talk immediately, and bouncing the modifier does not refire while F9 stays down.
        assert_eq!(matcher.key(CTRL, false), Some(false));
        assert_eq!(matcher.key(CTRL, true), None);
        assert_eq!(matcher.key(F9, false), None);
        assert_eq!(matcher.key(F9, true), Some(true), "back again");
    }

    #[test]
    fn a_modifier_bouncing_under_a_held_main_key_does_not_repeat_the_combo() {
        let mut matcher =
            Matcher::new(vec![[KEYBOARD_MODIFIER_KEY, 164, 1], [KEYBOARD_KEY, 67, 1]]);
        assert_eq!(matcher.key(164, true), None);
        assert_eq!(matcher.key(67, true), Some(true));
        assert_eq!(
            matcher.key(164, false),
            Some(false),
            "modifier release ends held state"
        );
        assert_eq!(
            matcher.key(164, true),
            None,
            "modifier bounce does not refire while C stays held"
        );
        assert_eq!(matcher.key(67, false), None);
        assert_eq!(
            matcher.key(67, true),
            Some(true),
            "a new press of C fires again"
        );
    }

    #[test]
    fn left_and_right_modifiers_match_strictly() {
        for (left, right) in MODIFIER_PAIRS {
            let mut left_only = Matcher::new(vec![[KEYBOARD_MODIFIER_KEY, left, 1]]);
            assert_eq!(left_only.key(right, true), None, "{right} must not match {left}");
            assert!(!left_only.is_held());
            assert_eq!(left_only.key(right, false), None);
            assert_eq!(left_only.key(left, true), Some(true));
            assert_eq!(left_only.key(left, false), Some(false));

            let mut right_only = Matcher::new(vec![[KEYBOARD_MODIFIER_KEY, right, 1]]);
            assert_eq!(right_only.key(left, true), None, "{left} must not match {right}");
            assert!(!right_only.is_held());
            assert_eq!(right_only.key(left, false), None);
            assert_eq!(right_only.key(right, true), Some(true));
            assert_eq!(right_only.key(right, false), Some(false));

            let mut left_combo = Matcher::new(vec![[KEYBOARD_KEY, left, 1], [KEYBOARD_KEY, F9, 1]]);
            assert_eq!(left_combo.key(right, true), None);
            assert_eq!(left_combo.key(F9, true), None);
            assert_eq!(left_combo.key(right, false), None);
            assert_eq!(left_combo.key(F9, false), None);
            assert_eq!(left_combo.key(left, true), None);
            assert_eq!(left_combo.key(F9, true), Some(true));
            assert_eq!(left_combo.key(left, false), Some(false));
        }
    }

    #[test]
    fn right_and_left_modifier_combos_trigger_independently() {
        let mut left = Matcher::new(vec![[KEYBOARD_KEY, 162, 1], [KEYBOARD_KEY, 160, 1]]);
        let mut right = Matcher::new(vec![[KEYBOARD_KEY, 163, 1], [KEYBOARD_KEY, 161, 1]]);

        // Right Ctrl + Right Shift activates only the right combo.
        assert_eq!(left.key(163, true), None);
        assert_eq!(right.key(163, true), None);
        assert_eq!(left.key(161, true), None);
        assert_eq!(right.key(161, true), Some(true));
        assert!(!left.is_held());
        assert!(right.is_held());

        // Mixing Left Ctrl + Right Shift activates neither.
        assert_eq!(right.key(163, false), Some(false));
        assert_eq!(left.key(163, false), None);
        assert_eq!(left.key(162, true), None);
        assert_eq!(right.key(162, true), None);
        assert!(!left.is_held());
        assert!(!right.is_held());

        // Adding Left Shift activates only the left combo.
        assert_eq!(left.key(160, true), Some(true));
        assert_eq!(right.key(160, true), None);
        assert!(left.is_held());
        assert!(!right.is_held());
    }

    #[test]
    fn legacy_generic_modifier_codes_match_either_side() {
        for (generic, left, right) in [(16, 160, 161), (17, 162, 163), (18, 164, 165)] {
            let mut matcher = Matcher::new(vec![[KEYBOARD_KEY, generic, 1], [KEYBOARD_KEY, F9, 1]]);
            assert_eq!(matcher.key(left, true), None);
            assert_eq!(matcher.key(F9, true), Some(true));
            assert_eq!(matcher.key(left, false), Some(false));
            assert_eq!(matcher.key(F9, false), None);

            assert_eq!(matcher.key(right, true), None);
            assert_eq!(matcher.key(F9, true), Some(true));
            assert_eq!(matcher.key(right, false), Some(false));
            assert_eq!(matcher.key(F9, false), None);
        }
    }

    #[test]
    fn mouse_buttons_and_keys_combine() {
        let mut matcher = Matcher::new(vec![[MOUSE_BUTTON, 3, 1]]);
        assert_eq!(matcher.button(3, true), Some(true));
        assert_eq!(matcher.button(3, false), Some(false));
        let mut both = Matcher::new(vec![[KEYBOARD_KEY, CTRL, 1], [MOUSE_BUTTON, 4, 1]]);
        both.button(4, true);
        assert!(!both.is_held());
        assert_eq!(both.key(CTRL, true), Some(true));
        // A key code is not a button number.
        assert_eq!(both.button(4, false), Some(false));
        assert_eq!(both.key(4, true), None);
    }

    #[test]
    fn an_empty_keybind_and_a_gamepad_part_are_never_held() {
        let mut empty = Matcher::new(Vec::new());
        assert_eq!(empty.key(CTRL, true), None);
        let mut pad = Matcher::new(vec![[GAMEPAD_BUTTON, 1, 1]]);
        assert_eq!(pad.button(1, true), None);
        assert!(!pad.is_held());
    }

    #[test]
    fn a_new_keybind_takes_what_is_already_down_and_release_all_lets_go() {
        let mut matcher = Matcher::new(Vec::new());
        matcher.key(CTRL, true);
        matcher.key(F9, true);
        assert_eq!(
            matcher.set_shortcut(vec![[KEYBOARD_KEY, CTRL, 1], [KEYBOARD_KEY, F9, 1]]),
            Some(true)
        );
        assert_eq!(matcher.release_all(), Some(false));
        assert_eq!(matcher.release_all(), None);
        assert_eq!(matcher.key(F9, true), None, "the old state is gone");
    }

    #[test]
    fn force_up_clears_stuck_key_and_releases_held_shortcut() {
        let mut matcher = ctrl_f9();
        assert_eq!(matcher.key(CTRL, true), None);
        assert_eq!(matcher.key(F9, true), Some(true));
        assert_eq!(matcher.held_keys(), &[CTRL, F9]);
        assert_eq!(matcher.force_up(CTRL), Some(false));
        assert_eq!(matcher.held_keys(), &[F9]);
        assert_eq!(matcher.force_up(F9), None);
    }

    #[test]
    fn trigger_on_main_blocks_modifier_spam_even_when_main_is_held() {
        const ALT: u32 = 164;
        const KEY_C: u32 = 67;
        let shortcut = vec![[KEYBOARD_MODIFIER_KEY, ALT, 1], [KEYBOARD_KEY, KEY_C, 1]];
        let mut matcher = Matcher::new(shortcut.clone());
        matcher.set_trigger_on_main(true);

        // Main key pressed first (or stuck from a missed key-up): pressing Alt alone never triggers.
        assert_eq!(matcher.key(KEY_C, true), None);
        assert_eq!(matcher.key(ALT, true), None);
        assert_eq!(matcher.key(ALT, false), None);
        assert_eq!(matcher.key(ALT, true), None);
        assert!(!matcher.is_held());

        // Releasing C then holding Alt + pressing C fires once, and unchanged `set_shortcut` keeps latch.
        assert_eq!(matcher.key(KEY_C, false), None);
        assert_eq!(matcher.key(KEY_C, true), Some(true));
        assert!(matcher.is_held());
        assert_eq!(matcher.set_shortcut(shortcut), None);
        assert!(matcher.is_held());
        assert_eq!(matcher.key(ALT, false), Some(false));
        assert_eq!(matcher.key(ALT, true), None, "still latched while C held");
    }
}
