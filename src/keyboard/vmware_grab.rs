//! VMware-style keyboard release for the rdev grab loop (local option `vmware-grab-release`).
//!
//! VMware's default hotkey is Ctrl+Alt: pressing Ctrl and Alt together and releasing both,
//! with no other key in between, gives the keyboard back to the host OS. A Ctrl+Alt+<key>
//! chord is an ordinary guest chord and keeps the grab. This module only decides when such a
//! lone tap has happened; `keyboard.rs` does the release and the Flutter page does the regrab
//! (a click in the remote image, or the pointer re-entering it).
//!
//! Either Ctrl and either Alt count. Shift and Win neither count nor cancel the tap. Every
//! other key cancels it, and so does a tap that began while the session did not hold the
//! keyboard (or while relative mouse mode owns Ctrl+Alt).
//!
//! Plain std code with no RustDesk or rdev types, so it can be tested on its own:
//! `rustc --edition 2021 --test src/keyboard/vmware_grab.rs`.

pub const OPTION_VMWARE_GRAB_RELEASE: &str = "vmware-grab-release";

/// On unless the option is explicitly `N`, so an unset option gives the VMware behaviour.
pub fn option_enabled(value: &str) -> bool {
    !value.trim().eq_ignore_ascii_case("n")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TapKey {
    CtrlLeft,
    CtrlRight,
    AltLeft,
    AltRight,
    /// Shift or Win: held through the tap without cancelling it.
    OtherModifier,
    /// Anything else: pressing it while Ctrl or Alt is down makes the tap a chord.
    Other,
}

impl TapKey {
    fn bit(self) -> u8 {
        match self {
            TapKey::CtrlLeft => 0b0001,
            TapKey::CtrlRight => 0b0010,
            TapKey::AltLeft => 0b0100,
            TapKey::AltRight => 0b1000,
            TapKey::OtherModifier | TapKey::Other => 0,
        }
    }
}

const CTRL: u8 = 0b0011;
const ALT: u8 = 0b1100;

#[derive(Debug, Default)]
pub struct CtrlAltTap {
    /// Ctrl and Alt keys currently down, one bit per physical key.
    held: u8,
    /// Ctrl and Alt were down together while the session held the keyboard.
    armed: bool,
    /// Another key was pressed since the first Ctrl or Alt of this tap went down.
    chord: bool,
}

impl CtrlAltTap {
    /// Feed one key event. `grabbed` is whether the session holds the keyboard now.
    /// Returns true on the release that completes a lone Ctrl+Alt tap: the caller should
    /// release the grab after it has forwarded this event.
    pub fn on_key(&mut self, key: TapKey, is_press: bool, grabbed: bool) -> bool {
        match key {
            TapKey::OtherModifier => false,
            TapKey::Other => {
                if is_press && self.held != 0 {
                    self.chord = true;
                    self.armed = false;
                }
                false
            }
            _ if is_press => {
                if self.held == 0 {
                    // First Ctrl or Alt of a new tap.
                    self.armed = false;
                    self.chord = false;
                }
                self.held |= key.bit();
                if self.held & CTRL != 0 && self.held & ALT != 0 {
                    if grabbed && !self.chord {
                        self.armed = true;
                    } else {
                        // Ctrl+Alt began outside the grab: it belongs to the local OS.
                        self.chord = true;
                        self.armed = false;
                    }
                }
                false
            }
            _ => {
                self.held &= !key.bit();
                if self.held != 0 {
                    return false;
                }
                let fire = self.armed && !self.chord;
                self.armed = false;
                self.chord = false;
                fire
            }
        }
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

/// VMware's Ctrl+Alt+Enter, which toggles fullscreen locally. `key` is the shortcut matcher's
/// key name ("enter" for either Enter key). Either Ctrl and either Alt count; Shift or Win
/// make it another chord, which goes to the remote as usual.
pub fn is_fullscreen_chord(key: &str, alt: bool, ctrl: bool, shift: bool, win: bool) -> bool {
    key == "enter" && ctrl && alt && !shift && !win
}

#[cfg(test)]
mod tests {
    use super::TapKey::*;
    use super::*;

    fn run(events: &[(TapKey, bool)], grabbed: bool) -> Vec<bool> {
        let mut tap = CtrlAltTap::default();
        events
            .iter()
            .map(|&(k, p)| tap.on_key(k, p, grabbed))
            .collect()
    }

    #[test]
    fn fullscreen_chord_is_exactly_ctrl_alt_enter() {
        assert!(is_fullscreen_chord("enter", true, true, false, false));
        assert!(!is_fullscreen_chord("enter", true, false, false, false));
        assert!(!is_fullscreen_chord("enter", false, true, false, false));
        assert!(!is_fullscreen_chord("enter", true, true, true, false));
        assert!(!is_fullscreen_chord("enter", true, true, false, true));
        assert!(!is_fullscreen_chord("delete", true, true, false, false));
    }

    #[test]
    fn option_defaults_on() {
        assert!(option_enabled(""));
        assert!(option_enabled("Y"));
        assert!(option_enabled("y"));
        assert!(!option_enabled("N"));
        assert!(!option_enabled(" n "));
    }

    #[test]
    fn lone_tap_fires_on_last_release() {
        // Mouse button 8 and the first half of both macros: LCtrl, LAlt down, both up.
        let r = run(
            &[(CtrlLeft, true), (AltLeft, true), (CtrlLeft, false), (AltLeft, false)],
            true,
        );
        assert_eq!(r, vec![false, false, false, true]);
        let r = run(
            &[(AltLeft, true), (CtrlLeft, true), (AltLeft, false), (CtrlLeft, false)],
            true,
        );
        assert_eq!(r, vec![false, false, false, true]);
    }

    #[test]
    fn either_side_counts() {
        let r = run(
            &[(CtrlRight, true), (AltRight, true), (AltRight, false), (CtrlRight, false)],
            true,
        );
        assert_eq!(r.last(), Some(&true));
        let r = run(
            &[(CtrlLeft, true), (AltRight, true), (CtrlLeft, false), (AltRight, false)],
            true,
        );
        assert_eq!(r.last(), Some(&true));
    }

    #[test]
    fn auto_repeat_keeps_the_tap() {
        let r = run(
            &[
                (CtrlLeft, true),
                (AltLeft, true),
                (AltLeft, true),
                (AltLeft, true),
                (AltLeft, false),
                (CtrlLeft, false),
            ],
            true,
        );
        assert_eq!(r.last(), Some(&true));
    }

    #[test]
    fn chord_keeps_the_grab() {
        // Ctrl+Alt+T, Ctrl+Alt+Del, Ctrl+Alt+` on the remote.
        let r = run(
            &[
                (CtrlLeft, true),
                (AltLeft, true),
                (Other, true),
                (Other, false),
                (AltLeft, false),
                (CtrlLeft, false),
            ],
            true,
        );
        assert!(r.iter().all(|f| !f));
        // A key pressed after one modifier is up still makes it a chord (Alt+Tab).
        let r = run(
            &[
                (CtrlLeft, true),
                (AltLeft, true),
                (CtrlLeft, false),
                (Other, true),
                (Other, false),
                (AltLeft, false),
            ],
            true,
        );
        assert!(r.iter().all(|f| !f));
        // A key before the second modifier, e.g. Ctrl+C then Alt.
        let r = run(
            &[
                (CtrlLeft, true),
                (Other, true),
                (Other, false),
                (AltLeft, true),
                (AltLeft, false),
                (CtrlLeft, false),
            ],
            true,
        );
        assert!(r.iter().all(|f| !f));
    }

    #[test]
    fn shift_and_win_do_not_cancel() {
        let r = run(
            &[
                (CtrlLeft, true),
                (OtherModifier, true),
                (AltLeft, true),
                (OtherModifier, false),
                (AltLeft, false),
                (CtrlLeft, false),
            ],
            true,
        );
        assert_eq!(r.last(), Some(&true));
    }

    #[test]
    fn single_modifier_does_nothing() {
        assert!(run(&[(CtrlLeft, true), (CtrlLeft, false)], true)
            .iter()
            .all(|f| !f));
        assert!(run(&[(AltLeft, true), (AltLeft, false)], true)
            .iter()
            .all(|f| !f));
        // Two Ctrls are not Ctrl+Alt.
        assert!(run(
            &[(CtrlLeft, true), (CtrlRight, true), (CtrlLeft, false), (CtrlRight, false)],
            true
        )
        .iter()
        .all(|f| !f));
    }

    #[test]
    fn tap_outside_the_grab_does_nothing() {
        let r = run(
            &[(CtrlLeft, true), (AltLeft, true), (CtrlLeft, false), (AltLeft, false)],
            false,
        );
        assert!(r.iter().all(|f| !f));
    }

    #[test]
    fn whole_macro_releases_once() {
        // SwitchComputerQ: tap Ctrl+Alt, then LCtrl+LAlt+` about 15 ms later. After the tap
        // releases, the second half runs outside the grab and must not fire again.
        let mut tap = CtrlAltTap::default();
        let mut grabbed = true;
        let mut fired = 0;
        for &(k, p) in &[
            (CtrlLeft, true),
            (AltLeft, true),
            (CtrlLeft, false),
            (AltLeft, false),
            (CtrlLeft, true),
            (AltLeft, true),
            (Other, true),
            (Other, false),
            (AltLeft, false),
            (CtrlLeft, false),
        ] {
            if tap.on_key(k, p, grabbed) {
                fired += 1;
                grabbed = false;
            }
        }
        assert_eq!(fired, 1);
        assert!(!grabbed);
    }

    #[test]
    fn stray_release_does_not_fire() {
        // A release whose press the hook never saw, e.g. after the grab loop started.
        let r = run(&[(AltLeft, false), (CtrlLeft, false)], true);
        assert!(r.iter().all(|f| !f));
    }

    #[test]
    fn reset_clears_a_pending_tap() {
        let mut tap = CtrlAltTap::default();
        assert!(!tap.on_key(CtrlLeft, true, true));
        assert!(!tap.on_key(AltLeft, true, true));
        tap.reset();
        assert!(!tap.on_key(CtrlLeft, false, true));
        assert!(!tap.on_key(AltLeft, false, true));
    }

    #[test]
    fn next_tap_after_a_chord_still_works() {
        let mut tap = CtrlAltTap::default();
        for &(k, p) in &[
            (CtrlLeft, true),
            (AltLeft, true),
            (Other, true),
            (Other, false),
            (AltLeft, false),
            (CtrlLeft, false),
        ] {
            assert!(!tap.on_key(k, p, true));
        }
        assert!(!tap.on_key(CtrlLeft, true, true));
        assert!(!tap.on_key(AltLeft, true, true));
        assert!(!tap.on_key(AltLeft, false, true));
        assert!(tap.on_key(CtrlLeft, false, true));
    }
}
