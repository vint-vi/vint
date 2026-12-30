use enginehook_telemetry::entry::{Area, table as timed_table};

use super::*;

#[repr(C)]
pub(super) struct Table<const N: usize>(pub(super) [*const (); N]);
unsafe impl<const N: usize> Sync for Table<N> {}

#[repr(C)]
pub struct Object {
    pub(super) vtable: &'static Table<30>,
    pub(super) hub: *const Hub,
}

#[repr(C)]
pub struct Device {
    pub(super) vtable: &'static Table<29>,
    pub(super) hub: *const Hub,
    pub(super) index: usize,
    pub(super) info: DeviceInfo,
}

#[repr(C)]
#[derive(Default)]
#[allow(dead_code)]
pub(super) struct DeviceInfo {
    pub(super) size: u32,
    pub(super) vendor: u16,
    pub(super) product: u16,
    pub(super) revision: u16,
    pub(super) interface: u8,
    pub(super) collection: u8,
    pub(super) usage: [u16; 2],
    pub(super) versions: [u16; 8],
    pub(super) id: [u8; 32],
    pub(super) root_id: [u8; 32],
    pub(super) family: i32,
    pub(super) capabilities: u32,
    pub(super) supported_input: u32,
    pub(super) rumble_motors: u32,
    pub(super) rest: [u64; 26],
}

const _: () = assert!(std::mem::offset_of!(DeviceInfo, id) == 0x20);
const _: () = assert!(std::mem::offset_of!(Device, index) == 0x10);

pub(super) fn kind(index: usize) -> u32 {
    if index == MOUSE {
        return MOUSE_KIND;
    }
    if index == KEYBOARD {
        KEYBOARD_KIND
    } else {
        GAMEPAD_KIND
    }
}

pub(crate) fn is_device_id(id: &[u8; 32]) -> bool {
    (0..DEVICES).any(|i| Device::new(i).info.id == *id)
}

#[cfg(test)]
pub(crate) fn a_device_id() -> [u8; 32] {
    Device::new(0).info.id
}

/// The motors a pad says it has: the two grips, and the two triggers (4 and
/// 8) unless the player turned those off.
pub(super) fn rumble_motors(triggers: bool) -> u32 {
    if triggers { 0xF } else { 0x3 }
}

impl Device {
    pub(super) fn new(index: usize) -> Device {
        let mut id = [0; 32];
        id[..5].copy_from_slice(b"leila");
        id[31] = index as u8 + 1;
        let info = DeviceInfo {
            size: size_of::<DeviceInfo>() as u32,
            id,
            root_id: id,
            supported_input: kind(index),
            rumble_motors: if index <= FALLBACK { rumble_motors(enginehook_pads::settings::trigger_motors()) } else { 0 },
            ..Default::default()
        };
        Device {
            vtable: timed_table(Area::Input, &DEVICE),
            hub: std::ptr::null(),
            index,
            info,
        }
    }

    pub(super) fn hub(&self) -> &'static Hub {
        unsafe { &*self.hub }
    }
}

/// Which owner a device pointer names, for the native input seam.
///
/// The engine's pad update keeps the device pointer at holder `+0x20`. That
/// pointer is always one this module handed to `RegisterDeviceCallback`, so
/// the classification is a bounded range-and-stride test over this module's
/// own device block, not a dereference of an arbitrary pointer.
///
/// The engine only builds holders for devices whose `supported_input` carries
/// the gamepad kind (`DeviceInfo +0x6A & 4`, `0x40000`), so in practice a
/// holder names a slot device or the one-pad device. The keyboard, mouse and
/// a stale or foreign pointer are named rather than mistaken for "unknown".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PadDevice {
    /// One of the four per-pad devices (`index < PADS`), answered from the
    /// host's XInput slot of the same index.
    Slot(usize),
    /// The one-pad device (`FALLBACK`): the stand-in the hub composes from
    /// the host pads, the keyboard fallback and the mouse look. Answered from
    /// the hub's own published sample, which is what `GetGamepadState` on
    /// that device's reading returns.
    Merged,
    /// The keyboard device: a real device of ours, but not a pad.
    Keyboard,
    /// The mouse device: a real device of ours, but not a pad.
    Mouse,
    /// A device inside this module's block that this hub does not own (an
    /// index past `DEVICES`, or a `hub` back-pointer naming another hub).
    Stale,
    /// Not one of this module's devices.
    Foreign,
    /// The holder names no device at all.
    Missing,
}

impl PadDevice {
    pub const fn name(self) -> &'static str {
        match self {
            PadDevice::Slot(_) => "slot",
            PadDevice::Merged => "merged",
            PadDevice::Keyboard => "keyboard",
            PadDevice::Mouse => "mouse",
            PadDevice::Stale => "stale",
            PadDevice::Foreign => "foreign",
            PadDevice::Missing => "missing",
        }
    }
}

/// The owner an index names inside this module's device block.
pub(super) fn device_owner(index: usize, hub_matches: bool) -> PadDevice {
    if !hub_matches {
        return PadDevice::Stale;
    }
    match index {
        _ if index < PADS => PadDevice::Slot(index),
        FALLBACK => PadDevice::Merged,
        KEYBOARD => PadDevice::Keyboard,
        MOUSE => PadDevice::Mouse,
        _ => PadDevice::Stale,
    }
}

/// Which device of `count` a pointer names, given the block's address and
/// stride. `None` when the pointer is outside the block or mid-device.
pub(super) fn block_index(
    device: usize,
    base: usize,
    stride: usize,
    count: usize,
) -> Option<usize> {
    if base == 0 || stride == 0 || device < base {
        return None;
    }
    let offset = device - base;
    if offset % stride != 0 {
        return None;
    }
    let index = offset / stride;
    (index < count).then_some(index)
}

/// Classifies the device pointer the engine's pad holder keeps at `+0x20`.
pub fn classify_pad_device(device: *const c_void) -> PadDevice {
    if device.is_null() {
        return PadDevice::Missing;
    }
    HUB.classify(device)
}

/// The one-pad device's newest published pad, in the 28-byte shape the site's
/// `GetGamepadState` writes. `false` means the hub published no sample yet and
/// the caller runs the HLE reading whole.
pub fn merged_pad_bytes(out: *mut u8) -> bool {
    if out.is_null() {
        return false;
    }
    MERGED.read(out)
}

/// Whether the HLE's pad source is the plain host XInput one. A shim, a
/// scripted replay or a PlayStation pad has its own source and routing; the
/// native seam declines those rather than read a different device.
#[cfg(windows)]
pub(super) fn plain_host_pads() -> bool {
    use std::sync::OnceLock;
    static PLAIN: OnceLock<bool> = OnceLock::new();
    *PLAIN.get_or_init(|| {
        let shim = enginehook_pads::settings::shim();
        let replay = std::env::var_os("ENGINEHOOK_INPUT_REPLAY").is_some_and(|v| !v.is_empty());
        !shim && !replay && !playstation_pad_present()
    })
}

/// The host pad in the 28-byte `GameInputGamepadState` shape, read from the
/// host's own XInput slot. `false` means "not this source": there is no pad
/// in that slot, or the host refused the read, and the seam runs the HLE
/// reading whole.
#[cfg(windows)]
pub fn host_pad_bytes(slot: usize, out: *mut u8) -> bool {
    if out.is_null() || slot >= PADS || !plain_host_pads() {
        return false;
    }
    let Some(pad) = enginehook_pads::xinput_now(slot) else {
        return false;
    };
    // SAFETY: `out` is the engine's 28-byte state buffer the site passed; the
    // copy is exactly `size_of::<PadState>()`.
    unsafe {
        std::ptr::copy_nonoverlapping(
            (&raw const pad).cast::<u8>(),
            out,
            std::mem::size_of::<PadState>(),
        )
    };
    true
}
