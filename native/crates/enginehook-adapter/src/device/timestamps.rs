//! The engine stores the answer at `+0x58` (where slot `0x240` writes) and
//! `+0x50`.
//!
//! GPU writes / CPU reads: one `Purpose::Readback` buffer booked in the
//! `ResourceBook`, persistently mapped; the engine gets the mapped pointer and
//! the list layer gets the block (with its `TIMESTAMP` query heap) once.
//! The four arrays live as long as the device.

use enginehook_contract::plan::{BufferFlags, BufferPlan, Plan, Purpose};
use enginehook_contract::refusal::{Refusal, stop};
use enginehook_d3d12::console::list::register_timestamp_block;
use enginehook_d3d12::resource::HostResource;
use enginehook_telemetry::count;

use super::{DeviceOwner, owner};

/// Seam of the timestamp arrays.
pub const SEAM_TIMESTAMPS: &str = "create/timestamp-array";

enginehook_telemetry::counters! {
    pub TIMESTAMP_BOOKED = "device/timestamp-array";
    pub TIMESTAMP_REFUSED = "device/timestamp-array-refused";
}

const TIMESTAMP_SHAPE: Refusal = Refusal::new("timestamp-array-shape");
const TIMESTAMP_NO_DEVICE: Refusal = Refusal::new("timestamp-array-no-device");
const TIMESTAMP_UNMAPPED: Refusal = Refusal::new("timestamp-array-unmapped");
const TIMESTAMP_NOT_BUFFER: Refusal = Refusal::new("timestamp-array-not-buffer");

/// The entry count of a request of `bytes`: a non-zero multiple of 8 whose
/// count fits a query heap.
pub fn timestamp_count(bytes: usize) -> Result<u32, Refusal> {
    if bytes == 0 || bytes % 8 != 0 {
        return Err(TIMESTAMP_SHAPE);
    }
    u32::try_from(bytes / 8).map_err(|_| TIMESTAMP_SHAPE)
}

/// Books one array on `owner` and registers it; answers the mapped pointer.
/// A failure after the book holds the entry releases it.
pub fn book_timestamp_array(owner: &DeviceOwner, bytes: usize) -> Result<usize, Refusal> {
    let count = timestamp_count(bytes)?;
    let plan = BufferPlan {
        size: bytes as u64,
        stride: 0,
        flags: BufferFlags::default(),
        purpose: Purpose::Readback,
    };
    let book = owner.book();
    let (key, published) = book.create(Plan::Buffer(plan))?;
    let registered = (|| {
        if published.mapped == 0 {
            return Err(TIMESTAMP_UNMAPPED);
        }
        let buffer = book
            .with(key, |host, _| match host {
                HostResource::Buffer(buffer) => Some(buffer.resource().clone()),
                _ => None,
            })?
            .ok_or(TIMESTAMP_NOT_BUFFER)?;
        let device = owner.backend().device();
        register_timestamp_block(device, published.mapped as u64, count, buffer).map_err(Refusal::new)
    })();
    if let Err(refusal) = registered {
        let _ = book.release(key, 0);
        return Err(refusal);
    }
    Ok(published.mapped)
}

pub extern "system" fn timestamp_array_alloc(bytes: usize) -> *mut u8 {
    let result = owner()
        .ok_or(TIMESTAMP_NO_DEVICE)
        .and_then(|owner| book_timestamp_array(owner, bytes));
    match result {
        Ok(mapped) => {
            count!(TIMESTAMP_BOOKED, bytes);
            mapped as *mut u8
        }
        Err(refusal) => {
            count!(TIMESTAMP_REFUSED);
            stop(SEAM_TIMESTAMPS, refusal)
        }
    }
}
