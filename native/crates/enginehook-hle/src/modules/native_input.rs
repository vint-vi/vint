//! The host input source behind `policy/input-poll`.
//!
//! The engine's pump is kept: it calls the keyboard poll, the keyboard source
//! update, the four pad source pumps and the device-state check in that order.
//! This module answers only the two **device reads** the pump descends into:
//!
//! - the keyboard poll publishes a 256-byte VK state into the double buffer
//!   and flips its index;
//! - the player pad update asks the GameInput reading for the 28-byte
//!   `GameInputGamepadState` through vtable `+0xB0`.
//!
//! The native answer is the host's own state: `GetAsyncKeyState` for the VK
//! buffer (the same VK space the engine getter reads) and XInput for the pad.
//!
//! The double-buffer contract is exact:
//!
//! ```text
//!   original poll:  clear current device buffer
//!                   write 0x80 for every held key
//!                   copy it to  kb_state[index ^ 1]
//!                   index ^= 1
//!   native:         kb_state[index ^ 1] = GetAsyncKeyState() & 0x8000
//!                   index ^= 1
//! ```
//!
//! so after both the index names the frame just written and `index ^ 1` the
//! previous one, exactly what the getter's edge test reads. A key state that
//! is not `0x80`-shaped would turn a held key into an edge, so the host bits
//! are masked to `0x80`.

/// The engine's VK table: one byte per virtual key, `0x80` when held.
pub const VK_COUNT: usize = 256;

/// The only bit the engine's keyboard getter and pump test.
pub const KEY_DOWN: u8 = 0x80;

/// Why a native input frame was not published.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputError {
    /// The double buffer is not in a state this module understands.
    Index,
    /// The caller's buffer is smaller than the two 256-byte frames.
    Buffer,
    /// The host could not read the keyboard state in this call.
    Host,
}

impl InputError {
    pub const fn name(self) -> &'static str {
        match self {
            InputError::Index => "index",
            InputError::Buffer => "buffer",
            InputError::Host => "host",
        }
    }
}

/// Builds a VK frame from a predicate, the shape the original poll writes:
/// `0x80` for a held key, `0` otherwise.
#[must_use]
pub fn keyboard_frame(pressed: impl Fn(u8) -> bool) -> [u8; VK_COUNT] {
    let mut frame = [0u8; VK_COUNT];
    for (vk, byte) in frame.iter_mut().enumerate() {
        if pressed(vk as u8) {
            *byte = KEY_DOWN;
        }
    }
    frame
}

/// Publishes one host frame into the engine's double buffer and flips the
/// index, exactly as the original keyboard poll's tail does.
///
/// `buffer` is the 512-byte state. The frame is written at `index ^ 1`, then
/// the index is flipped, so after the call the index names the frame just
/// written.
pub fn publish_keyboard_frame(
    buffer: &mut [u8],
    index: &mut u32,
    frame: &[u8; VK_COUNT],
) -> Result<(), InputError> {
    if *index > 1 {
        return Err(InputError::Index);
    }
    if buffer.len() < VK_COUNT * 2 {
        return Err(InputError::Buffer);
    }
    let next = (*index as usize) ^ 1;
    buffer[next * VK_COUNT..(next + 1) * VK_COUNT].copy_from_slice(frame);
    *index ^= 1;
    Ok(())
}

/// The frame the engine getter reads for `index`: the current frame, and the
/// previous one.
#[must_use]
pub fn frames(buffer: &[u8], index: u32) -> Option<(&[u8], &[u8])> {
    if index > 1 || buffer.len() < VK_COUNT * 2 {
        return None;
    }
    let current = index as usize * VK_COUNT;
    let previous = (index as usize ^ 1) * VK_COUNT;
    Some((
        &buffer[current..current + VK_COUNT],
        &buffer[previous..previous + VK_COUNT],
    ))
}

/// How many keys the engine pump will report as pressed and released between
/// two frames. This is the pump's own comparison (`cmp al, [rsi+rbx+100h]`)
/// and is kept here so the test compares the native double buffer with the
/// engine's edge rule, not with a second implementation.
#[must_use]
pub fn edges(previous: &[u8; VK_COUNT], current: &[u8; VK_COUNT]) -> (u32, u32) {
    let mut down = 0;
    let mut up = 0;
    for (was, is) in previous.iter().zip(current) {
        let was = *was != 0;
        let is = *is != 0;
        if is && !was {
            down += 1;
        } else if was && !is {
            up += 1;
        }
    }
    (down, up)
}

/// Whether the title's window owns the foreground. A background title is
/// fed a neutral keyboard frame, never another window's keys.
#[cfg(windows)]
#[must_use]
pub fn foreground_is_ours() -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetForegroundWindow, GetWindowThreadProcessId,
    };
    unsafe {
        let window = GetForegroundWindow();
        if window.is_null() {
            return false;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(window, &mut pid);
        pid == std::process::id()
    }
}

/// The host's VK frame, masked to the single bit the engine tests.
///
/// A title that does not own the foreground gets the neutral frame (all
/// zero), which releases every key through the engine's own edge pump. The
/// state comes from `GetAsyncKeyState`, the same Win32 source the HLE's
/// mouse/keyboard fallback uses: it is a global key state, not the calling
/// thread's message queue, so a frame that did not pump messages still sees
/// the keys the host has down.
#[cfg(windows)]
#[must_use]
pub fn host_keyboard_frame() -> Option<[u8; VK_COUNT]> {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    if !foreground_is_ours() {
        return Some([0u8; VK_COUNT]);
    }
    let mut state = [0u8; VK_COUNT];
    for (vk, byte) in state.iter_mut().enumerate() {
        // SAFETY: no pointer, no state; the call only reads the host keyboard.
        let down = unsafe { GetAsyncKeyState(vk as i32) } as u16 & 0x8000 != 0;
        if down {
            *byte = KEY_DOWN;
        }
    }
    Some(state)
}

#[cfg(not(windows))]
#[must_use]
pub fn host_keyboard_frame() -> Option<[u8; VK_COUNT]> {
    None
}

/// The 28-byte `GameInputGamepadState` the player pad update reads at vtable
/// `+0xB0`: `{u32 buttons, f32 lt, f32 rt, f32 lx, f32 ly, f32 rx, f32 ry}`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct HostPad {
    pub buttons: u32,
    pub left_trigger: f32,
    pub right_trigger: f32,
    pub left_x: f32,
    pub left_y: f32,
    pub right_x: f32,
    pub right_y: f32,
}

pub const PAD_BYTES: usize = 28;
const _: () = assert!(std::mem::size_of::<HostPad>() == PAD_BYTES);

impl HostPad {
    pub const MENU: u32 = 0x1;
    pub const VIEW: u32 = 0x2;
    pub const A: u32 = 0x4;
    pub const B: u32 = 0x8;
    pub const X: u32 = 0x10;
    pub const Y: u32 = 0x20;
    pub const UP: u32 = 0x40;
    pub const DOWN: u32 = 0x80;
    pub const LEFT: u32 = 0x100;
    pub const RIGHT: u32 = 0x200;
    pub const LEFT_SHOULDER: u32 = 0x400;
    pub const RIGHT_SHOULDER: u32 = 0x800;
    pub const LEFT_STICK: u32 = 0x1000;
    pub const RIGHT_STICK: u32 = 0x2000;

    /// The bytes as they appear at the reading's `+0xB0` output.
    #[must_use]
    pub fn bytes(self) -> [u8; PAD_BYTES] {
        let mut out = [0u8; PAD_BYTES];
        out[0..4].copy_from_slice(&self.buttons.to_le_bytes());
        for (slot, value) in [
            self.left_trigger,
            self.right_trigger,
            self.left_x,
            self.left_y,
            self.right_x,
            self.right_y,
        ]
        .into_iter()
        .enumerate()
        {
            let at = 4 + slot * 4;
            out[at..at + 4].copy_from_slice(&value.to_le_bytes());
        }
        out
    }
}

/// The host pad in the gamepad record's shape, from the four axes and the
/// digital mask. XInput's `-32768..32767` maps to `-1.0..1.0` with
/// `32767` as the positive divisor (the HLE's `host::convert` uses the same
/// rule), and the triggers map `0..255` to `0.0..1.0`. The engine's deadzone
/// is applied downstream by its own channel writer, so no deadzone is applied
/// here.
#[must_use]
pub fn pad_from_raw(
    buttons: u32,
    left_trigger: u8,
    right_trigger: u8,
    left_x: i16,
    left_y: i16,
    right_x: i16,
    right_y: i16,
) -> HostPad {
    let stick = |v: i16| (f32::from(v) / 32767.0).max(-1.0);
    HostPad {
        buttons,
        left_trigger: f32::from(left_trigger) / 255.0,
        right_trigger: f32::from(right_trigger) / 255.0,
        left_x: stick(left_x),
        left_y: stick(left_y),
        right_x: stick(right_x),
        right_y: stick(right_y),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The original poll's tail: write the current frame at `index ^ 1`, then
    /// flip the index. This is the oracle the native publish is compared with.
    fn original_publish(buffer: &mut [u8; 512], index: &mut u32, frame: &[u8; VK_COUNT]) {
        let next = (*index as usize) ^ 1;
        buffer[next * VK_COUNT..(next + 1) * VK_COUNT].copy_from_slice(frame);
        *index ^= 1;
    }

    #[test]
    fn the_native_frame_is_the_original_poll_tail_for_one_frame() {
        let mut native = [0u8; 512];
        let mut original = [0u8; 512];
        let mut native_index = 0u32;
        let mut original_index = 0u32;
        let held = [0x10u8, 0x41, 0x57, 0x0D];
        let frame = keyboard_frame(|vk| held.contains(&vk));

        publish_keyboard_frame(&mut native, &mut native_index, &frame).expect("native");
        original_publish(&mut original, &mut original_index, &frame);

        assert_eq!(native, original, "the same bytes at the same offset");
        assert_eq!(
            native_index, original_index,
            "the same index after the flip"
        );
        assert_eq!(native[256 + 0x41], KEY_DOWN);
        assert_eq!(native[0x41], 0, "the other half is still empty");

        let (current, previous) = frames(&native, native_index).expect("both frames");
        assert_eq!(current[0x41], KEY_DOWN);
        assert_eq!(previous[0x41], 0);
        assert_eq!(
            edges(previous.try_into().unwrap(), current.try_into().unwrap()),
            (4, 0)
        );
    }

    #[test]
    fn the_second_frame_is_the_previous_one_and_the_edges_match_the_pump() {
        let mut native = [0u8; 512];
        let mut original = [0u8; 512];
        let mut native_index = 0u32;
        let mut original_index = 0u32;
        let first = keyboard_frame(|vk| vk == 0x41 || vk == 0x10);
        let second = keyboard_frame(|vk| vk == 0x41 || vk == 0x42);

        publish_keyboard_frame(&mut native, &mut native_index, &first).unwrap();
        original_publish(&mut original, &mut original_index, &first);
        publish_keyboard_frame(&mut native, &mut native_index, &second).unwrap();
        original_publish(&mut original, &mut original_index, &second);

        assert_eq!(native, original);
        assert_eq!(native_index, 0, "two flips return to zero");
        let (current, previous) = frames(&native, native_index).unwrap();
        assert_eq!(current[0x41], KEY_DOWN);
        assert_eq!(current[0x42], KEY_DOWN);
        assert_eq!(current[0x10], 0);
        assert_eq!(
            previous[0x10], KEY_DOWN,
            "the released key is the previous half"
        );
        let (down, up) = edges(previous.try_into().unwrap(), current.try_into().unwrap());
        assert_eq!((down, up), (1, 1), "A down, Q up");
    }

    #[test]
    fn a_bad_index_or_short_buffer_is_a_clean_decline() {
        let mut buffer = [0u8; 512];
        let frame = [0u8; VK_COUNT];
        let mut bad = 2u32;
        assert_eq!(
            publish_keyboard_frame(&mut buffer, &mut bad, &frame),
            Err(InputError::Index)
        );
        assert_eq!(bad, 2, "a refusal leaves the index alone");
        let mut index = 0u32;
        assert_eq!(
            publish_keyboard_frame(&mut buffer[..255], &mut index, &frame),
            Err(InputError::Buffer)
        );
        assert_eq!(index, 0);
    }

    #[test]
    fn the_pad_record_is_the_28_byte_gameinput_state() {
        let pad = pad_from_raw(
            HostPad::A | HostPad::LEFT_STICK,
            0,
            255,
            32767,
            -32767,
            0,
            16384,
        );
        assert_eq!(pad.buttons, 0x1004);
        assert!((pad.left_trigger - 0.0).abs() < f32::EPSILON);
        assert!((pad.right_trigger - 1.0).abs() < f32::EPSILON);
        assert!((pad.left_x - 1.0).abs() < f32::EPSILON);
        assert!((pad.left_y + 1.0).abs() < f32::EPSILON);
        assert!((pad.right_x - 0.0).abs() < f32::EPSILON);
        assert!((pad.right_y - (16384.0 / 32767.0)).abs() < 1e-6);
        let bytes = pad.bytes();
        assert_eq!(bytes.len(), 28);
        assert_eq!(u32::from_le_bytes(bytes[0..4].try_into().unwrap()), 0x1004);
        assert_eq!(f32::from_le_bytes(bytes[4..8].try_into().unwrap()), 0.0);
        assert_eq!(f32::from_le_bytes(bytes[8..12].try_into().unwrap()), 1.0);
        assert_eq!(bytes[8..12], 1.0f32.to_le_bytes());
    }

    #[test]
    fn a_neutral_pad_is_all_zero() {
        assert_eq!(pad_from_raw(0, 0, 0, 0, 0, 0, 0), HostPad::default());
        assert_eq!(pad_from_raw(0, 0, 0, 0, 0, 0, 0).bytes(), [0u8; 28]);
    }
}
