use super::*;

pub(super) const PAD_BYTES: usize = 28;
const _: () = assert!(size_of::<PadState>() == PAD_BYTES);

/// The last pad this hub published for the one-pad device, as the 28 bytes
/// the engine's `GetGamepadState` would return.
///
/// The one-pad device (`FALLBACK`) is not a host device: the hub composes it
/// from the host pads, the keyboard fallback, the mouse look and the overlays.
/// A native reader cannot recompose that without duplicating the hub and
/// changing the frame's input, so it reads the hub's own published sample.
///
/// `seq` is a seqlock: the writer bumps it odd, writes the four words, bumps
/// it even; a reader that sees a change refuses instead of returning a torn
/// value. One writer (the poll thread), any number of readers, no lock.
pub(super) struct MergedSnapshot {
    pub(super) seq: AtomicU32,
    pub(super) words: [AtomicU64; 4],
    pub(super) live: AtomicBool,
}

impl MergedSnapshot {
    pub(super) const fn new() -> MergedSnapshot {
        MergedSnapshot {
            seq: AtomicU32::new(0),
            words: [const { AtomicU64::new(0) }; 4],
            live: AtomicBool::new(false),
        }
    }

    /// Publishes the newest merged pad, or clears it when the device has no
    /// reading.
    pub(super) fn publish(&self, pad: Option<&PadState>) {
        let Some(pad) = pad else {
            self.live.store(false, Ordering::Release);
            return;
        };
        let mut bytes = [0u8; 32];
        // SAFETY: `PadState` is `PAD_BYTES` of plain data; the copy reads
        // exactly those bytes and leaves the padding zero.
        unsafe {
            std::ptr::copy_nonoverlapping(
                (pad as *const PadState).cast::<u8>(),
                bytes.as_mut_ptr(),
                PAD_BYTES,
            )
        };
        self.seq.fetch_add(1, Ordering::AcqRel);
        for (word, chunk) in self.words.iter().zip(bytes.chunks_exact(8)) {
            word.store(
                u64::from_le_bytes(chunk.try_into().expect("eight bytes")),
                Ordering::Relaxed,
            );
        }
        self.seq.fetch_add(1, Ordering::Release);
        self.live.store(true, Ordering::Release);
    }

    /// Copies the newest merged pad into `out`; `false` when nothing was
    /// published or a write was in flight on every attempt.
    pub(super) fn read(&self, out: *mut u8) -> bool {
        if !self.live.load(Ordering::Acquire) {
            return false;
        }
        for _ in 0..4 {
            let before = self.seq.load(Ordering::Acquire);
            if before & 1 != 0 {
                continue;
            }
            let mut bytes = [0u8; 32];
            for (chunk, word) in bytes.chunks_exact_mut(8).zip(self.words.iter()) {
                chunk.copy_from_slice(&word.load(Ordering::Relaxed).to_le_bytes());
            }
            if self.seq.load(Ordering::Acquire) == before {
                // SAFETY: `out` is the engine's 28-byte gamepad state buffer,
                // the one the site's `GetGamepadState` writes.
                unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), out, PAD_BYTES) };
                return true;
            }
        }
        false
    }
}

pub(super) static MERGED: MergedSnapshot = MergedSnapshot::new();
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct KeyState {
    pub(super) scan_code: u32,
    pub(super) code_point: u32,
    pub(super) virtual_key: u8,
    pub(super) dead_key: bool,
}

const _: () = assert!(size_of::<KeyState>() == 12 && size_of::<PadState>() == 28);

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct MouseState {
    pub(super) buttons: u32,
    pub(super) position_x: i64,
    pub(super) position_y: i64,
    pub(super) wheel_x: i64,
    pub(super) wheel_y: i64,
}
const _: () = assert!(size_of::<MouseState>() == 40);

pub(super) fn apply_mouse_sample(
    mouse: &mut MouseState,
    (dx, dy): (i64, i64),
    buttons: u32,
    menu_open: bool,
) -> MouseState {
    if menu_open {
        mouse.buttons = 0;
    } else {
        mouse.position_x += dx;
        mouse.position_y += dy;
        mouse.buttons = buttons;
    }
    *mouse
}

#[cfg(windows)]
pub(super) use crate::mousehook::VehicleSeat;
#[cfg(not(windows))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum VehicleSeat {
    #[default]
    None,
    Driver,
    BoatDriver,
    AircraftPilot,
    Passenger,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct PadOverlay {
    pub(super) pad: PadState,
    pub(super) lt_override: Option<f32>,
    pub(super) rt_override: Option<f32>,
    pub(super) seat: VehicleSeat,
    /// What the player's own keys press ([`typed_pad`]); `None`: the plain
    /// stand-in keys are read instead.
    pub(super) typed: Option<PadState>,
}

pub(super) trait Source: Send {
    fn mouse(&mut self) -> Option<MouseState> {
        None
    }
    fn pad(&mut self, slot: usize) -> Option<PadState>;
    fn pad_overlay(&mut self) -> PadState {
        PadState::default()
    }
    fn overlay(&mut self, _pads: &[Option<PadState>; PADS], _keys: &[KeyState]) -> PadOverlay {
        PadOverlay {
            pad: self.pad_overlay(),
            ..Default::default()
        }
    }
    /// Appends the keys down now to `out` (empty on entry).
    fn keys(&mut self, out: &mut Vec<KeyState>);
    /// Sets the motors of the pad in `slot`.
    fn rumble(&mut self, slot: usize, motors: Motors);
    /// Hands the pad in `slot` its orders; asked at every poll.
    fn orders(&mut self, _slot: usize, _orders: enginehook_pads::orders::Orders) {}
    /// The battery of the pad in `slot`, where the pad says one. Asked every
    /// [`super::battery::EVERY`] polls.
    fn battery(&mut self, _slot: usize) -> Option<super::battery::Battery> {
        None
    }
    /// Whether motors are to rest now: the window is not in front, or the
    /// game is paused. Asked only while the title wants a motor to run.
    fn quiet(&mut self) -> bool {
        false
    }
}
