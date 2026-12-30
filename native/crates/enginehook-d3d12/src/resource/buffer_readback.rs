//! GPU copies of byte ranges of GPU-only buffers into a readback buffer, for
//! the engine code that reads streamed content on the CPU (seam
//! `create/streamed-chunks-gpu`).
//!
//! The caller books the copies (`ResourceBook::with_copied`), waits for the
//! newest value ([`Uploader::wait_executed`]) and only then reads the mapping: a
//! readback buffer stays mapped, and `Map` waits for nothing. A load still
//! pending in the source keeps the copy on the CPU until it landed, as for
//! every copy out of a chunk ([`super::buffer_copy`]).

use enginehook_contract::plan::Purpose;
use enginehook_contract::refusal::Refusal;
use enginehook_telemetry::{count, counters};

use super::buffer::HostBuffer;
use super::buffer_copy;
use super::upload::{Region, UploadList, Uploader};
use super::upload_queues::Engine;

counters! {
    pub BUFFER_READBACKS = "resource/buffer-readbacks";
    pub BUFFER_READBACK_BYTES = "resource/buffer-readback-bytes";
}

/// A destination that is not a readback buffer.
pub const READBACK_PURPOSE: Refusal = Refusal::new("buffer-readback-purpose");

/// Records the copy of `source[offset .. + len]` into `dest[at .. + len]` on
/// the copy queue and answers its value.
pub fn record(uploader: &Uploader, source: &HostBuffer, offset: u64, dest: &HostBuffer, at: u64, len: u64) -> Result<u64, Refusal> {
    if dest.purpose() != Purpose::Readback {
        return Err(READBACK_PURPOSE);
    }
    let room = dest.size().checked_sub(at).ok_or(buffer_copy::COPY_RANGE)?;
    buffer_copy::check(offset, source.size(), len, room)?;
    let lease = uploader
        .lease_for(source.resource(), Region::bytes(offset, len), crate::resource::upload::Class::Streamed)
        .reads()
        .orders(dest.resource(), Region::bytes(at, len))
        .on(Engine::Copy);
    let copy = |list: &UploadList<'_>| {
        // SAFETY: the book holds both buffers until this copy ran; both
        // ranges were checked. The source is promoted from COMMON, a readback
        // buffer always is a copy destination.
        unsafe { list.raw().CopyBufferRegion(dest.resource(), at, source.resource(), offset, len) };
        Ok(None)
    };
    let value = uploader.record(lease, copy)?;
    count!(BUFFER_READBACKS);
    count!(BUFFER_READBACK_BYTES, len);
    Ok(value)
}

/// The bytes of a readback buffer. Its caller waited for every copy into it.
pub fn bytes(buffer: &HostBuffer) -> Result<&[u8], Refusal> {
    if buffer.purpose() != Purpose::Readback || buffer.mapped().is_null() {
        return Err(READBACK_PURPOSE);
    }
    // SAFETY: a readback buffer is mapped whole for its life; the GPU does
    // not write it any more (caller).
    Ok(unsafe { std::slice::from_raw_parts(buffer.mapped().cast::<u8>(), buffer.size() as usize) })
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use enginehook_contract::plan::{BufferFlags, BufferPlan};

    use super::super::alloc::{Allocator, AllocatorConfig};
    use super::super::tests::bound_uploader;
    use super::*;
    use crate::device::DeviceInfo;

    fn plan(size: u64, purpose: Purpose) -> BufferPlan {
        BufferPlan { size, stride: 0, flags: BufferFlags::default(), purpose }
    }

    #[test]
    fn several_ranges_come_back_in_one_buffer() {
        let device = crate::texture::gpu_detile::tests::warp_device();
        let info = DeviceInfo::from_device(&device).unwrap();
        let allocator = Arc::new(Allocator::new(device.clone(), &info, AllocatorConfig { block_bytes: 64 << 20 }).unwrap());
        let up = bound_uploader(&device);
        let chunk = HostBuffer::create(&allocator, &plan(0x1_0000, Purpose::GpuOnly)).unwrap();
        let pattern: Vec<u8> = (0..0x1_0000u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8).collect();
        let mut lease = up.lease_for(chunk.resource(), Region::WHOLE, crate::resource::upload::Class::Streamed).on(Engine::Copy);
        let mut stage = lease.alloc(pattern.len() as u64, 16).unwrap();
        stage.bytes_mut().copy_from_slice(&pattern);
        up.record(lease, |list| {
            // SAFETY: both buffers live until the wait below; whole range.
            unsafe { list.raw().CopyBufferRegion(chunk.resource(), 0, stage.resource(), stage.offset(), pattern.len() as u64) };
            Ok(None)
        })
        .unwrap();

        // Behind the write, without a wait of the test's own in between.
        let back = HostBuffer::create(&allocator, &plan(0x300, Purpose::Readback)).unwrap();
        record(&up, &chunk, 0x40, &back, 0, 0x100).unwrap();
        record(&up, &chunk, 0x1234, &back, 0x100, 4).unwrap();
        let last = record(&up, &chunk, 0xFE04, &back, 0x104, 0x1FC).unwrap();
        up.wait_copy(last, 10_000).unwrap();
        let got = bytes(&back).unwrap();
        assert_eq!(got[..0x100], pattern[0x40..0x140]);
        assert_eq!(got[0x100..0x104], pattern[0x1234..0x1238]);
        assert_eq!(got[0x104..0x300], pattern[0xFE04..0x1_0000]);

        assert_eq!(record(&up, &chunk, 0, &chunk, 0, 4), Err(READBACK_PURPOSE));
        assert_eq!(record(&up, &chunk, 0xFFFE, &back, 0, 4), Err(buffer_copy::COPY_RANGE), "past the source");
        assert_eq!(record(&up, &chunk, 0, &back, 0x2FE, 4), Err(buffer_copy::COPY_RANGE), "past the destination");
        assert_eq!(record(&up, &chunk, 0, &back, 0x301, 4), Err(buffer_copy::COPY_RANGE), "outside the destination");
        assert_eq!(bytes(&chunk), Err(READBACK_PURPOSE));
    }
}
