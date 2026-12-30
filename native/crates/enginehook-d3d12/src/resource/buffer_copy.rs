//! A GPU copy of a byte range of one buffer into another (seam
//! `create/streamed-chunks-gpu`): a
//! buffer whose content the engine stated in a GPU chunk (class-B bytes that
//! DirectStorage loaded into VRAM) gets them by `CopyBufferRegion` on the
//! copy queue, never through the CPU.
//!
//! Ordering: the lease names the source (`lease_for`), so a stored load
//! still pending in it keeps the copy on the CPU until it landed
//! (`resource::loads`), and orders the destination behind any upload recorded into it earlier. The caller books
//! the returned value as the destination's content and a read of the source
//! (`ResourceBook::with_copied`).

use enginehook_contract::plan::Purpose;
use enginehook_contract::refusal::Refusal;
use enginehook_telemetry::{count, counters};
use windows::Win32::Graphics::Direct3D12::ID3D12Resource;

use super::buffer::HostBuffer;
use super::upload::{Region, UploadList, Uploader};
use super::upload_queues::Engine;

counters! {
    pub BUFFER_COPIES = "resource/buffer-copies";
    pub BUFFER_COPY_BYTES = "resource/buffer-copy-bytes";
}

/// A copy of no bytes, or a range outside either buffer.
pub const COPY_RANGE: Refusal = Refusal::new("buffer-copy-range");
/// A destination that is not GPU-only memory (an upload or readback heap is
/// never a copy destination of this op).
pub const COPY_PURPOSE: Refusal = Refusal::new("buffer-copy-purpose");

/// Checks a copy of `len` bytes from `source_offset` of a `source_size`-byte
/// buffer to offset 0 of `dest_size` bytes (pure).
pub fn check(source_offset: u64, source_size: u64, len: u64, dest_size: u64) -> Result<(), Refusal> {
    let end = source_offset.checked_add(len).ok_or(COPY_RANGE)?;
    if len == 0 || end > source_size || len > dest_size {
        return Err(COPY_RANGE);
    }
    Ok(())
}

/// Records the copy of `source[source_offset .. + len]` into `dest[0 .. len]`
/// on the uploader's timeline and answers its value. `dest` is given content.
pub fn copy_from_buffer(uploader: &Uploader, source: &ID3D12Resource, source_offset: u64, source_size: u64, dest: &HostBuffer, purpose: Purpose, len: u64) -> Result<u64, Refusal> {
    if purpose != Purpose::GpuOnly {
        return Err(COPY_PURPOSE);
    }
    check(source_offset, source_size, len, dest.size())?;
    let lease = uploader
        .lease_for(source, Region::bytes(source_offset, len), crate::resource::upload::Class::Visible)
        .reads()
        .orders(dest.resource(), Region::bytes(0, len))
        .on(Engine::Copy);
    let record = |list: &UploadList<'_>| {
        // SAFETY: both buffers outlive the recording (the book holds them;
        // the source's retirement waits this copy, `copy_read`); the range
        // was checked above. Buffers in COMMON are promoted to COPY_SOURCE /
        // COPY_DEST implicitly and decay after the batch executes.
        unsafe { list.raw().CopyBufferRegion(dest.resource(), 0, source, source_offset, len) };
        dest.mark_written();
        Ok(None)
    };
    let value = uploader.record_live(lease, || dest.written(), record)?;
    count!(BUFFER_COPIES);
    count!(BUFFER_COPY_BYTES, len);
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_copy_range_is_checked_before_recording() {
        assert_eq!(check(0x100, 0x1000, 0x200, 0x200), Ok(()));
        assert_eq!(check(0xE00, 0x1000, 0x200, 0x200), Ok(()));
        assert_eq!(check(0xE01, 0x1000, 0x200, 0x200), Err(COPY_RANGE), "past the source");
        assert_eq!(check(0, 0x1000, 0x200, 0x1FF), Err(COPY_RANGE), "past the destination");
        assert_eq!(check(0, 0x1000, 0, 0x200), Err(COPY_RANGE), "no bytes");
        assert_eq!(check(u64::MAX, 0x1000, 2, 0x200), Err(COPY_RANGE), "overflow");
    }
}
