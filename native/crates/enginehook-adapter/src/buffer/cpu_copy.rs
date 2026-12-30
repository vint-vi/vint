//! The CPU's copy of a buffer whose content lies in a GPU chunk.
//!
//! The title reads the vertices and indices of a few models on the CPU, through
//! the content pointer of the engine's buffer record (`+0x18`). When that is a
//! token, [`address`] copies the buffer once out of video memory into one booked
//! `Purpose::Readback` buffer, waits for the copy and answers its mapping. The
//! copy is the buffer's child (`ResourceBook::readback`): every later read
//! finds it, and the buffer's release releases it, so the answer is valid as
//! long as the engine's own pointer was. The content does not change: nothing
//! writes a chunk after its load.

use std::num::NonZeroU64;

use enginehook_contract::plan::{BufferFlags, BufferPlan, Plan, Purpose};
use enginehook_contract::refusal::Refusal;
use enginehook_core::resources::{Key, QueueUse, ReadbackChild};
use enginehook_d3d12::resource::upload::DEVICE_LOST;
use enginehook_d3d12::resource::{HostResource, buffer_readback};
use enginehook_telemetry::{count, counters, timed};

use super::record::{Record, off};
use super::{HOST_NOT_BUFFER, UNKNOWN_KEY, ZERO_SIZE};
use crate::device::DeviceOwner;
use crate::first_copy::FirstCopy;
use crate::streamed_chunks::{gpu, gpu_range};

counters! {
    // Buffers copied for the CPU (units: bytes).
    pub COPIES = "buffer/cpu-copies";
    // The copy and its wait.
    pub COPY_TIME = "buffer/cpu-copy-time";
}

/// The copy did not end in time: the GPU does not progress.
pub const WAIT: Refusal = Refusal::new("buffer-cpu-copy-wait");

/// Bound of the wait on the GPU; a load still running into the chunk is waited
/// for as long as the disk takes, any other load not at all
/// (`Uploader::wait_executed`).
const WAIT_MS: u32 = 10_000;

static FIRST_COPY: FirstCopy = FirstCopy::new();

/// Where the CPU reads the content of the engine buffer record `record`: its
/// own pointer, or the CPU's copy when that is a GPU chunk's token.
///
/// # Safety
/// `record` is a live engine buffer record, readable through `+0x28`.
pub unsafe fn address(owner: &DeviceOwner, record: *const u8) -> Result<usize, Refusal> {
    // SAFETY: by this function's contract.
    let (fields, content, resource) = unsafe {
        (
            Record::read(record),
            record.add(off::BACKING).cast::<u64>().read_unaligned() as usize,
            record.add(off::RESOURCE).cast::<u64>().read_unaligned() as usize,
        )
    };
    let content = owner.first_words().content(content);
    if !gpu::is_token(content) {
        return Ok(content);
    }
    let parent = owner.keys().get(resource).ok_or(UNKNOWN_KEY)?;
    let tied = || owner.book().readback().of(parent).map(|tie| Ok(tie.mapped));
    if let Some(mapped) = tied() {
        return mapped;
    }
    let len = u64::from(fields.elem_size) * u64::from(fields.count());
    FIRST_COPY.run(parent, tied, || timed!(COPY_TIME, copy(owner, parent, content, len)))
}

/// Copies `len` bytes at the token `content` for the CPU, waits and ties the
/// copy to `parent`.
fn copy(owner: &DeviceOwner, parent: Key, content: usize, len: u64) -> Result<usize, Refusal> {
    if len == 0 {
        return Err(ZERO_SIZE);
    }
    let width = u32::try_from(len).map_err(|_| HOST_NOT_BUFFER)?;
    let (chunk, offset) = gpu_range(content, len)?.ok_or(gpu::OUTSIDE)?;
    let book = owner.book();
    let plan = BufferPlan { size: len, stride: 0, flags: BufferFlags::default(), purpose: Purpose::Readback };
    let (child, published) = book.create(Plan::Buffer(plan))?;
    let copied = (|| {
        let uploader = owner.backend().uploader();
        let value = book.with_copied(chunk, child, |source, dest| {
            let (HostResource::Buffer(source), HostResource::Buffer(dest)) = (source, dest) else { return Err(HOST_NOT_BUFFER) };
            buffer_readback::record(uploader, source, offset, dest, 0, len).map(NonZeroU64::new)
        })??;
        uploader
            .wait_executed(value.map_or(0, NonZeroU64::get), WAIT_MS)
            .map_err(|why| if why == DEVICE_LOST { why } else { WAIT })?;
        book.readback().attach(ReadbackChild { parent, child, mapped: published.mapped, row_pitch: width, rows: 1, last_copy: 0 })
    })();
    if let Err(refusal) = copied {
        let _ = book.release(child, QueueUse::NONE);
        return Err(refusal);
    }
    count!(COPIES, len);
    Ok(published.mapped)
}
