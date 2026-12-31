//! The request layout (no device) and one real load: a GDeflate file read by
//! DirectStorage into a DEFAULT buffer, decompressed on the GPU, joined into
//! the copy clock and read back through the upload queue.

use enginehook_contract::plan::{Dst, Load, StoredCodec};

use std::ffi::c_void;
use std::sync::atomic::Ordering;

use super::ffi::IDStorageFile;
use super::lane::request;
use super::*;
use windows::Win32::Graphics::Direct3D12::ID3D12Device;

/// DirectStorage's default staging size; the factory is process-wide, so
/// parallel tests must agree on it.
pub(super) const STAGING: u32 = 32 << 20;

/// The DirectStorage factory is process-wide (its staging size cannot change
/// while another test's requests are in flight): the device tests run one
/// at a time.
static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub(super) fn serial() -> std::sync::MutexGuard<'static, ()> {
    SERIAL.lock().unwrap_or_else(|p| p.into_inner())
}

/// The vendored DirectStorage 1.4 runtime (the GDeflate codec's own tests use
/// it), found by the build script (`enginehook-cache/build_workspace.rs`).
pub(super) const DLL_DIR: &str = env!("DSTORAGE_TEST_DIR");

fn load(dst: Dst, raw_len: u32) -> Load {
    Load { file: 0, offset: 64, stored_len: 100, raw_len, codec: StoredCodec::GDeflate, dst }
}

#[test]
fn a_buffer_request_names_gdeflate_the_file_range_and_the_buffer_range() {
    let device = crate::resource::tests::ring_test_device();
    let buffer = crate::resource::buffer::committed_buffer(
        &device,
        windows::Win32::Graphics::Direct3D12::D3D12_HEAP_TYPE_DEFAULT,
        windows::Win32::Graphics::Direct3D12::D3D12_RESOURCE_STATE_COMMON,
        4096,
        windows::Win32::Graphics::Direct3D12::D3D12_RESOURCE_FLAG_NONE,
    )
    .unwrap();
    // SAFETY: a dangling interface pointer is never called; only its address is read.
    let file: IDStorageFile = unsafe { IDStorageFile::from_raw(0x1000 as *mut c_void) };
    let r = request(&load(Dst::Buffer { offset: 256 }, 512), &file, Target::of(&buffer, Dst::Buffer { offset: 256 }));
    let t = request(&load(Dst::Texture { first: 3, count: 2, top: 0 }, 512), &file, Target::of(&buffer, Dst::Texture { first: 3, count: 2, top: 0 }));
    // Never released: it is no object.
    std::mem::forget(file);
    assert_eq!(r.options, [ffi::FORMAT_GDEFLATE, ffi::DESTINATION_BUFFER << 1]);
    assert_eq!(r.source, [0x1000, 64, 100]);
    assert_eq!(r.destination[..3], [buffer.as_raw() as u64, 256, 512]);
    assert_eq!(r.uncompressed_size, 512);
    assert_eq!(t.options[1], ffi::DESTINATION_SUBRESOURCES_RANGE << 1);
    assert_eq!(t.destination[1], 3 | (2 << 32), "FirstSubresource, NumSubresources");
}

#[test]
fn size_and_file_refusals_happen_before_any_request() {
    let _serial = serial();
    let device = crate::resource::tests::ring_test_device();
    // The staging size is the process-wide factory's: every test sets the same.
    let storage = GpuStorage::open(Path::new(DLL_DIR), &device, STAGING, 128).unwrap();
    let buffer = crate::resource::buffer::committed_buffer(
        &device,
        windows::Win32::Graphics::Direct3D12::D3D12_HEAP_TYPE_DEFAULT,
        windows::Win32::Graphics::Direct3D12::D3D12_RESOURCE_STATE_COMMON,
        4096,
        windows::Win32::Graphics::Direct3D12::D3D12_RESOURCE_FLAG_NONE,
    )
    .unwrap();
    let unpacks = support::gdeflate(&storage.lanes[0].lane.lock().queue);
    assert_ne!(support::unpacker(unpacks), "nothing", "{unpacks:#x}");
    let target = Target::of(&buffer, Dst::Buffer { offset: 0 });
    assert_eq!(storage.load(&load(Dst::Buffer { offset: 0 }, 0), target), Err(LOAD_SIZE));
    assert_eq!(storage.load(&load(Dst::Buffer { offset: 0 }, STAGING + 1), target), Err(LOAD_SIZE), "over the staging size");
    assert_eq!(storage.load(&load(Dst::Buffer { offset: 0 }, 512), target), Err(UNKNOWN_FILE));
    assert_eq!(storage.completed(LoadLane::Buffers), Ok(0), "nothing was signalled");
    assert_eq!(GpuStorage::open(Path::new(DLL_DIR), &device, STAGING, 128).err(), Some(CONFIGURE_FAILED), "one factory per process");
    assert!(GpuStorage::open(Path::new("C:/nonexistent-dstorage-dir"), &device, STAGING, 128).is_err());
    assert_eq!(GpuStorage::open(Path::new(DLL_DIR), &device, STAGING, 16).err(), Some(CREATE_FAILED), "capacity under the minimum");
}

#[test]
fn a_gdeflate_file_lands_in_a_default_buffer_behind_the_copy_clock() {
    let _serial = serial();
    use enginehook_cache::{Codec, GDeflate, Level};
    use windows::Win32::Graphics::Direct3D12::{
        D3D12_HEAP_TYPE_DEFAULT, D3D12_HEAP_TYPE_READBACK, D3D12_RANGE, D3D12_RESOURCE_FLAG_NONE,
        D3D12_RESOURCE_STATE_COMMON, D3D12_RESOURCE_STATE_COPY_DEST,
    };
    const RAW: usize = 3 << 20;
    let raw: Vec<u8> = (0..RAW).map(|i| ((i * 7) ^ (i >> 9)) as u8).collect();
    let codec = GDeflate::load(Path::new(DLL_DIR), 0, Level::Default).unwrap();
    let mut stored = Vec::new();
    codec.compress(&raw, &mut stored).unwrap();
    // The stored bytes sit at a non-zero offset, as an entry in a pack does.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("pack.bin");
    let mut file_bytes = vec![0xEEu8; 4096];
    file_bytes.extend_from_slice(&stored);
    std::fs::write(&path, &file_bytes).unwrap();
    // A pack the cache still holds for writing cannot be opened by
    // DirectStorage (its open shares reads only); a sealed pack, which the
    // cache holds read-only, can.
    let reader = std::fs::OpenOptions::new().read(true).open(&path).unwrap();

    let device = crate::resource::tests::ring_test_device();
    let storage = GpuStorage::open(Path::new(DLL_DIR), &device, STAGING, 128).unwrap();
    {
        let writer = std::fs::OpenOptions::new().read(true).write(true).open(&path).unwrap();
        assert_eq!(storage.open_file(&path), Err(OPEN_FAILED), "a pack open for writing is refused by name");
        drop(writer);
    }
    let file = storage.open_file(&path).unwrap();
    let up = crate::resource::tests::bound_uploader(&device);
    let buffer = crate::resource::buffer::committed_buffer(&device, D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_STATE_COMMON, RAW as u64, D3D12_RESOURCE_FLAG_NONE).unwrap();
    let readback = crate::resource::buffer::committed_buffer(&device, D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_STATE_COPY_DEST, RAW as u64, D3D12_RESOURCE_FLAG_NONE).unwrap();
    let request = Load {
        file,
        offset: 4096,
        stored_len: stored.len() as u32,
        raw_len: RAW as u32,
        codec: StoredCodec::GDeflate,
        dst: Dst::Buffer { offset: 0 },
    };
    let value = storage.load(&request, Target::of(&buffer, request.dst)).unwrap();
    assert_eq!(value, 1);
    up.timeline().bind_disks(storage.disks()).unwrap();
    up.timeline().loading(LoadLane::Buffers, value, &buffer, crate::resource::upload::Region::bytes(0, RAW as u64));
    // The read back meets the load: it stays on the CPU until the load is
    // proven, so it runs only once DirectStorage's fence passed.
    let (src, dst) = (buffer.clone(), readback.clone());
    let done = up
        .record(up.lease_for(&buffer, crate::resource::upload::Region::WHOLE, crate::resource::upload::Class::Visible), |list| {
            // SAFETY: both buffers outlive the recording.
            unsafe { list.raw().CopyBufferRegion(&dst, 0, &src, 0, RAW as u64) };
            Ok(None)
        })
        .unwrap();
    up.wait_copy(done, 5_000).unwrap();
    assert!(storage.completed(LoadLane::Buffers).unwrap() >= value, "the copy ran after the load's fence");
    assert!(storage.proven(LoadLane::Buffers) >= value, "the request's status is a success");
    let mut mapped: *mut c_void = std::ptr::null_mut();
    // SAFETY: a readback buffer of RAW bytes, mapped for the read below.
    unsafe {
        readback.Map(0, Some(&D3D12_RANGE { Begin: 0, End: RAW }), Some(&mut mapped)).unwrap();
        let got = std::slice::from_raw_parts(mapped.cast::<u8>(), RAW);
        assert!(got == raw.as_slice(), "the GPU-decompressed bytes equal the source");
        readback.Unmap(0, None);
    }
    drop(reader);
}

#[test]
fn a_gdeflate_footprint_image_lands_in_a_texture_mip_range() {
    footprint(None);
}

// VINT, 2026-12-31. The same readback on both independent Direct memory
// queues, behind a failed first try. No device other than WARP.
#[test]
fn direct_texture_retries_retained_recipes_in_both_lanes() {
    footprint(Some(false));
    footprint(Some(true));
}

fn footprint(direct: Option<bool>) {
    let _serial = serial();
    use enginehook_cache::{Codec, GDeflate, Level};
    use windows::Win32::Graphics::Direct3D12::*;
    use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_SAMPLE_DESC};
    let device = crate::resource::tests::ring_test_device();
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: 256,
        Height: 128,
        DepthOrArraySize: 1,
        MipLevels: 4,
        Format: DXGI_FORMAT_R8G8B8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
        ..Default::default()
    };
    let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
    let mut texture: Option<ID3D12Resource> = None;
    // SAFETY: valid descriptors and out slot.
    unsafe { device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COMMON, None, &mut texture) }.unwrap();
    let texture = texture.unwrap();
    // Mips 1..=2: the image is GetCopyableFootprints(desc, 1, 2, 0).
    let (first, count) = (1u32, 2u32);
    let mut footprints = [D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default(); 2];
    let mut total = 0u64;
    // SAFETY: two-entry output arrays.
    unsafe { device.GetCopyableFootprints(&desc, first, count, 0, Some(footprints.as_mut_ptr()), None, None, Some(&mut total)) };
    let image: Vec<u8> = (0..total as usize).map(|i| (i * 13 + (i >> 8)) as u8).collect();
    let dir = tempfile::tempdir().unwrap();
    let storage = GpuStorage::open_mode(Path::new(DLL_DIR), &device, STAGING, 128, direct.is_some()).unwrap();
    let up = crate::resource::tests::bound_uploader(&device);
    let dst = Dst::Texture { first, count, top: 0 };
    let raw_len = total as u32;
    let attempts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let (load, value) = if let Some(bc) = direct {
        let bytes = image.clone();
        let calls = Arc::clone(&attempts);
        let guard = storage.direct_texture(raw_len, dst, bc, true, move |out| {
            if calls.fetch_add(1, Ordering::SeqCst) == 0 {
                return Err(memory::INVALID);
            }
            out.copy_from_slice(&bytes);
            Ok(())
        }).unwrap();
        let load = *guard.load();
        assert_eq!(load.lane(), if bc { LoadLane::TextureBc } else { LoadLane::Textures });
        let target = Target::of(&texture, dst);
        let forged = Load { raw_len: raw_len - 1, ..load };
        assert_eq!(storage.load(&forged, target), Err(memory::INVALID));
        let value = storage.load(&load, target).unwrap();
        drop(guard);
        (load, value)
    } else {
        let codec = GDeflate::load(Path::new(DLL_DIR), 0, Level::Default).unwrap();
        let mut stored = Vec::new();
        codec.compress(&image, &mut stored).unwrap();
        let path = dir.path().join("mips.bin");
        std::fs::write(&path, &stored).unwrap();
        let file = storage.open_file(&path).unwrap();
        let load = Load { file, offset: 0, stored_len: stored.len() as u32, raw_len, codec: StoredCodec::GDeflate, dst };
        let value = storage.load(&load, Target::of(&texture, dst)).unwrap();
        (load, value)
    };
    up.timeline().bind_disks(storage.disks()).unwrap();
    up.timeline().loading(load.lane(), value, &texture, crate::resource::upload::Region::mips(first, count, 1));
    let readback = crate::resource::buffer::committed_buffer(&device, D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_STATE_COPY_DEST, total, D3D12_RESOURCE_FLAG_NONE).unwrap();
    let (src, dst) = (texture.clone(), readback.clone());
    let done = up
        .record(up.lease_for(&texture, crate::resource::upload::Region::WHOLE, crate::resource::upload::Class::Visible), |list| {
            for (i, f) in footprints.iter().enumerate() {
                let from = D3D12_TEXTURE_COPY_LOCATION {
                    pResource: std::mem::ManuallyDrop::new(Some(src.clone())),
                    Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: first + i as u32 },
                };
                let to = D3D12_TEXTURE_COPY_LOCATION {
                    pResource: std::mem::ManuallyDrop::new(Some(dst.clone())),
                    Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: *f },
                };
                // SAFETY: both resources outlive the recording; the footprint
                // is the destination's own (COMMON promotes to COPY_SOURCE).
                unsafe { list.raw().CopyTextureRegion(&to, 0, 0, 0, &from, None) };
                drop(std::mem::ManuallyDrop::into_inner(from.pResource));
                drop(std::mem::ManuallyDrop::into_inner(to.pResource));
            }
            Ok(None)
        })
        .unwrap();
    // Held behind the load: the raw fence says nothing of `done`.
    up.wait_copy(done, 20_000).unwrap();
    assert!(storage.proven(load.lane()) >= value, "the request's status is a success");
    if direct.is_some() {
        assert_eq!(attempts.load(Ordering::SeqCst), 2);
        assert_eq!(storage.load(&load, Target::of(&texture, load.dst)), Err(memory::INVALID), "recipe released at proof");
        for other in LoadLane::ALL.into_iter().filter(|l| *l != load.lane()) {
            assert_eq!(storage.proven(other), 0);
        }
    }
    let mut mapped: *mut c_void = std::ptr::null_mut();
    // SAFETY: a readback buffer of `total` bytes.
    unsafe {
        readback.Map(0, Some(&D3D12_RANGE { Begin: 0, End: total as usize }), Some(&mut mapped)).unwrap();
        let got = std::slice::from_raw_parts(mapped.cast::<u8>(), total as usize);
        for (i, f) in footprints.iter().enumerate() {
            let rows = f.Footprint.Height as usize;
            let row = f.Footprint.Width as usize * 4;
            for r in 0..rows {
                let at = f.Offset as usize + r * f.Footprint.RowPitch as usize;
                assert!(got[at..at + row] == image[at..at + row], "mip {} row {r}", first + i as u32);
            }
        }
        readback.Unmap(0, None);
    }
}

/// A GDeflate pack of `n` entries of `raw` bytes each, at 4 KiB-aligned
/// offsets; answers the path and each entry's (offset, stored length).
pub(super) fn pack(dir: &Path, n: usize, raw: usize) -> (std::path::PathBuf, Vec<(u64, u32)>) {
    use enginehook_cache::{Codec, GDeflate, Level};
    let codec = GDeflate::load(Path::new(DLL_DIR), 0, Level::Default).unwrap();
    let mut bytes = Vec::new();
    let mut entries = Vec::new();
    for e in 0..n {
        let image: Vec<u8> = (0..raw).map(|i| (i * 31 + e * 7) as u8).collect();
        let mut stored = Vec::new();
        codec.compress(&image, &mut stored).unwrap();
        bytes.resize(bytes.len().next_multiple_of(4096), 0);
        entries.push((bytes.len() as u64, stored.len() as u32));
        bytes.extend_from_slice(&stored);
    }
    let path = dir.join("batch.bin");
    std::fs::write(&path, &bytes).unwrap();
    (path, entries)
}

pub(super) fn default_buffer(device: &ID3D12Device, size: u64) -> ID3D12Resource {
    use windows::Win32::Graphics::Direct3D12::{D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_COMMON};
    crate::resource::buffer::committed_buffer(device, D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_STATE_COMMON, size, D3D12_RESOURCE_FLAG_NONE).unwrap()
}

#[test]
fn a_caller_batch_of_loads_is_closed_and_submitted_once_when_its_proof_is_read() {
    let _serial = serial();
    const RAW: usize = 64 << 10;
    let dir = tempfile::tempdir().unwrap();
    let (path, entries) = pack(dir.path(), 3, RAW);
    let device = crate::resource::tests::ring_test_device();
    let storage = GpuStorage::open(Path::new(DLL_DIR), &device, STAGING, 128).unwrap();
    let file = storage.open_file(&path).unwrap();
    let buffer = default_buffer(&device, (RAW * 3) as u64);
    let mut last = 0;
    for (i, &(offset, stored_len)) in entries.iter().enumerate() {
        let dst = Dst::Buffer { offset: (i * RAW) as u64 };
        let load = Load { file, offset, stored_len, raw_len: RAW as u32, codec: StoredCodec::GDeflate, dst };
        last = storage.load(&load, Target::of(&buffer, dst)).unwrap();
    }
    assert_eq!(last, 1, "one batch: the three loads share its value");
    assert_eq!(storage.lane(LoadLane::Buffers).unsubmitted.load(Ordering::Acquire), 3, "enqueued, not submitted");
    assert!(storage.lane(LoadLane::Buffers).open_batch.load(Ordering::Acquire), "the batch is not closed yet");
    // Not submitted and under half the capacity: DirectStorage holds them.
    std::thread::sleep(std::time::Duration::from_millis(50));
    assert_eq!(storage.completed(LoadLane::Buffers), Ok(0), "nothing ran before the submit");
    // Reading the proof submits the whole batch once.
    storage.proven(LoadLane::Buffers);
    assert_eq!(storage.lane(LoadLane::Buffers).unsubmitted.load(Ordering::Acquire), 0);
    assert!(!storage.lane(LoadLane::Buffers).open_batch.load(Ordering::Acquire), "reading the proof closed the batch");
    storage.wait(LoadLane::Buffers, last).unwrap();
    assert_eq!(storage.proven(LoadLane::Buffers), last, "every request's status is a success");
}

/// A texture's proof does not wait for a buffer load ahead of it: the queues
/// count and signal on their own.
#[test]
fn a_load_is_proven_while_the_other_lane_has_not_submitted() {
    let _serial = serial();
    const RAW: usize = 64 << 10;
    let dir = tempfile::tempdir().unwrap();
    let (path, entries) = pack(dir.path(), 2, RAW);
    let device = crate::resource::tests::ring_test_device();
    let storage = GpuStorage::open(Path::new(DLL_DIR), &device, STAGING, 128).unwrap();
    let file = storage.open_file(&path).unwrap();
    let buffer = default_buffer(&device, (RAW * 2) as u64);
    let texture = texture_128(&device);
    let entry = |i: usize, dst| Load { file, offset: entries[i].0, stored_len: entries[i].1, raw_len: RAW as u32, codec: StoredCodec::GDeflate, dst };
    let first = entry(0, Dst::Buffer { offset: 0 });
    let second = entry(1, Dst::Texture { first: 0, count: 1, top: 0 });
    assert_eq!(storage.load(&first, Target::of(&buffer, first.dst)), Ok(1));
    assert_eq!(storage.load(&second, Target::of(&texture, second.dst)), Ok(1), "each lane counts its own batches");
    storage.wait(LoadLane::Textures, 1).unwrap();
    assert_eq!(storage.proven(LoadLane::Textures), 1);
    assert_eq!(storage.completed(LoadLane::Buffers), Ok(0), "the buffer load ahead of it was not even submitted");
    storage.flush();
    storage.wait(LoadLane::Buffers, 1).unwrap();
    assert_eq!(storage.proven(LoadLane::Buffers), 1);
}

/// The proof of a load and of a copy, each read from its own producer: a
/// texture load is reached with no upload submitted and a buffer load still
/// waiting; a copy that meets the buffer load is held, and leaves with whoever
/// asks for it.
#[test]
fn a_proof_is_reached_by_its_own_producers_alone() {
    use enginehook_contract::proof::Proof;

    use crate::resource::proven::ProofReader;
    let _serial = serial();
    const RAW: usize = 64 << 10;
    let dir = tempfile::tempdir().unwrap();
    let (path, entries) = pack(dir.path(), 2, RAW);
    let device = crate::resource::tests::ring_test_device();
    let storage = GpuStorage::open(Path::new(DLL_DIR), &device, STAGING, 128).unwrap();
    let up = crate::resource::tests::bound_uploader(&device);
    let file = storage.open_file(&path).unwrap();
    let buffer = default_buffer(&device, (RAW * 2) as u64);
    let texture = texture_128(&device);
    let entry = |i: usize, dst| Load { file, offset: entries[i].0, stored_len: entries[i].1, raw_len: RAW as u32, codec: StoredCodec::GDeflate, dst };
    let proofs = ProofReader { uploader: &up, storage: Some(&storage) };
    let load = |load: Load, resource| {
        let value = storage.load(&load, Target::of(resource, load.dst)).unwrap();
        let lane = LoadLane::of(load.dst);
        up.timeline().loading(lane, value, resource, crate::resource::upload::Region::WHOLE);
        Proof::load(lane, value)
    };
    up.timeline().bind_disks(storage.disks()).unwrap();
    let behind = load(entry(0, Dst::Buffer { offset: 0 }), &buffer);
    let proof = load(entry(1, Dst::Texture { first: 0, count: 1, top: 0 }), &texture);
    assert_eq!(proofs.reached(&Proof::NONE), Ok(true));
    let signalled = up.signalled();
    let polled = |proof: &Proof| {
        let start = std::time::Instant::now();
        while !proofs.reached(proof).unwrap() {
            assert!(start.elapsed().as_secs() < 5, "whoever asks sends what is open");
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    };
    polled(&proof);
    assert_eq!(proofs.reached(&proof), Ok(true));
    assert_eq!(up.signalled(), signalled, "a load's proof submits no upload");
    assert_eq!(storage.completed(LoadLane::Buffers), Ok(0), "the other queue was not touched");
    // A copy into the buffer still loading: held, whoever asks.
    let copy = up.record(up.lease_for(&buffer, crate::resource::upload::Region::WHOLE, crate::resource::upload::Class::Visible).on(crate::resource::upload::Engine::Copy), |_| Ok(None)).unwrap();
    let both = proof.and(Proof::copy(copy));
    assert!(proofs.passed_seen().covers(&proof) && !proofs.passed_seen().covers(&both), "a report submits nothing");
    assert_eq!(up.signalled(), signalled);
    proofs.start(&both).unwrap();
    polled(&both);
    assert!(up.signalled() > copy, "sent at a value of its own once the load landed");
    assert!(proofs.passed_seen().covers(&both));
    assert_eq!(proofs.reached(&both.and(behind)), Ok(true));
    // No storage queue: a load's proof is refused by name, a copy's is not.
    let alone = ProofReader { uploader: &up, storage: None };
    assert_eq!(alone.reached(&proof), Err(crate::resource::backend::STORAGE_NOT_INSTALLED));
    assert_eq!(alone.reached(&Proof::copy(copy)), Ok(true));
}

/// 128x128 RGBA8, one mip: 64 KiB of rows at the footprint's own pitch.
pub(super) fn texture_128(device: &ID3D12Device) -> ID3D12Resource {
    use windows::Win32::Graphics::Direct3D12::*;
    use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_SAMPLE_DESC};
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: 128,
        Height: 128,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: DXGI_FORMAT_R8G8B8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        ..Default::default()
    };
    let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
    let mut texture: Option<ID3D12Resource> = None;
    // SAFETY: valid descriptors and out slot.
    unsafe { device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COMMON, None, &mut texture) }.unwrap();
    texture.unwrap()
}

#[test]
fn a_failed_batch_is_a_named_stop_naming_its_load() {
    let _serial = serial();
    const RAW: usize = 64 << 10;
    let dir = tempfile::tempdir().unwrap();
    let (good, entries) = pack(dir.path(), 1, RAW);
    // A range past the end of the file: the read of this request fails
    // (no GPU work; corrupt GDeflate would make the GPU fault instead).
    let bad = dir.path().join("bad.bin");
    std::fs::write(&bad, vec![0x5Au8; 8192]).unwrap();
    let device = crate::resource::tests::ring_test_device();
    let storage = GpuStorage::open(Path::new(DLL_DIR), &device, STAGING, 128).unwrap();
    let good = storage.open_file(&good).unwrap();
    let bad_id = storage.open_file(&bad).unwrap();
    let buffer = default_buffer(&device, (RAW * 2) as u64);
    let first = Load { file: good, offset: entries[0].0, stored_len: entries[0].1, raw_len: RAW as u32, codec: StoredCodec::GDeflate, dst: Dst::Buffer { offset: 0 } };
    let second = Load { file: bad_id, offset: 1 << 20, stored_len: 4096, raw_len: RAW as u32, codec: StoredCodec::GDeflate, dst: Dst::Buffer { offset: RAW as u64 } };
    let ok = storage.load(&first, Target::of(&buffer, first.dst)).unwrap();
    // Its own batch: a batch's status names the batch, not one load.
    storage.flush();
    let failing = storage.load(&second, Target::of(&buffer, second.dst)).unwrap();
    storage.flush();
    // The fence still passes a failed request: only its status tells.
    crate::storage::lane::wait_passed(storage.fence(LoadLane::Buffers), failing).unwrap();
    assert_eq!(storage.proven(LoadLane::Buffers), ok, "failed once: not proven, no stop, a second try on its way");
    assert_eq!(storage.lane(LoadLane::Buffers).lock().again, Some(failing));
    let stop = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| storage.wait(LoadLane::Buffers, failing))).expect_err("failed twice: a stop");
    let line = stop.downcast_ref::<String>().cloned().unwrap_or_default();
    assert!(line.contains("storage-request-failed"), "{line}");
    assert!(line.contains("bad.bin"), "the failing file, not another load's: {line}");
    assert!(line.contains(&format!("value={failing} ")), "the failing request's value: {line}");
    assert!(line.contains("failures=1 failed_offset=0x100000 failed_stored_len=4096 "), "as DirectStorage recorded it: {line}");
    assert_eq!(storage.lane(LoadLane::Buffers).proven.load(Ordering::Acquire), ok, "proven up to the request before the failure, never past it");
}

/// The status covers a batch; the queue's error record names the one request
/// in it that failed.
#[test]
fn a_failed_batch_names_the_request_in_the_middle_that_failed() {
    let _serial = serial();
    const RAW: usize = 64 << 10;
    let dir = tempfile::tempdir().unwrap();
    let (path, entries) = pack(dir.path(), 2, RAW);
    let device = crate::resource::tests::ring_test_device();
    let storage = GpuStorage::open(Path::new(DLL_DIR), &device, STAGING, 128).unwrap();
    assert!(lane::error_record(&storage.lane(LoadLane::Buffers).lock().queue).is_none(), "nothing failed yet");
    let file = storage.open_file(&path).unwrap();
    let buffer = default_buffer(&device, (RAW * 3) as u64);
    // The middle one reads past the end of the file.
    let mut last = 0;
    for (i, (offset, stored_len)) in [entries[0], (1 << 20, 4096), entries[1]].into_iter().enumerate() {
        let dst = Dst::Buffer { offset: (i * RAW) as u64 };
        let load = Load { file, offset, stored_len, raw_len: RAW as u32, codec: StoredCodec::GDeflate, dst };
        last = storage.load(&load, Target::of(&buffer, dst)).unwrap();
    }
    storage.flush();
    let stop = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| storage.wait(LoadLane::Buffers, last))).expect_err("failed twice: a stop");
    let line = stop.downcast_ref::<String>().cloned().unwrap_or_default();
    assert!(line.contains("batch_loads=3 "), "{line}");
    let at = format!("failed_offset=0x100000 failed_stored_len=4096 failed_resource={:#x} failed_first_or_offset={RAW:#x}", buffer.as_raw() as u64);
    assert!(line.contains(&at), "{at}: {line}");
}
