//! The CPU texel source of the global texel descriptors.
//!
//! - **Decision**: eight savers fill one static descriptor each, once (while its CPU slot is 0; the engine clears it to save
//!   again): `+0x10` = one of the fixed computers the engine builds at init (picked by the texture's selector), `+8` = the
//!   texture's width and height, `+0` = the CPU address the engine asks for the texture. Readers read texels at `+0` plus the
//!   computer's offset. The computer is stored before the call (each saver's store precedes its call).
//! - **Port**: the swizzle row (`linear-swizzle`) makes every fixed computer linear; the call becomes [`descriptor_source`],
//!   which reads the descriptor's computer (row field `computer`, the descriptor's `+0x10`), takes its mip-0 PitchBytes (wrapper
//!   `+16`) and answers one booked `Purpose::Readback` child holding subresource 0 in rows of that pitch
//!   ([`super::cpu_source::copy_once`]: copied once, waited once).
//! - **Failure**: a null computer, a zero pitch, or anything the copy
//!   refuses: named stops. The engine never gets a null source.

use std::sync::atomic::{AtomicUsize, Ordering};

use enginehook_contract::refusal::Refusal;

use super::{DEVICE_MISSING, UNKNOWN_KEY};
use crate::device;

/// The descriptor's computer (`+0x10`) is null at the save, or its rows
/// pitch is 0.
pub const COMPUTER: Refusal = Refusal::new("texture-cpu-descriptor-computer");

/// Rows the hook table has room for (one hook per row, no lookup).
pub const MAX_DESCRIPTORS: usize = 8;

/// The wrapper's mip PitchBytes.
pub(super) const WRAPPER_PITCH: usize = 16;

/// The absolute address of each row's descriptor computer slot.
static COMPUTERS: [AtomicUsize; MAX_DESCRIPTORS] = [const { AtomicUsize::new(0) }; MAX_DESCRIPTORS];

/// The hook of row `index` with its computer slot published; `None` past
/// [`MAX_DESCRIPTORS`].
pub(super) fn hook_for(index: usize, computer: usize) -> Option<usize> {
    let hooks: [usize; MAX_DESCRIPTORS] = [
        descriptor_source::<0> as *const () as usize,
        descriptor_source::<1> as *const () as usize,
        descriptor_source::<2> as *const () as usize,
        descriptor_source::<3> as *const () as usize,
        descriptor_source::<4> as *const () as usize,
        descriptor_source::<5> as *const () as usize,
        descriptor_source::<6> as *const () as usize,
        descriptor_source::<7> as *const () as usize,
    ];
    let hook = *hooks.get(index)?;
    COMPUTERS[index].store(computer, Ordering::Release);
    Some(hook)
}

/// The rows pitch of the computer wrapper at `wrapper`. Pure over memory.
///
/// # Safety
/// `wrapper` is 0 or a live computer wrapper.
pub(super) unsafe fn wrapper_pitch(wrapper: usize) -> Result<u32, Refusal> {
    if wrapper == 0 {
        return Err(COMPUTER);
    }
    // SAFETY: by the contract, a live wrapper of at least 0x48 bytes.
    let pitch = unsafe { ((wrapper + WRAPPER_PITCH) as *const u32).read_unaligned() };
    if pitch == 0 { Err(COMPUTER) } else { Ok(pitch) }
}

/// Replaces the CPU address call of saver `ROW`.
pub extern "system" fn descriptor_source<const ROW: usize>(source: u64, resource: u64) -> u64 {
    let Some(owner) = device::owner() else {
        super::call_sites::stop_at_call(DEVICE_MISSING, source, resource)
    };
    let slot = COMPUTERS[ROW].load(Ordering::Acquire);
    // SAFETY: the row's verified descriptor slot in the image's data; the
    // saver stored the engine's own computer there before this call.
    let wrapper = if slot == 0 { 0 } else { unsafe { (slot as *const usize).read() } };
    // SAFETY: 0 or the engine's computer wrapper.
    let answer = unsafe { wrapper_pitch(wrapper) }.and_then(|pitch| {
        let parent = owner.keys().get(resource as usize).ok_or(UNKNOWN_KEY)?;
        super::cpu_source::copy_once(owner, parent, Some(pitch))
    });
    match answer {
        Ok(mapped) if mapped != 0 => mapped as u64,
        Ok(_) => super::call_sites::stop_at_call(COMPUTER, source, resource),
        Err(refusal) => super::call_sites::stop_at_call(refusal, source, resource),
    }
}
