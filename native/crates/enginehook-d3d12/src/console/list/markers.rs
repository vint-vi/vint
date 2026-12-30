//! The watchdog's pass-marker block and slot `0x238`
//! `Write32BitValueBottomOfPipeX`.
//!
//! The adapter's seam `create/marker-block` books it as one
//! `Purpose::Readback` buffer (GPU writes, CPU reads its hang report) and
//! hands the engine the mapped pointer; it then registers the block here once.
//! Slot `0x238` turns the engine's address back into the buffer's GPU address
//! with one range check against that one block (no table) and records
//! `WriteBufferImmediate(MARKER_OUT)`. The CPU zeroes each frame's 72 bytes
//! and reads the markers straight from the same mapping: no copy. A readback
//! heap lives in system memory, so the markers stay readable after a device
//! removal.

use std::sync::OnceLock;

use windows::Win32::Graphics::Direct3D12::{
    ID3D12Device, D3D12_COMMAND_LIST_SUPPORT_FLAG_COMPUTE, D3D12_COMMAND_LIST_SUPPORT_FLAG_DIRECT,
    D3D12_FEATURE_D3D12_OPTIONS3, D3D12_FEATURE_DATA_D3D12_OPTIONS3,
};

use super::*;

/// The one registered marker block: its mapped CPU base, its GPU address and
/// its size in bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MarkerBlock {
    pub cpu: u64,
    pub gpu_va: u64,
    pub bytes: u64,
}

static BLOCK: OnceLock<MarkerBlock> = OnceLock::new();

/// A second registration.
pub const MARKER_BLOCK_SECOND: &str = "marker-block-second";
/// The adapter cannot record `WriteBufferImmediate` on direct and compute lists.
pub const MARKER_WRITES_UNSUPPORTED: &str = "marker-writes-unsupported";
/// A block with a null pointer, a null GPU address or no bytes.
pub const MARKER_BLOCK_SHAPE: &str = "marker-block-shape";

/// Whether `device` records `WriteBufferImmediate` on the two list kinds the
/// title writes markers on (`D3D12_FEATURE_D3D12_OPTIONS3`). Checked before
/// the block is booked.
pub fn marker_writes_supported(device: &ID3D12Device) -> std::result::Result<(), &'static str> {
    let mut options = D3D12_FEATURE_DATA_D3D12_OPTIONS3::default();
    // SAFETY: `options` is the live out value of the size the feature names.
    unsafe {
        device.CheckFeatureSupport(
            D3D12_FEATURE_D3D12_OPTIONS3,
            (&mut options as *mut D3D12_FEATURE_DATA_D3D12_OPTIONS3).cast(),
            std::mem::size_of::<D3D12_FEATURE_DATA_D3D12_OPTIONS3>() as u32,
        )
    }
    .map_err(|_| MARKER_WRITES_UNSUPPORTED)?;
    let needed = D3D12_COMMAND_LIST_SUPPORT_FLAG_DIRECT.0 | D3D12_COMMAND_LIST_SUPPORT_FLAG_COMPUTE.0;
    if options.WriteBufferImmediateSupportFlags.0 & needed != needed {
        return Err(MARKER_WRITES_UNSUPPORTED);
    }
    Ok(())
}

/// Registers the booked marker block; once per process.
pub fn register_marker_block(block: MarkerBlock) -> std::result::Result<(), &'static str> {
    if block.cpu == 0 || block.gpu_va == 0 || block.bytes == 0 {
        return Err(MARKER_BLOCK_SHAPE);
    }
    BLOCK.set(block).map_err(|_| MARKER_BLOCK_SECOND)
}

/// Whether a marker block is registered (the adapter refuses a second one
/// before it books anything).
pub fn marker_block_registered() -> bool {
    BLOCK.get().is_some()
}

/// The block's 54 words now, for the hang report; `None` before it exists or
/// when it is not the engine's 216 bytes.
#[cold]
pub(crate) fn marker_words() -> Option<[u32; crate::measure::gpu_trail::WORDS]> {
    let block = BLOCK.get().filter(|block| block.bytes == size_of::<[u32; crate::measure::gpu_trail::WORDS]>() as u64)?;
    // SAFETY: inside the registered mapping, which lives for the process; the
    // GPU may write it, hence volatile.
    Some(std::array::from_fn(|at| unsafe { (block.cpu as *const u32).add(at).read_volatile() }))
}

/// The GPU address of the 32-bit write at `write.address`, or the named shape
/// the slot refuses with: no block yet, a mode other than the plain value
/// (`flush 0`, `flags 0`, the only one the boot callers pass), or an address
/// outside the block or not 4-byte aligned.
pub(super) fn marker_target(
    block: Option<&MarkerBlock>,
    write: &ValueWrite,
) -> std::result::Result<u64, &'static str> {
    let Some(block) = block else {
        return Err("write32-no-marker-block");
    };
    if write.flush != 0 || write.flags != 0 {
        return Err("write32-mode-unported");
    }
    let offset = write.address.wrapping_sub(block.cpu);
    if write.address < block.cpu || offset % 4 != 0 || offset.saturating_add(4) > block.bytes {
        return Err("write32-cpu-destination");
    }
    Ok(block.gpu_va + offset)
}

/// `Write32BitValueBottomOfPipeX(address, value, flush, flags)` (`+0x238`):
/// the boot callers write a pass marker into the block. Recorded on either
/// list kind (`List::write_marks`); any other destination or mode stops by
/// name with every argument.
pub(super) extern "system" fn write_32bit_value_bottom_of_pipe_x(
    this: This,
    address: u64,
    value: u32,
    flush: u32,
    flags: u32,
) -> HRESULT {
    let write = ValueWrite { address, value: u64::from(value), flush, flags };
    let offset = console_slot::WRITE_32BIT_VALUE_BOTTOM_OF_PIPE_X;
    let va = match marker_target(BLOCK.get(), &write) {
        Ok(va) => va,
        Err(shape) => return refuse_write(this, offset, shape, write),
    };
    let Ok(native) = recording_any(this) else {
        return E_INVALIDARG;
    };
    let byte = write.address - BLOCK.get().map_or(0, |b| b.cpu);
    // The title's write, with the hang report's stretch boundary in the same
    // host call (`gpu_trail`).
    super::trail::marker(this, native, va, value, byte / 4 % crate::measure::gpu_trail::CELLS as u64);
    // The measuring build's engine-pass boundary (`gpu_time::marker`);
    // nothing without telemetry.
    super::pass_time::marker(this, native.raw(), byte, value);
    enginehook_telemetry::count!(MARKER_WRITES);
    S_OK
}
