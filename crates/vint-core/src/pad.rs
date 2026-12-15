//! Gamepad controls and the fallback keyboard bindings used in prompts.

/// The Windows virtual key of Backspace.
pub const VK_BACK: u8 = 0x08;
/// The Windows virtual key of Tab.
pub const VK_TAB: u8 = 0x09;
/// The Windows virtual key of Enter.
pub const VK_RETURN: u8 = 0x0D;
/// The Windows virtual key of Esc.
pub const VK_ESCAPE: u8 = 0x1B;
/// The Windows virtual key of the left arrow.
pub const VK_LEFT: u8 = 0x25;
/// The Windows virtual key of the up arrow.
pub const VK_UP: u8 = 0x26;
/// The Windows virtual key of the right arrow.
pub const VK_RIGHT: u8 = 0x27;
/// The Windows virtual key of the down arrow.
pub const VK_DOWN: u8 = 0x28;

// Keep declaration order and fallback bindings in one table.
macro_rules! pad_controls {
    ($($control:ident => $key:expr),* $(,)?) => {
        /// A control of a gamepad.
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum PadControl {
            $($control),*
        }

        impl PadControl {
            /// Every control, in the order declared.
            pub const ALL: &[Self] = &[$(Self::$control),*];
        }

        /// The Windows virtual key used in the absence of custom bindings.
        #[must_use]
        pub const fn fallback_key(control: PadControl) -> u8 {
            match control {
                $(PadControl::$control => $key),*
            }
        }
    };
}

pad_controls!(
    Menu => VK_ESCAPE,
    View => VK_TAB,
    A => VK_RETURN,
    B => VK_BACK,
    X => b'X',
    Y => b'Y',
    Up => VK_UP,
    Down => VK_DOWN,
    Left => VK_LEFT,
    Right => VK_RIGHT,
    LeftShoulder => b'Q',
    RightShoulder => b'E',
    LeftStick => b'F',
    RightStick => b'H',
    LeftTrigger => b'Z',
    RightTrigger => b'C',
    LeftStickUp => b'W',
    LeftStickDown => b'S',
    LeftStickLeft => b'A',
    LeftStickRight => b'D',
    RightStickUp => b'I',
    RightStickDown => b'K',
    RightStickLeft => b'J',
    RightStickRight => b'L',
);

/// Where the stand-in pad's letters are on the keyboard: scan code (set 1) and the letter a
/// US layout prints there. These letters are read by their place, not by what a layout
/// prints on them, so the same keys are under the fingers on every layout (Z/Q/S/D on
/// AZERTY); other letters are read as the layout prints them.
pub const LETTER_POSITIONS: [(u32, u8); 17] = [
    (0x10, b'Q'),
    (0x11, b'W'),
    (0x12, b'E'),
    (0x13, b'R'),
    (0x15, b'Y'),
    (0x17, b'I'),
    (0x1E, b'A'),
    (0x1F, b'S'),
    (0x20, b'D'),
    (0x21, b'F'),
    (0x23, b'H'),
    (0x24, b'J'),
    (0x25, b'K'),
    (0x26, b'L'),
    (0x2C, b'Z'),
    (0x2D, b'X'),
    (0x2E, b'C'),
];

/// The scan code of the stand-in pad's letter `vk` on a US layout.
#[must_use]
pub fn letter_position(vk: u8) -> Option<u32> {
    LETTER_POSITIONS
        .iter()
        .find(|(_, letter)| *letter == vk)
        .map(|&(scan, _)| scan)
}

/// The key a layout has where the US layout has `letter`, for the letters read by their
/// place ([`LETTER_POSITIONS`]); `scan_to_vk` is the layout's scan code to virtual key
/// (`MapVirtualKeyExW`). Any other key, or a place where the layout has no letter: `letter`.
#[must_use]
pub fn letter_in_layout(letter: u8, scan_to_vk: impl Fn(u32) -> u32) -> u8 {
    match letter_position(letter).map(scan_to_vk) {
        Some(vk @ 0x41..=0x5A) => vk as u8,
        _ => letter,
    }
}

#[cfg(test)]
mod tests {
    use super::{PadControl, fallback_key, letter_in_layout};

    /// An AZERTY layout's letters at the US letters' places (A and Q, W and Z swapped;
    /// the US M place holds a comma).
    fn azerty(scan: u32) -> u32 {
        match scan {
            0x10 => u32::from(b'A'),
            0x11 => u32::from(b'Z'),
            0x1E => u32::from(b'Q'),
            0x2C => u32::from(b'W'),
            0x32 => 0xBC,
            0x12 => u32::from(b'E'),
            0x1F => u32::from(b'S'),
            0x20 => u32::from(b'D'),
            _ => 0,
        }
    }

    #[test]
    fn the_letters_read_by_place_are_named_as_the_layout_prints_them() {
        let shown = |letter| letter_in_layout(letter, azerty);
        // W/A/S/D are Z/Q/S/D on AZERTY; Q (left shoulder) is A there, Z (left trigger) W.
        assert_eq!(b"WASDQZ".map(shown), *b"ZQSDAW");
        // M is read as the layout prints it, so it keeps its name; so does a place with no letter.
        assert_eq!(shown(b'M'), b'M');
        assert_eq!(letter_in_layout(b'E', |_| 0), b'E');
        // A US layout changes nothing.
        let us = |scan| {
            super::LETTER_POSITIONS
                .iter()
                .find(|(s, _)| *s == scan)
                .map_or(0, |&(_, l)| u32::from(l))
        };
        assert!(
            super::LETTER_POSITIONS
                .iter()
                .all(|&(_, l)| letter_in_layout(l, us) == l)
        );
    }

    #[test]
    fn every_control_has_a_key_of_its_own() {
        let mut keys: Vec<u8> = PadControl::ALL.iter().map(|&c| fallback_key(c)).collect();
        assert_eq!(keys.len(), 24);
        for &key in &keys {
            if key.is_ascii_uppercase() {
                assert!(super::letter_position(key).is_some());
            }
        }
        keys.sort_unstable();
        keys.dedup();

        assert_eq!(keys.len(), PadControl::ALL.len());
    }
}
