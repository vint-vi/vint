//! The block is 3 frames x 18 u32 markers: the GPU writes them at the bottom
//! of the pipe (list slot `0x238`), the CPU zeroes each frame's 72 bytes and
//! reads them in its hang report. GPU writes / CPU reads: one
//! `Purpose::Readback` buffer booked in the `ResourceBook`, persistently
//! mapped; the engine gets the mapped pointer as the block, and the list layer
//! gets the block once to resolve the slot's address. Nothing is copied. The
//! block lives as long as the device (the title never frees it apart from the
//! staging block).
//!
//! The same decision books the hang report's own cells
//! (`enginehook_d3d12::measure::gpu_trail`): a
//! second `Purpose::Readback` buffer with the same life.

use enginehook_contract::plan::{BufferFlags, BufferPlan, Plan, Purpose};
use enginehook_contract::refusal::{Refusal, stop};
use enginehook_d3d12::console::list::{
    MarkerBlock, marker_block_registered, marker_writes_supported, register_marker_block,
};
use enginehook_d3d12::measure::gpu_trail::{self, TRAIL_BYTES, TrailBlock};
use enginehook_telemetry::count;

use super::{DeviceOwner, owner};

/// Seam of the marker block.
pub const SEAM_MARKER: &str = "create/marker-block";
/// The block size and alignment the engine asks (`ecx`, `edx` at the call).
pub const MARKER_BYTES: usize = 216;
pub const MARKER_ALIGN: usize = 4;

enginehook_telemetry::counters! {
    pub MARKER_BOOKED = "device/marker-block";
    pub MARKER_REFUSED = "device/marker-block-refused";
}

const MARKER_SHAPE: Refusal = Refusal::new("marker-block-shape");
const MARKER_NO_DEVICE: Refusal = Refusal::new("marker-block-no-device");
const MARKER_SECOND: Refusal = Refusal::new("marker-block-second");
const MARKER_UNMAPPED: Refusal = Refusal::new("marker-block-unmapped");
const TRAIL_SECOND: Refusal = Refusal::new(gpu_trail::TRAIL_SECOND);

/// The request's shape: exactly the engine's `(216, 4)`.
pub fn validate_marker(size: usize, align: usize) -> Result<(), Refusal> {
    if size != MARKER_BYTES || align != MARKER_ALIGN {
        return Err(MARKER_SHAPE);
    }
    Ok(())
}

/// Books the block on `owner` and registers it with the list layer; answers
/// the mapped pointer. A failure after the book holds the entry releases it.
pub fn book_marker_block(owner: &DeviceOwner, size: usize, align: usize) -> Result<usize, Refusal> {
    validate_marker(size, align)?;
    if marker_block_registered() {
        return Err(MARKER_SECOND);
    }
    marker_writes_supported(owner.backend().device()).map_err(Refusal::new)?;
    book_trail(owner)?;
    let plan = BufferPlan {
        size: MARKER_BYTES as u64,
        stride: 0,
        flags: BufferFlags::default(),
        purpose: Purpose::Readback,
    };
    let book = owner.book();
    let (key, published) = book.create(Plan::Buffer(plan))?;
    let block = MarkerBlock {
        cpu: published.mapped as u64,
        gpu_va: published.gpu_va,
        bytes: MARKER_BYTES as u64,
    };
    #[cfg(feature = "diagnostics")]
    name_block(book, key, "title pass markers");
    let registered = if published.mapped == 0 {
        Err(MARKER_UNMAPPED)
    } else {
        register_marker_block(block).map_err(Refusal::new)
    };
    if let Err(refusal) = registered {
        let _ = book.release(key, 0);
        return Err(refusal);
    }
    Ok(published.mapped)
}

/// Books the hang report's cells and registers them; a refusal after the book
/// holds the entry releases it.
fn book_trail(owner: &DeviceOwner) -> Result<(), Refusal> {
    if gpu_trail::registered() {
        return Err(TRAIL_SECOND);
    }
    book_cells(owner, "hang report cells", TRAIL_BYTES, gpu_trail::register)?;
    #[cfg(feature = "diagnostics")]
    book_cells(owner, "hang report step cells", gpu_trail::steps::STEP_BYTES, gpu_trail::steps::register)?;
    Ok(())
}

fn book_cells(
    owner: &DeviceOwner,
    what: &'static str,
    bytes: u64,
    register: fn(TrailBlock) -> Result<(), &'static str>,
) -> Result<(), Refusal> {
    let plan = BufferPlan {
        size: bytes,
        stride: 0,
        flags: BufferFlags::default(),
        purpose: Purpose::Readback,
    };
    let book = owner.book();
    let (key, published) = book.create(Plan::Buffer(plan))?;
    // The debug layer names a resource by this pointer, and calls every queue's
    // write into these cells a race (id 1047): each list has its own cells.
    tracing::info!(resource = format_args!("{:#x}", published.resource), bytes, "{what}");
    #[cfg(feature = "diagnostics")]
    name_block(book, key, what);
    let block = TrailBlock { cpu: published.mapped as u64, gpu_va: published.gpu_va, bytes };
    register(block).map_err(|shape| {
        let _ = book.release(key, 0);
        Refusal::new(shape)
    })
}

/// The name the debug layer prints for a block booked here.
#[cfg(feature = "diagnostics")]
fn name_block(
    book: &enginehook_core::resources::ResourceBook<enginehook_d3d12::resource::D3d12Backend>,
    key: enginehook_core::resources::Key,
    what: &str,
) {
    let _ = book.with(key, |host, _| {
        if let enginehook_d3d12::resource::HostResource::Buffer(buffer) = host {
            enginehook_d3d12::measure::debug_name::set(buffer.resource(), format_args!("{what}"));
        }
    });
}

pub extern "system" fn marker_block_alloc(size: usize, align: usize) -> *mut u8 {
    let result = owner()
        .ok_or(MARKER_NO_DEVICE)
        .and_then(|owner| book_marker_block(owner, size, align));
    match result {
        Ok(mapped) => {
            count!(MARKER_BOOKED, size);
            mapped as *mut u8
        }
        Err(refusal) => {
            count!(MARKER_REFUSED);
            stop(SEAM_MARKER, refusal)
        }
    }
}
