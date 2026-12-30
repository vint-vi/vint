//! The GPU frame-timer arrays and slot `0x240`
//! `Write64BitValueBottomOfPipeX` with the GPU-timestamp flag.
//!
//! The engine keeps four timestamp timer objects (kind byte `+0x3A == 2`). The
//! adapter's seam `create/timestamp-array` books it as one `Purpose::Readback`
//! buffer, hands the engine the mapped pointer and registers it here with a
//! `TIMESTAMP` query heap of `n` entries.
//!
//! Slot `0x240` turns the engine's address back into `(block, index)` with at
//! most four range checks, then records `EndQuery(TIMESTAMP, index)` and
//! `ResolveQueryData(index, 1)` into the same buffer at `8 * index`. The CPU
//! reads the value one frame later through the object's `GetData` and divides
//! by the frequency the queue answers (`GetTimestampFrequency`, the native
//! direct queue's), so the values are native ticks with no conversion.

use std::sync::OnceLock;

use windows::Win32::Graphics::Direct3D12::{
    ID3D12Device, ID3D12QueryHeap, ID3D12Resource, D3D12_QUERY_HEAP_DESC,
    D3D12_QUERY_HEAP_TYPE_TIMESTAMP, D3D12_QUERY_TYPE_TIMESTAMP,
};

use super::*;

/// The engine's ring of timestamp timer objects.
pub const TIMESTAMP_BLOCKS: usize = 4;

/// One registered timestamp array: the mapped CPU base the engine holds, its
/// entry count, the booked readback buffer and the query heap.
pub struct TimestampBlock {
    pub cpu: u64,
    pub count: u32,
    buffer: ID3D12Resource,
    heap: ID3D12QueryHeap,
}

// SAFETY: D3D12 resources and query heaps are free-threaded; the block is
// written once and only read afterwards.
unsafe impl Send for TimestampBlock {}
// SAFETY: as above.
unsafe impl Sync for TimestampBlock {}

static BLOCKS: [OnceLock<TimestampBlock>; TIMESTAMP_BLOCKS] =
    [OnceLock::new(), OnceLock::new(), OnceLock::new(), OnceLock::new()];

/// More arrays than the engine's ring.
pub const TIMESTAMP_BLOCKS_FULL: &str = "timestamp-blocks-full";
/// A null pointer or no entries.
pub const TIMESTAMP_BLOCK_SHAPE: &str = "timestamp-block-shape";
/// The host refused the query heap.
pub const TIMESTAMP_HEAP_CREATE: &str = "timestamp-heap-create";

/// Creates the array's `TIMESTAMP` query heap and registers the block.
pub fn register_timestamp_block(
    device: &ID3D12Device,
    cpu: u64,
    count: u32,
    buffer: ID3D12Resource,
) -> std::result::Result<(), &'static str> {
    if cpu == 0 || count == 0 {
        return Err(TIMESTAMP_BLOCK_SHAPE);
    }
    let Some(slot) = BLOCKS.iter().find(|slot| slot.get().is_none()) else {
        return Err(TIMESTAMP_BLOCKS_FULL);
    };
    let desc = D3D12_QUERY_HEAP_DESC {
        Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP,
        Count: count,
        NodeMask: 0,
    };
    let mut heap: Option<ID3D12QueryHeap> = None;
    // SAFETY: `desc` is a live local and `heap` a valid out slot.
    unsafe { device.CreateQueryHeap(&desc, &mut heap) }.map_err(|_| TIMESTAMP_HEAP_CREATE)?;
    let heap = heap.ok_or(TIMESTAMP_HEAP_CREATE)?;
    crate::machine::memory::shared_ledger::object(crate::machine::memory::shared_ledger::Item::QueryHeaps, &heap, u64::from(count) * 8);
    #[cfg(feature = "diagnostics")]
    crate::measure::debug_name::set(&buffer, format_args!("title timestamps count={count}"));
    slot.set(TimestampBlock { cpu, count, buffer, heap })
        .map_err(|_| TIMESTAMP_BLOCKS_FULL)
}

/// The `D3D12XBOX_WRITE_VALUE_BOP_FLAG_GPU_TIMESTAMP` flag.
const GPU_TIMESTAMP: u32 = 1;

/// `(cpu base, count)` of a block, the part [`timestamp_target`] decides on.
pub(super) type Range = (u64, u32);

/// The `(block, index)` of the 64-bit write, or the named shape the slot
/// refuses with: a mode other than the GPU timestamp (`flags 1`, `flush 0`,
/// `value 0`), or an address outside every array or not 8-byte aligned.
pub(super) fn timestamp_target(
    ranges: impl Iterator<Item = Range>,
    write: &ValueWrite,
) -> std::result::Result<(usize, u32), &'static str> {
    match write.flags {
        GPU_TIMESTAMP => {}
        0 => return Err("write64-value-unported"),
        _ => return Err("write64-mode-unported"),
    }
    if write.flush != 0 || write.value != 0 {
        return Err("write64-mode-unported");
    }
    for (at, (cpu, count)) in ranges.enumerate() {
        let offset = write.address.wrapping_sub(cpu);
        if write.address >= cpu && offset < u64::from(count) * 8 {
            if offset % 8 != 0 {
                break;
            }
            return Ok((at, (offset / 8) as u32));
        }
    }
    Err("write64-outside-timestamp-array")
}

/// `Write64BitValueBottomOfPipeX(address, value, flush, flags)` (`+0x240`).
pub(super) extern "system" fn write_64bit_value_bottom_of_pipe_x(
    this: This,
    address: u64,
    value: u64,
    flush: u32,
    flags: u32,
) -> HRESULT {
    let write = ValueWrite { address, value, flush, flags };
    if flags == 0 {
        // A plain value: the engine's sync labels.
        return super::labels::write_label(this, write);
    }
    let offset = console_slot::WRITE_64BIT_VALUE_BOTTOM_OF_PIPE_X;
    let blocks = BLOCKS.iter().map_while(OnceLock::get);
    let (at, index) = match timestamp_target(blocks.map(|b| (b.cpu, b.count)), &write) {
        Ok(target) => target,
        Err(shape) => return refuse_write(this, offset, shape, write),
    };
    let Some(block) = BLOCKS[at].get() else {
        return refuse_write(this, offset, "write64-outside-timestamp-array", write);
    };
    let Ok(native) = recording_any(this) else {
        return E_INVALIDARG;
    };
    let list = match native {
        ListHandle::Direct(list) => list.raw(),
        ListHandle::Compute(list) => list.raw(),
    };
    // SAFETY: a live, open host list; the heap and buffer live for the
    // process; `index < count` and `8 * index` is inside the buffer.
    unsafe {
        list.EndQuery(&block.heap, D3D12_QUERY_TYPE_TIMESTAMP, index);
        list.ResolveQueryData(
            &block.heap,
            D3D12_QUERY_TYPE_TIMESTAMP,
            index,
            1,
            &block.buffer,
            u64::from(index) * 8,
        );
    }
    enginehook_telemetry::count!(TIMESTAMP_WRITES);
    super::pass_time::cmd(this, super::pass_time::Cmd::Query);
    S_OK
}
