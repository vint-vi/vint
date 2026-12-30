//! Buffer views over a chunk's memory ([`super::buffer_view`]): the pure
//! placement at the alignments devices answer (8 B, 256 B, 64 KiB), and on
//! WARP (never the real GPU) views placed inside a GPU-only buffer: the bytes
//! at a view's lead, its GPU address `buffer + offset`, and what a shader
//! reads through the engine's descs. WARP grants no tight placement, so
//! nearly every offset has a lead there; the tight placement itself is the
//! device fact `alloc/tests_tight.rs` checks on the hardware.

use std::sync::Arc;

use enginehook_contract::plan::{BufferFlags, BufferPlan, Purpose};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_HEAP_TYPE_READBACK, D3D12_RANGE, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_COPY_DEST, ID3D12Device, ID3D12Resource,
};

use super::alloc::{Allocator, AllocatorConfig};
use super::buffer::{HostBuffer, committed_buffer};
use super::buffer_view::{Placement, VIEW_ALIGNMENT, VIEW_PURPOSE, VIEW_RANGE, VIEW_SHAPE, VIEW_SOURCE, lead_of, placement, view_of};
use super::tests::{bound_uploader, wait_fence};
use super::upload_queues::Engine;
use crate::resource::upload::Uploader;
use crate::device::DeviceInfo;
use crate::heap::RESOURCE_FLAG_USE_TIGHT_ALIGNMENT;

/// A GPU-only buffer of `size` bytes.
pub(crate) fn gpu(size: u64) -> BufferPlan {
    BufferPlan { size, stride: 0, flags: BufferFlags::default(), purpose: Purpose::GpuOnly }
}

/// A device that answers `alignment` for every buffer and rounds its size to
/// `unit`; counts the questions.
fn device(alignment: u64, unit: u64, asked: &mut u32) -> impl FnMut(u64) -> Result<(u64, u64), enginehook_contract::refusal::Refusal> + '_ {
    move |width| {
        *asked += 1;
        Ok((width.next_multiple_of(unit), alignment))
    }
}

#[test]
fn an_object_on_the_alignment_is_placed_as_it_is_with_one_question() {
    for (alignment, unit, offset) in [(8, 8, 0x100), (8, 8, 0x108), (256, 1, 0x100), (0x1_0000, 0x1_0000, 0x1_0000)] {
        let mut asked = 0;
        let placed = placement((0x1_0000, 0x4_0000), offset, 0x200, device(alignment, unit, &mut asked));
        assert_eq!(placed, Ok(Placement { start: 0x1_0000 + offset, lead: 0 }), "{alignment}");
        assert_eq!(asked, 1, "{alignment}");
    }
}

#[test]
fn an_object_off_the_alignment_starts_before_it_with_a_lead() {
    // The live stop: 0x1bf0 bytes on a device that answers 256.
    let mut asked = 0;
    let placed = placement((0x1_0000, 0x4000), 0xA10, 0x1BF0, device(256, 1, &mut asked));
    assert_eq!(placed, Ok(Placement { start: 0x1_0A00, lead: 0x10 }));
    assert_eq!(asked, 2);
    // No tight tier: 64 KiB, sizes rounded to it.
    let whole = (0x1_0000, 0x4_0000);
    let mut asked = 0;
    assert_eq!(placement(whole, 0x2_3450, 0x200, device(0x1_0000, 0x1_0000, &mut asked)), Ok(Placement { start: 0x3_0000, lead: 0x3450 }));
    // Every start of a chunk's object at every alignment: on the alignment,
    // inside the chunk, the object's own bytes at the lead.
    for alignment in [8u64, 256, 0x1_0000] {
        for offset in (0..0x3_0000u64).step_by(0x7F0) {
            let mut asked = 0;
            let p = placement(whole, offset, 0x1230, device(alignment, alignment, &mut asked)).unwrap();
            assert_eq!(p.start % alignment, 0);
            assert_eq!(p.start + p.lead, whole.0 + offset);
            assert!(p.lead < alignment && p.start >= whole.0);
        }
    }
}

/// The live stop.
#[test]
fn a_device_that_takes_more_than_the_width_starts_the_view_earlier() {
    let place = |source: (u64, u64), alignment: u64| {
        let mut asked = 0;
        let placed = placement(source, 0xB_7FC0, 0x1_2FC0, |width| {
            asked += 1;
            Ok((if width > 0x1_0000 { width.next_multiple_of(0x1_0000) } else { width }, alignment))
        });
        (placed, asked)
    };
    for source in [0u64, 0x1_0000, 0x7_3100] {
        for alignment in [8, 128, 256] {
            let expected = Placement { start: source + 0xB_0000, lead: 0x7FC0 };
            assert_eq!(place((source, 0xD_0000), alignment), (Ok(expected), 2), "{source:#x} {alignment}");
        }
    }
    // The same object with room behind it stays where it lies.
    assert_eq!(place((0, 0xE_0000), 8), (Ok(Placement { start: 0xB_7FC0, lead: 0 }), 1));
}

/// Whatever units a device rounds sizes and alignments to, a source made on
/// it takes a view of every object in it, inside its own memory.
#[test]
fn every_object_of_a_source_has_a_view_on_every_device() {
    for alignment in [8u64, 16, 128, 256, 0x1000, 0x1_0000] {
        for unit in [1u64, 8, 256, 0x400, 0x1000, 0x8000, 0x1_0000, 0x2_0000] {
            for above in [0u64, 0x1_0000] {
                let bytes = |width: u64| if width > above { width.next_multiple_of(unit) } else { width };
                for chunk in [0x40u64, 0x1230, 0xFFF0, 0x1_0010, 0x2_4560, 0xD_0000] {
                    // As the allocator takes it: the device's size, in whole 256 bytes.
                    let source = (3 * alignment.max(256), bytes(chunk).next_multiple_of(256));
                    for size in [0x10u64, 0x200, 0x1230, 0x1_0000, 0x1_2FC0, chunk].into_iter().filter(|&size| size <= chunk) {
                        let last = chunk - size;
                        for offset in [0, last / 3, last / 2, last.saturating_sub(0x90), last].map(|o| o & !15) {
                            let mut asked = 0;
                            let p = placement(source, offset, size, |width| {
                                asked += 1;
                                Ok((bytes(width), alignment))
                            })
                            .unwrap_or_else(|why| panic!("{why} {alignment:#x} {unit:#x} {chunk:#x} {size:#x} {offset:#x}"));
                            assert_eq!(p.start % alignment, 0);
                            assert_eq!(p.start + p.lead, source.0 + offset, "the object's own bytes at the lead");
                            assert!(p.start >= source.0 && p.start + bytes(size + p.lead) <= source.0 + source.1);
                            assert_eq!(p.lead % 16, 0, "every element the title's views have keeps its place");
                            assert!(asked <= 3, "{asked} questions");
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn a_view_the_device_cannot_place_is_refused() {
    let mut n = 0;
    assert_eq!(placement((0x1_0000, 0x4000), 0x3E00, 0x200, device(8, 8, &mut n)), Ok(Placement { start: 0x1_3E00, lead: 0 }), "ends at the room");
    assert_eq!(placement((0x1_0000, 0x4000), 0x3E01, 0x200, device(1, 1, &mut n)), Err(VIEW_RANGE), "past the room");
    assert_eq!(placement((0x1_0000, 0x4000), 0x3E00, 0x200, device(8, 0x8000, &mut n)), Err(VIEW_RANGE), "the device needs more than the room");
    assert_eq!(placement((u64::MAX - 0xFF, 0x4000), 0, 8, device(8, 8, &mut n)), Err(VIEW_RANGE), "the source's end overflows");
    assert_eq!(placement((0x1_0100, 0x4000), 0x10, 0x200, device(0x1_0000, 1, &mut n)), Err(VIEW_RANGE), "would start before the source");
    assert_eq!(placement((0, 0x4000), 0, 0, device(8, 8, &mut n)), Err(VIEW_SHAPE));
    assert_eq!(placement((0, 0x4000), u64::MAX, 2, device(8, 8, &mut n)), Err(VIEW_RANGE), "overflow");
    assert_eq!(placement((0, 0x4000), 8, 8, device(0, 8, &mut n)), Err(VIEW_ALIGNMENT));
    assert_eq!(placement((0, 0x4000), 8, 8, device(24, 8, &mut n)), Err(VIEW_ALIGNMENT));
    // The longer buffer has a coarser alignment: the start moves once more.
    let grows = |width: u64| Ok((width, if width > 0x100 { 256 } else { 16 }));
    assert_eq!(placement((0, 0x4000), 0x1F8, 0xFC, grows), Ok(Placement { start: 0x100, lead: 0xF8 }));
}

/// A 1 MiB GPU-only chunk on `device`, loaded with [`pattern`].
pub(crate) fn loaded_chunk(device: &ID3D12Device) -> (Arc<Allocator>, Uploader, HostBuffer) {
    let info = DeviceInfo::from_device(device).unwrap();
    let allocator = Arc::new(Allocator::new(device.clone(), &info, AllocatorConfig { block_bytes: 64 << 20 }).unwrap());
    let up = bound_uploader(device);
    let chunk = HostBuffer::create(&allocator, &gpu(1 << 20)).unwrap();
    let mut lease = up.lease_for(chunk.resource(), crate::resource::upload::Region::WHOLE, crate::resource::upload::Class::Visible).on(Engine::Copy);
    let mut stage = lease.alloc(1 << 20, 16).unwrap();
    stage.bytes_mut().copy_from_slice(&pattern());
    let loaded = up
        .record_live(lease, || false, |list| {
            // SAFETY: both buffers live until the fence below; whole range.
            unsafe { list.raw().CopyBufferRegion(chunk.resource(), 0, stage.resource(), stage.offset(), 1 << 20) };
            Ok(None)
        })
        .unwrap();
    wait_fence(&up, loaded);
    (allocator, up, chunk)
}

/// The chunk's bytes.
pub(crate) fn pattern() -> Vec<u8> {
    (0..(1u32 << 20)).map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8).collect()
}

/// The bytes of a mapped readback buffer.
pub(crate) fn read_back(readback: &ID3D12Resource, len: usize) -> Vec<u8> {
    let mut mapped: *mut core::ffi::c_void = std::ptr::null_mut();
    // SAFETY: a readback buffer of at least `len` bytes, mapped for the read.
    unsafe {
        readback.Map(0, Some(&D3D12_RANGE { Begin: 0, End: len }), Some(&mut mapped)).unwrap();
        let got = std::slice::from_raw_parts(mapped.cast::<u8>(), len).to_vec();
        readback.Unmap(0, None);
        got
    }
}

#[test]
fn a_view_reads_the_chunks_bytes_at_its_offset_on_warp() {
    let device = crate::texture::gpu_detile::tests::warp_device();
    let tight = DeviceInfo::from_device(&device).unwrap().heap_facts.tight_buffers;
    let (allocator, up, chunk) = loaded_chunk(&device);
    let pattern = pattern();

    // On the coarsest alignment, off every alignment but 16, and a wide one
    // that ends with the chunk.
    for (offset, len) in [(0x3_0000u64, 0x1230u64), (0x2_3450, 0x1230), (0x10, 0x1230), ((1 << 20) - 0x1_2FC0, 0x1_2FC0)] {
        let view = view_of(&allocator, &chunk, &gpu(len), offset).unwrap();
        assert!(view.is_view() && view.allocation().is_none() && view.recycle_key().is_none());
        assert_eq!(view.gpu_va(), chunk.gpu_va() + offset, "the address the title reads in its record");
        assert_eq!(view.size(), len);
        if !tight {
            assert_eq!(view.lead(), offset % 0x1_0000, "64 KiB placement");
        }
        assert_eq!(lead_of(view.resource()), Ok(view.lead()), "the pointer answers its lead");
        // SAFETY: a live resource.
        let desc = unsafe { view.resource().GetDesc() };
        assert_eq!(desc.Width, view.lead() + len);
        assert_eq!(desc.Flags.0 & RESOURCE_FLAG_USE_TIGHT_ALIGNMENT.0 != 0, tight);

        let readback = committed_buffer(&device, D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_STATE_COPY_DEST, len, D3D12_RESOURCE_FLAG_NONE).unwrap();
        let lease = up.lease_for(view.resource(), crate::resource::upload::Region::WHOLE, crate::resource::upload::Class::Visible).on(Engine::Copy);
        let read = up
            .record_live(lease, || false, |list| {
                // SAFETY: both buffers live until the fence below.
                unsafe { list.raw().CopyBufferRegion(&readback, 0, view.resource(), view.lead(), len) };
                Ok(None)
            })
            .unwrap();
        wait_fence(&up, read);
        assert!(read_back(&readback, len as usize) == pattern[offset as usize..(offset + len) as usize], "the view aliases the chunk's bytes at {offset:#x}");
    }
    assert_eq!(lead_of(chunk.resource()), Ok(0), "a buffer of its own has no lead");

    // Refusals: a view of a view, a CPU-visible plan, a range past the chunk.
    let view = view_of(&allocator, &chunk, &gpu(0x100), 0x2_3450).unwrap();
    assert_eq!(view_of(&allocator, &view, &gpu(16), 0).unwrap_err(), VIEW_SOURCE);
    let upload = BufferPlan { purpose: Purpose::Upload { persistent_map: true }, ..gpu(16) };
    assert_eq!(view_of(&allocator, &chunk, &upload, 0).unwrap_err(), VIEW_PURPOSE);
    assert_eq!(view_of(&allocator, &chunk, &gpu(0x100), (1 << 20) - 0x80).unwrap_err(), VIEW_RANGE);
    drop(view);
    drop(chunk);
}
