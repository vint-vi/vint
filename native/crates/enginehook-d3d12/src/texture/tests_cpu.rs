//! CPU-written and readback textures on a real device: lock, write, commit,
//! copy, read back; the named refusals of their CPU sides.

use enginehook_contract::plan::{Decode, Dimension, Purpose, TextureFlags, TexturePlan, TextureShape};
use enginehook_core::resources::QueueUse;
use windows::core::Interface;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_HEAP_TYPE_READBACK, D3D12_RANGE, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_COPY_DEST,
    ID3D12Device, ID3D12Resource,
};

use super::cpu::{CpuSide, Footprint, READBACK_NOT_READY, READBACK_NO_PRODUCER, CPU_WRITE_RELOCKED, CPU_WRITE_NOT_LOCKED, SLOTS, Slot, choose};
use super::*;
use crate::resource::buffer::committed_buffer;
use crate::resource::tests::{ring_test_device, wait_fence};
use crate::resource::upload::Uploader;

/// R32_FLOAT 128x72 with 3 mips: the shape of the engine's CPU-written holder.
fn plan(purpose: Purpose) -> TexturePlan {
    TexturePlan {
        shape: TextureShape { dimension: Dimension::Texture2D, width: 128, height: 72, depth_or_array: 1, mips: 3, samples: 1 },
        format: 41,
        flags: TextureFlags::default(),
        purpose,
        decode: Decode::None,
        cast: 0,
        layout: enginehook_contract::plan::InitialLayout::ShaderResource,
        clear: None,
    }
}

const UPLOAD: Purpose = Purpose::Upload { persistent_map: false };

pub(crate) fn allocator_on(device: &ID3D12Device) -> Arc<Allocator> {
    use crate::device::DeviceInfo;
    use crate::resource::alloc::AllocatorConfig;
    let info = DeviceInfo::from_device(device).unwrap();
    Arc::new(Allocator::new(device.clone(), &info, AllocatorConfig { block_bytes: 16 << 20 }).unwrap())
}

/// Test-only: copies subresource `sub` of `texture` into a READBACK buffer
/// with `f`'s footprint and returns the buffer.
pub(super) fn read_subresource(up: &Uploader, host: &HostTexture, sub: u32, f: &Footprint) -> ID3D12Resource {
    let device = up.device().clone();
    let readback =
        committed_buffer(&device, D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_STATE_COPY_DEST, f.size(), D3D12_RESOURCE_FLAG_NONE)
            .unwrap();
    let mut placed = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
    placed.Footprint.Format = host.desc().Format;
    placed.Footprint.Width = (host.desc().Width >> sub).max(1) as u32;
    placed.Footprint.Height = (host.desc().Height >> sub).max(1);
    placed.Footprint.Depth = f.depth;
    placed.Footprint.RowPitch = f.row_pitch;
    let texture = host.resource();
    let value = up
        .record(up.lease_for(texture, crate::resource::upload::Region::WHOLE, crate::resource::upload::Class::Visible), |list| {
            let [to_src, back] = layout::read_bracket(texture, host.layout());
            record_texture_barriers(list, &[to_src]).unwrap();
            let to = copy_location(&readback, Some(placed), 0);
            let from = copy_location(texture, None, sub);
            // SAFETY: both resources outlive the recording.
            unsafe { list.raw().CopyTextureRegion(&to, 0, 0, 0, &from, None) };
            record_texture_barriers(list, &[back]).unwrap();
            Ok(None)
        })
        .unwrap();
    wait_fence(up, value);
    readback
}

pub(super) fn mapped_bytes(buffer: &ID3D12Resource, len: usize) -> Vec<u8> {
    let mut ptr: *mut core::ffi::c_void = std::ptr::null_mut();
    let all = D3D12_RANGE { Begin: 0, End: len };
    // SAFETY: a readback buffer of at least `len` bytes, mapped for the read.
    unsafe {
        buffer.Map(0, Some(&all), Some(&mut ptr)).unwrap();
        let out = std::slice::from_raw_parts(ptr.cast::<u8>(), len).to_vec();
        buffer.Unmap(0, None);
        out
    }
}

#[test]
fn cpu_access_shapes_outside_the_contract_are_refused_by_name() {
    let mut p = plan(UPLOAD);
    assert!(texture_desc(&p).is_ok());
    p.flags.render_target = true;
    assert_eq!(texture_desc(&p), Err(TextureRefusal::Purpose));
    let mut p = plan(Purpose::Readback);
    p.shape.samples = 4;
    assert_eq!(texture_desc(&p), Err(TextureRefusal::Purpose));
    assert_eq!(texture_desc(&plan(Purpose::CpuOnly)), Err(TextureRefusal::Purpose));
}

#[test]
fn a_cpu_written_texture_reaches_the_gpu_through_one_copy_per_write() {
    let device = ring_test_device();
    let up = crate::resource::tests::bound_uploader(&device);
    let allocator = allocator_on(&device);
    let host = create_texture(&allocator, &plan(UPLOAD)).unwrap();
    let CpuSide::Write(write) = host.cpu() else { panic!("an upload texture has a CPU-write side") };
    let f = write.footprints()[1];
    assert_eq!(f.row_pitch % 256, 0, "the D3D12 pitch, handed to the engine's writer");
    let rows = write.lock(1, &up).unwrap();
    let relocked = write.lock(1, &up).unwrap_err();
    assert_eq!(relocked.refusal, CPU_WRITE_RELOCKED);
    assert_eq!((relocked.sub, relocked.waited), (1, 0), "the fault names the subresource; no wait");
    // The writer honours the pitch: 64 floats per row, 36 rows.
    for y in 0..36usize {
        for x in 0..64usize {
            let v = (y * 64 + x) as f32;
            // SAFETY: inside the locked rows (row pitch >= 64 * 4 bytes).
            unsafe { ((rows.ptr + y * rows.row_pitch as usize + x * 4) as *mut f32).write_unaligned(v) };
        }
    }
    let value = write.commit(1, &up, &host).unwrap();
    assert_eq!(write.commit(1, &up, &host).unwrap_err(), CPU_WRITE_NOT_LOCKED);
    assert!(host.has_content());
    // The copy is in the open batch; the next lock hands the same content
    // rows back (the end of the write fills another staging slot).
    let other = write.lock(1, &up).unwrap();
    assert_eq!(other.ptr, rows.ptr, "the content image, not a staging slot");
    assert!(write.lock(0, &up).is_ok(), "another subresource is independent");
    write.commit(0, &up, &host).unwrap();
    write.commit(1, &up, &host).unwrap();
    wait_fence(&up, value);
    let got = mapped_bytes(&read_subresource(&up, &host, 1, &f), f.size() as usize);
    for y in 0..36usize {
        for x in 0..64usize {
            let at = y * f.row_pitch as usize + x * 4;
            let v = f32::from_le_bytes(got[at..at + 4].try_into().unwrap());
            assert_eq!(v, (y * 64 + x) as f32, "texel {x},{y}");
        }
    }
}

#[test]
fn the_next_write_takes_the_next_free_slot_in_rotation() {
    // Slot 1 wrote last; every copy completed: slot 2 is next.
    assert_eq!(choose(&[5, 6, 4], 1, 6), Slot::Free(2));
    // Slot 2 wrote last: rotation wraps to 0.
    assert_eq!(choose(&[5, 6, 7], 2, 7), Slot::Free(0));
    // The next one in rotation is still read: the first free after it.
    assert_eq!(choose(&[3, 9, 8], 1, 8), Slot::Free(2));
    assert_eq!(choose(&[3, 9, 9], 1, 8), Slot::Free(0));
    // Never written slots are free.
    assert_eq!(choose(&[0; SLOTS], SLOTS - 1, 0), Slot::Free(0));
}

#[test]
fn every_slot_read_waits_for_the_oldest_copy() {
    // Nothing completed past 4: the oldest copy (5) is the wait, never a
    // newer one and never a slot still read.
    assert_eq!(choose(&[7, 5, 6], 0, 4), Slot::Wait(5));
    // All in one open batch: its value.
    assert_eq!(choose(&[9, 9, 9], 2, 8), Slot::Wait(9));
}

#[test]
fn every_slot_in_flight_waits_on_the_real_copy_fence() {
    let device = ring_test_device();
    let up = crate::resource::tests::bound_uploader(&device);
    let allocator = allocator_on(&device);
    let host = create_texture(&allocator, &plan(UPLOAD)).unwrap();
    let CpuSide::Write(write) = host.cpu() else { panic!() };
    let mut ptrs = Vec::new();
    // Every slot written in one open batch: no copy submitted yet.
    for _ in 0..SLOTS {
        ptrs.push(write.lock(2, &up).unwrap().ptr);
        write.commit(2, &up, &host).unwrap();
    }
    let open = up.open_value();
    assert_ne!(open, 0, "the copies are recorded, not submitted");
    assert!(!up.reached(open));
    // The lock submits the open batch and waits for the oldest copy: the
    // write proceeds only after the copy that read its rows completed.
    let rows = write.lock(2, &up).unwrap();
    assert!(up.reached(open), "the copy that read the rows completed");
    assert_eq!(up.open_value(), 0, "the open batch was submitted");
    assert!(ptrs.iter().all(|&p| p == rows.ptr), "every lock hands the content image");
    write.commit(2, &up, &host).unwrap();
    let last = up.flush().unwrap();
    wait_fence(&up, last);
}

#[test]
fn a_readback_texture_is_read_only_after_its_copy_completed() {
    let device = ring_test_device();
    let up = crate::resource::tests::bound_uploader(&device);
    let allocator = allocator_on(&device);
    let p = plan(Purpose::Readback);
    let host = create_texture(&allocator, &p).unwrap();
    let CpuSide::Readback(readback) = host.cpu() else { panic!("a readback side") };
    assert_eq!(host.resource().as_raw(), readback.resource().as_raw(), "the buffer is the published resource");
    assert_eq!(upload_texture(&up, &host, &p, &[0; 4], 0, 1).unwrap_err().name(), "texture-purpose-unported");
    assert_eq!(readback.lock(0, &QueueUse::NONE).unwrap_err(), READBACK_NO_PRODUCER);
    // A GPU texture produced on the GPU (here: uploaded), copied into the
    // readback buffer in the host footprint.
    let source = create_texture(&allocator, &plan(Purpose::GpuOnly)).unwrap();
    let bytes: Vec<u8> = (0..(128 * 72 + 64 * 36 + 32 * 18) * 4).map(|i| i as u8).collect();
    upload_texture(&up, &source, &plan(Purpose::GpuOnly), &bytes, 0, 3).unwrap();
    let f = readback.footprints()[0];
    let mut placed = f_raw(&host, &f);
    placed.Offset = f.offset;
    let dst = readback.resource();
    let value = up
        .record(up.lease_for(source.resource(), crate::resource::upload::Region::WHOLE, crate::resource::upload::Class::Visible), |list| {
            let s = source.resource();
            let [to_src, back] = layout::read_bracket(s, source.layout());
            record_texture_barriers(list, &[to_src]).unwrap();
            // SAFETY: both resources outlive the recording.
            unsafe { list.raw().CopyTextureRegion(&copy_location(dst, Some(placed), 0), 0, 0, 0, &copy_location(s, None, 0), None) };
            record_texture_barriers(list, &[back]).unwrap();
            Ok(None)
        })
        .unwrap();
    // The copy decision books the submission that carries it.
    let submission = up.proof_of(value).1;
    readback.mark_produced(QueueUse::direct(submission));
    assert_eq!(readback.lock(0, &QueueUse::direct(submission - 1)).unwrap_err(), READBACK_NOT_READY);
    wait_fence(&up, value);
    let rows = readback.lock(0, &QueueUse::direct(submission)).unwrap();
    assert_eq!((rows.offset, rows.row_pitch), (0, 512), "128 floats: one 512-byte row, no padding");
    // SAFETY: the mapped readback buffer covers subresource 0.
    let got = unsafe { std::slice::from_raw_parts(rows.ptr as *const u8, 128 * 4 * 2) };
    assert_eq!(got, &bytes[..128 * 4 * 2], "the first two rows, byte for byte");
}

fn f_raw(host: &HostTexture, f: &Footprint) -> D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
    let mut placed = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
    placed.Footprint.Format = host.desc().Format;
    placed.Footprint.Width = host.desc().Width as u32;
    placed.Footprint.Height = host.desc().Height;
    placed.Footprint.Depth = f.depth;
    placed.Footprint.RowPitch = f.row_pitch;
    placed
}

#[test]
fn a_readback_side_returns_its_range_on_drop() {
    let device = ring_test_device();
    let allocator = allocator_on(&device);
    let first = create_texture(&allocator, &plan(Purpose::Readback)).unwrap();
    drop(first);
    let upload = create_texture(&allocator, &plan(UPLOAD)).unwrap();
    drop(upload);
    // Everything came back: the pools hold no live range (no panic, no leak).
    let _ = create_texture(&allocator, &plan(Purpose::Readback)).unwrap();
}

/// The engine's linear upload source (arm B class 1, `copy_source`): one
/// GPU-upload buffer is the published resource, the lock hands its rows at
/// once, and a placed-footprint copy out of it into a GPU texture records,
/// closes and lands byte for byte (the live stop was D3D12 error #861 at
/// `Close`: a footprint copy whose source was a texture).
#[test]
fn a_copy_source_is_an_upload_buffer_the_engine_copies_from_by_footprint() {
    use windows::Win32::Graphics::Direct3D12::D3D12_RESOURCE_DIMENSION_BUFFER;
    let device = ring_test_device();
    let up = crate::resource::tests::bound_uploader(&device);
    let allocator = allocator_on(&device);
    let one_mip = |purpose, copy_source| TexturePlan {
        shape: TextureShape { mips: 1, ..plan(purpose).shape },
        flags: TextureFlags { copy_source, ..TextureFlags::default() },
        layout: enginehook_contract::plan::InitialLayout::Common,
        ..plan(purpose)
    };
    let source = create_texture(&allocator, &one_mip(UPLOAD, true)).unwrap();
    let CpuSide::Source(side) = source.cpu() else { panic!("a copy-source side") };
    // SAFETY: a live resource; `GetDesc` reads its description.
    assert_eq!(unsafe { source.resource().GetDesc() }.Dimension, D3D12_RESOURCE_DIMENSION_BUFFER);
    assert_eq!(source.resource().as_raw(), side.resource().as_raw(), "the buffer is the published resource");
    let rows = side.lock(0).unwrap();
    assert_eq!((rows.ptr, rows.offset, rows.row_pitch), (side.mapped(), 0, 512));
    assert!(rows.size <= side.mapped_len());
    assert_eq!(side.lock(1).unwrap_err(), super::cpu::CPU_SUBRESOURCE);
    let bytes: Vec<u8> = (0..rows.size as usize).map(|i| (i * 7) as u8).collect();
    // SAFETY: the mapped upload buffer covers subresource 0.
    unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), rows.ptr as *mut u8, bytes.len()) };
    let target = create_texture(&allocator, &one_mip(Purpose::GpuOnly, false)).unwrap();
    let f = side.footprints()[0];
    let mut placed = f_raw(&source, &f);
    placed.Offset = f.offset;
    let value = up
        .record(up.lease(crate::resource::upload::Class::Visible), |list| {
            let from = copy_location(source.resource(), Some(placed), 0);
            let to = copy_location(target.resource(), None, 0);
            // SAFETY: both resources outlive the recording.
            unsafe { list.raw().CopyTextureRegion(&to, 0, 0, 0, &from, None) };
            Ok(None)
        })
        .unwrap();
    wait_fence(&up, value);
    let readback = read_subresource(&up, &target, 0, &f);
    let got = mapped_bytes(&readback, f.size() as usize);
    assert_eq!(got, bytes[..f.size() as usize], "the rows the engine wrote, byte for byte");
}

#[test]
fn a_copy_source_needs_the_cpu_written_purpose() {
    let device = ring_test_device();
    let allocator = allocator_on(&device);
    let p = TexturePlan { flags: TextureFlags { copy_source: true, ..TextureFlags::default() }, ..plan(Purpose::GpuOnly) };
    assert_eq!(create_texture(&allocator, &p).err().map(|r| r.name()), Some("texture-purpose-unported"));
}

/// A copy source is only its upload buffer: a create-time source for it is
/// refused by name, never recorded as a texture copy into the buffer.
#[test]
fn a_copy_source_takes_no_create_upload() {
    let device = ring_test_device();
    let up = crate::resource::tests::bound_uploader(&device);
    let allocator = allocator_on(&device);
    let p = TexturePlan { flags: TextureFlags { copy_source: true, ..TextureFlags::default() }, ..plan(UPLOAD) };
    let host = create_texture(&allocator, &p).unwrap();
    assert!(matches!(host.cpu(), CpuSide::Source(_)));
    let bytes = vec![0u8; 128 * 72 * 4];
    assert_eq!(upload_texture(&up, &host, &p, &bytes, 0, 1).unwrap_err().name(), "texture-purpose-unported");
}

/// The light grid's cell volume as the engine creates it: R32_UINT 32x32x36,
/// one mip, the UAV bind kept, created in the engine's create state
/// (`UNORDERED_ACCESS`).
pub(crate) fn light_grid_plan() -> TexturePlan {
    use enginehook_contract::plan::InitialLayout;
    let mut p = plan(UPLOAD);
    p.shape = TextureShape { dimension: Dimension::Texture3D, width: 32, height: 32, depth_or_array: 36, mips: 1, samples: 1 };
    p.format = 42;
    p.flags.unordered_access = true;
    p.layout = InitialLayout::UnorderedAccess;
    p
}

/// Two CPU fills of the light-grid volume with nothing between them (the
/// engine's own barrier on it is recorded by `console::list`, translated:
/// `tests_barrier_common`): neither moves a layout nor starts from
/// `UNDEFINED`. Answers the volume's bytes after fill 2.
pub(super) fn light_grid_fills(device: &ID3D12Device) -> (Vec<u8>, Footprint) {
    use windows::Win32::Graphics::Direct3D12::D3D12_BARRIER_LAYOUT_COMMON as COMMON;
    let up = crate::resource::tests::bound_uploader(device);
    let allocator = allocator_on(device);
    let host = create_texture(&allocator, &light_grid_plan()).unwrap();
    let CpuSide::Write(write) = host.cpu() else { panic!("an upload texture has a CPU-write side") };
    let f = write.footprints()[0];
    assert_eq!((f.row_pitch, f.slice_pitch(), f.depth), (256, 8192, 36), "the writer's own strides");
    for frame in 0..2u32 {
        assert_eq!((host.cpu_write_start(), host.layout()), (Ok(Some(COMMON)), COMMON), "fill {frame} moves no layout");
        let rows = write.lock(0, &up).unwrap();
        for z in 0..36usize {
            for y in 0..32usize {
                for x in 0..32usize {
                    let v = frame << 24 | (z * 1024 + y * 32 + x) as u32;
                    let at = rows.ptr + z * rows.slice_pitch as usize + y * rows.row_pitch as usize + x * 4;
                    // SAFETY: inside the locked rows of the whole volume.
                    unsafe { (at as *mut u32).write_unaligned(v) };
                }
            }
        }
        wait_fence(&up, write.commit(0, &up, &host).unwrap());
    }
    let got = mapped_bytes(&read_subresource(&up, &host, 0, &f), f.size() as usize);
    (got, f)
}

/// The bytes [`light_grid_fills`] answers are the second write's.
pub(super) fn assert_second_fill(got: &[u8]) {
    for (z, y, x) in [(0usize, 0usize, 0usize), (17, 9, 31), (35, 31, 31)] {
        let at = z * 8192 + y * 256 + x * 4;
        let v = u32::from_le_bytes(got[at..at + 4].try_into().unwrap());
        assert_eq!(v, 1 << 24 | (z * 1024 + y * 32 + x) as u32, "texel {x},{y},{z} of the second write");
    }
}

#[test]
fn a_cpu_written_uav_volume_is_refilled_in_place() {
    assert_second_fill(&light_grid_fills(&ring_test_device()).0);
}

#[test]
fn only_the_cpu_written_side_keeps_a_uav_bind() {
    let mut p = plan(UPLOAD);
    p.flags.unordered_access = true;
    assert!(texture_desc(&p).is_ok(), "CPU-written: an ordinary DEFAULT texture");
    let mut p = plan(Purpose::Readback);
    p.flags.unordered_access = true;
    assert_eq!(texture_desc(&p), Err(TextureRefusal::Purpose), "a readback buffer is no UAV");
    let mut p = plan(Purpose::Upload { persistent_map: true });
    p.flags.unordered_access = true;
    assert_eq!(texture_desc(&p), Err(TextureRefusal::Purpose), "a persistent plane is no UAV");
}
