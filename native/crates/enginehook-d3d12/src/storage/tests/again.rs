//! VINT, 2026-12-30. Check retries from archives as well as converted packs.
//! A batch that fails once: its second try, and that nothing at or behind it
//! counts before that succeeded. A failed read is made with a range past the
//! end of a short file; it heals when the file id names a whole one.

use enginehook_contract::plan::{Dst, Load, StoredCodec};
use windows::Win32::Graphics::Direct3D12::*;

use super::tests::{DLL_DIR, STAGING, default_buffer, pack, serial};
use super::*;

const RAW: usize = 64 << 10;

/// The bytes of a default buffer, copied out by the uploader.
fn bytes(device: &ID3D12Device, buffer: &ID3D12Resource, size: usize) -> Vec<u8> {
    let readback = crate::resource::buffer::committed_buffer(device, D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_STATE_COPY_DEST, size as u64, D3D12_RESOURCE_FLAG_NONE).unwrap();
    let up = crate::resource::tests::bound_uploader(device);
    let (src, dst) = (buffer.clone(), readback.clone());
    let done = up
        .record(up.lease_for(buffer, crate::resource::upload::Region::WHOLE, crate::resource::upload::Class::Visible), |list| {
            // SAFETY: both buffers outlive the recording.
            unsafe { list.raw().CopyBufferRegion(&dst, 0, &src, 0, size as u64) };
            Ok(None)
        })
        .unwrap();
    up.wait_copy(done, 5_000).unwrap();
    let mut mapped: *mut c_void = std::ptr::null_mut();
    // SAFETY: a readback buffer of `size` bytes, its copy done.
    unsafe {
        readback.Map(0, Some(&D3D12_RANGE { Begin: 0, End: size }), Some(&mut mapped)).unwrap();
        let out = std::slice::from_raw_parts(mapped.cast::<u8>(), size).to_vec();
        readback.Unmap(0, None);
        out
    }
}

/// The image of entry `e` of [`pack`].
fn image(e: usize) -> Vec<u8> {
    (0..RAW).map(|i| (i * 31 + e * 7) as u8).collect()
}

struct Bench {
    device: ID3D12Device,
    storage: GpuStorage,
    /// The pack, a file too short for any read, and the pack 8 KiB later.
    whole: u32,
    broken: u32,
    shifted: u32,
    entries: Vec<(u64, u32)>,
    buffer: ID3D12Resource,
    _dir: tempfile::TempDir,
}

/// How much later the shifted file holds the pack: past the short file's end.
const SHIFT: u64 = 8192;

impl Bench {
    fn new(entries: usize, places: usize) -> Self {
        Self::on(crate::resource::tests::ring_test_device(), entries, places)
    }

    fn on(device: ID3D12Device, entries: usize, places: usize) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let (path, entries) = pack(dir.path(), entries, RAW);
        let short = dir.path().join("short.bin");
        std::fs::write(&short, vec![0x5Au8; 16]).unwrap();
        let shifted = dir.path().join("shifted.bin");
        let mut moved = vec![0u8; SHIFT as usize];
        moved.extend_from_slice(&std::fs::read(&path).unwrap());
        std::fs::write(&shifted, &moved).unwrap();
        let storage = GpuStorage::open(Path::new(DLL_DIR), &device, STAGING, 128).unwrap();
        let [whole, broken, shifted] = [&path, &short, &shifted].map(|p| storage.open_file(p).unwrap());
        let buffer = default_buffer(&device, (RAW * places) as u64);
        Self { device, storage, whole, broken, shifted, entries, buffer, _dir: dir }
    }

    fn lane(&self) -> &Arc<Lane> {
        self.storage.lane(LoadLane::Buffers)
    }

    fn load(&self, entry: usize, at: usize, broken: bool) -> u64 {
        let (offset, stored_len) = self.entries[entry];
        let (file, offset) = if broken { (self.broken, offset + SHIFT) } else { (self.whole, offset) };
        let load = Load { file, offset, stored_len, raw_len: RAW as u32, codec: StoredCodec::GDeflate, dst: Dst::Buffer { offset: (at * RAW) as u64 } };
        self.storage.load(&load, Target::of(&self.buffer, load.dst)).unwrap()
    }

    /// The disk answers again: the short file's id names a whole one.
    fn heal(&self) {
        let whole = self.lane().file(self.shifted).unwrap();
        self.storage.common.files.lock().unwrap()[self.broken as usize].0 = whole;
    }
}

/// Four batches: a good one, one whose middle load cannot be read, a good one
/// behind it, and one still open when the failure is seen.
#[test]
fn a_batch_that_heals_on_its_second_try_counts_with_the_ones_behind_it() {
    let _serial = serial();
    let bench = Bench::new(4, 6);
    let (storage, lane) = (&bench.storage, bench.lane());
    assert_eq!(bench.load(0, 0, false), 1);
    storage.flush();
    assert_eq!([bench.load(1, 1, false), bench.load(2, 2, true), bench.load(3, 3, false)], [2; 3]);
    storage.flush();
    assert_eq!(bench.load(0, 4, false), 3);
    storage.flush();
    lane::wait_passed(&lane.fence, 3).unwrap();
    assert_eq!(bench.load(1, 5, false), 4, "a batch still open");
    bench.heal();

    assert_eq!(lane.landed(), 1, "neither the failed batch nor the good one behind it");
    assert_eq!(lane.lock().again, Some(2));
    assert!(lane.lock().open.is_none(), "the open batch ended first: its status is its own");
    storage.wait(LoadLane::Buffers, 2).unwrap();
    assert!(storage.proven(LoadLane::Buffers) >= 3, "the batch behind counts with it");
    assert_eq!(lane.lock().again, None);
    storage.wait(LoadLane::Buffers, 4).unwrap();

    let got = bytes(&bench.device, &bench.buffer, RAW * 6);
    for (at, entry) in [0, 1, 2, 3, 0, 1].into_iter().enumerate() {
        assert!(got[at * RAW..(at + 1) * RAW] == image(entry)[..], "the bytes at {at}");
    }
}

/// A Direct zlib stream fails its checksum on the first try. Supply a valid
/// stream on retry. The logical offset omits the lead in the physical target.
#[test]
fn direct_zlib_retries_at_the_physical_lead_and_shares_with_plain() {
    let _serial = serial();
    let device = crate::resource::tests::ring_test_device();
    let dir = tempfile::tempdir().unwrap();
    let raw = image(3);
    let mut compressed = vec![0; zlib_rs::compress_bound(RAW)];
    let (compressed, result) = zlib_rs::compress_slice(&mut compressed, &raw, zlib_rs::DeflateConfig::default());
    assert_eq!(result, zlib_rs::ReturnCode::Ok);
    let good = dir.path().join("good.rpf");
    let bad = dir.path().join("bad.rpf");
    let mut archive = image(2);
    archive.extend_from_slice(compressed);
    std::fs::write(&good, &archive).unwrap();
    *archive.last_mut().unwrap() ^= 1;
    std::fs::write(&bad, archive).unwrap();

    let storage = GpuStorage::open_mode(Path::new(DLL_DIR), &device, STAGING, 128, true).unwrap();
    let [whole, broken] = [&good, &bad].map(|p| storage.open_file(p).unwrap());
    let buffer = default_buffer(&device, (2 * RAW) as u64);
    let lead = Dst::Buffer { offset: RAW as u64 };
    let zero = Dst::Buffer { offset: 0 };
    let compressed = Load { file: broken, offset: RAW as u64, stored_len: compressed.len() as u32, raw_len: RAW as u32, codec: StoredCodec::Zlib, dst: zero };
    let plain = Load { file: whole, offset: 0, codec: StoredCodec::Plain, stored_len: RAW as u32, ..compressed };
    assert_eq!(storage.load(&Load { stored_len: 1, ..plain }, Target::of(&buffer, zero)), Err(LOAD_SIZE));
    assert_eq!(storage.load(&Load { codec: StoredCodec::GDeflate, ..plain }, Target::of(&buffer, zero)), Err(direct::FORMAT));
    assert_eq!(storage.load(&plain, Target::of(&buffer, zero)), Ok(1));
    assert_eq!(storage.load(&compressed, Target::of(&buffer, lead)), Ok(1));
    storage.flush();
    let lane = storage.lane(LoadLane::Buffers);
    lane::wait_passed(&lane.fence, 1).unwrap();
    // SAFETY: slot zero belongs to the completed first batch.
    assert!(unsafe { lane.status.GetHResult(0) }.is_err(), "a damaged stream failed the batch");
    let whole = lane.file(whole).unwrap();
    storage.common.files.lock().unwrap()[broken as usize].0 = whole;
    storage.wait(LoadLane::Buffers, 1).unwrap();
    let got = bytes(&device, &buffer, 2 * RAW);
    assert_eq!(&got[..RAW], image(2));
    assert_eq!(&got[RAW..], raw);
}

/// Fill the file queue and drop the owner with a final open batch. The
/// runtime must finish the loans before the queue or its modules close.
#[test]
fn direct_zlib_shutdown_drains_saturated_queue() {
    let _serial = serial();
    const N: usize = 257;
    let device = crate::resource::tests::ring_test_device();
    let dir = tempfile::tempdir().unwrap();
    let raw = image(5);
    let mut compressed = vec![0; zlib_rs::compress_bound(RAW)];
    let (compressed, result) = zlib_rs::compress_slice(&mut compressed, &raw, zlib_rs::DeflateConfig::default());
    assert_eq!(result, zlib_rs::ReturnCode::Ok);
    let path = dir.path().join("many.rpf");
    std::fs::write(&path, &*compressed).unwrap();
    let buffer = default_buffer(&device, (RAW * N) as u64);
    let storage = GpuStorage::open_mode(Path::new(DLL_DIR), &device, STAGING, 128, true).unwrap();
    let file = storage.open_file(&path).unwrap();
    for n in 0..N {
        let dst = Dst::Buffer { offset: (n * RAW) as u64 };
        let load = Load { file, offset: 0, stored_len: compressed.len() as u32, raw_len: RAW as u32, codec: StoredCodec::Zlib, dst };
        storage.load(&load, Target::of(&buffer, dst)).unwrap();
    }
    drop(storage);
    let got = bytes(&device, &buffer, RAW * N);
    assert!(got.chunks_exact(RAW).all(|chunk| chunk == raw));
}

/// Two batches in a row fail once each: each has a second try, one after the
/// other on the one entry and fence, and a wait goes through both.
#[test]
fn two_failed_batches_take_turns() {
    let _serial = serial();
    let bench = Bench::new(2, 2);
    let (storage, lane) = (&bench.storage, bench.lane());
    for at in 0..2 {
        assert_eq!(bench.load(at, at, true), at as u64 + 1);
        storage.flush();
    }
    lane::wait_passed(&lane.fence, 2).unwrap();
    bench.heal();
    storage.wait(LoadLane::Buffers, 2).unwrap();
    assert_eq!((storage.proven(LoadLane::Buffers), lane.lock().again), (2, None));
    let got = bytes(&bench.device, &bench.buffer, RAW * 2);
    assert!(got[..RAW] == image(0)[..] && got[RAW..] == image(1)[..]);
}

/// The device goes between the read of the fence and the read of the status:
/// neither a second try nor the stop of a failed read, and a wait names the
/// device.
#[test]
fn a_lost_device_is_no_failed_read() {
    use windows::Win32::Graphics::Direct3D12::ID3D12Device5;
    let _serial = serial();
    for second in [false, true] {
        // A device of the test's own: the shared one stays alive.
        let bench = Bench::on(crate::texture::gpu_detile::tests::create_warp_device(), 1, 1);
        let lane = bench.lane();
        assert_eq!(bench.load(0, 0, true), 1);
        lane.flush();
        lane::wait_passed(&lane.fence, 1).unwrap();
        let on = second.then_some(1);
        if second {
            assert_eq!(lane.landed(), 0);
            lane::wait_passed(&lane.again.fence, 1).unwrap();
        }
        // SAFETY: a live device.
        unsafe { bench.device.cast::<ID3D12Device5>().unwrap().RemoveDevice() };
        let mut ordered = lane.lock();
        lane.retire_upto(&mut ordered, 1);
        assert_eq!((ordered.again, ordered.ledger.oldest()), (on, Some(1)), "nothing proven, nothing sent");
        drop(ordered);
        assert_eq!(bench.storage.wait(LoadLane::Buffers, 1), Err(FENCE_FAILED));
    }
}

/// A full status table whose oldest batch failed: the caller that waits for a
/// free entry waits for the second try, it does not stop.
#[test]
fn a_full_table_waits_for_the_second_try() {
    let _serial = serial();
    let bench = Bench::new(1, 128);
    let (storage, lane) = (&bench.storage, bench.lane());
    for at in 0..128 {
        assert_eq!(bench.load(0, at, at == 0), at as u64 + 1);
        storage.flush();
    }
    assert!(lane.lock().ledger.full(), "none is proven behind the failed one");
    lane::wait_passed(&lane.fence, 128).unwrap();
    bench.heal();
    assert_eq!(bench.load(0, 1, false), 129, "a free entry once the second try counted");
    storage.wait(LoadLane::Buffers, 129).unwrap();
}
