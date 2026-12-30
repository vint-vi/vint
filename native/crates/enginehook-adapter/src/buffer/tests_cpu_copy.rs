//! The CPU's copy of a buffer in a GPU chunk, on the software adapter: made at
//! the first read, one for every reader, gone with the buffer.

use enginehook_contract::plan::{BufferFlags, BufferPlan, Dst, LoadLane, Plan, Purpose};
use enginehook_core::resources::{Content, Key, QueueUse};
use enginehook_d3d12::resource::HostResource;
use enginehook_d3d12::resource::loads::Disk;
use enginehook_d3d12::resource::upload::Region;
use windows::Win32::Graphics::Direct3D12::{D3D12_FENCE_FLAG_NONE, ID3D12Fence};

use super::cpu_copy::address;
use super::decode::Entry;
use super::native::{Released, release};
use super::record::off;
use super::tests_native::{Fixture, do_create, drop_engine_reference, field, record, release_record, request};
use super::*;
use crate::device::DeviceOwner;
use crate::streamed_chunks::fill::{Buffers, Piece, Source, piece};
use crate::streamed_chunks;

/// The buffers of a real book.
struct Booked<'a>(&'a DeviceOwner);

impl Buffers for Booked<'_> {
    fn retained(&self, _: Content, _: u64) -> Result<Option<Key>, Refusal> {
        Ok(None)
    }
    fn create(&self, size: u64) -> Result<Key, Refusal> {
        let plan = BufferPlan { size, stride: 0, flags: BufferFlags::default(), purpose: Purpose::GpuOnly };
        self.0.book().create(Plan::Buffer(plan)).map(|(key, _)| key)
    }
    fn release(&self, key: Key) -> Result<(), Refusal> {
        self.0.book().release(key, QueueUse::NONE)
    }
}

/// A GPU chunk of `bytes`: its token and its buffer.
pub(crate) fn chunk_of(owner: &DeviceOwner, bytes: &[u8]) -> (usize, Key) {
    let chunk = streamed_chunks::alloc_gpu(bytes.len()).unwrap();
    let source = Source { archive: 1, offset: 0 };
    let Ok(Some(Piece::Load(key, 0))) = piece(chunk, bytes.len() as u64, source, &Booked(owner)) else { panic!("a new buffer") };
    owner.book().upload(key, bytes, Dst::Buffer { offset: 0 }).unwrap();
    (chunk, key)
}

/// Bytes that differ from place to place.
pub(crate) fn pattern(size: usize) -> Vec<u8> {
    (0..size as u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 11) as u8).collect()
}

fn read(owner: &DeviceOwner, rec: &[u64]) -> Result<usize, Refusal> {
    // SAFETY: a whole record in plain memory.
    unsafe { address(owner, rec.as_ptr().cast()) }
}

#[test]
fn the_cpu_reads_a_buffer_of_a_gpu_chunk_from_one_copy() {
    let _alone = streamed_chunks::tests::book_alone();
    let f = Fixture::new();
    const SIZE: usize = 0x2_0000;
    let bytes = pattern(SIZE);
    let (chunk, key) = chunk_of(&f.owner, &bytes);

    // The software adapter places views at multiples of 64 KiB.
    let mut vertices = record(16, 0x123, 9, 0, 0);
    do_create(&f.owner, &mut vertices, Some(&request(&[], chunk as u64 + 0x1_0000)), Entry::ResourceContent).expect("a view");
    assert_eq!(field(&vertices, off::BACKING), chunk as u64 + 0x1_0000);
    let (one, other) = std::thread::scope(|s| {
        let (owner, vertices) = (&f.owner, &vertices);
        let ask = |rec: &[u64]| read(owner, rec).unwrap();
        let other = s.spawn(move || ask(vertices));
        (ask(vertices), other.join().unwrap())
    });
    assert_eq!(one, other, "one copy for both readers");
    // SAFETY: the copy lives until the buffer's release below.
    let got = unsafe { std::slice::from_raw_parts(one as *const u8, 0x1230) };
    assert!(got == &bytes[0x1_0000..0x1_1230], "the buffer's bytes");
    assert_eq!(f.owner.book().readback().len(), 1);

    // Content in RAM is read where it is.
    let block = vec![7u8; 64];
    let mut small = record(16, 4, 9, 0, 0);
    do_create(&f.owner, &mut small, Some(&request(&[], block.as_ptr() as u64)), Entry::ResourceContent).expect("an upload");
    assert_eq!(read(&f.owner, &small), Ok(block.as_ptr() as usize));

    for rec in [&vertices, &small] {
        let words = release_record(field(rec, off::RESOURCE), 0);
        // SAFETY: a four-word release record.
        assert_eq!(unsafe { release(&f.owner, words.as_ptr()) }, Ok(Released::Booked));
        drop_engine_reference(rec);
    }
    assert!(f.owner.book().readback().is_empty(), "the copy goes with its buffer");
    assert_eq!(read(&f.owner, &vertices), Err(UNKNOWN_KEY), "a released buffer has no content");
    f.owner.book().release(key, QueueUse::NONE).unwrap();
    streamed_chunks::tests::forget_gpu_chunk(chunk, SIZE);
}

/// A load of something else is on its way and a copy is held behind it: the CPU
/// still gets the bytes of a buffer that is there. The disk of the test never
/// lands, so a reader that waited for it would not come back.
#[test]
fn a_reader_does_not_wait_for_the_load_of_another_file() {
    let _alone = streamed_chunks::tests::book_alone();
    let f = Fixture::new();
    const SIZE: usize = 0x2_0000;
    let bytes = pattern(SIZE);
    let (chunk, key) = chunk_of(&f.owner, &bytes);
    let mut rec = record(16, 0x123, 9, 0, 0);
    do_create(&f.owner, &mut rec, Some(&request(&[], chunk as u64 + 0x1_0000)), Entry::ResourceContent).expect("a view");

    let (other, other_key) = chunk_of(&f.owner, &bytes);
    let uploader = f.owner.backend().uploader();
    // SAFETY: a live device.
    let disk: ID3D12Fence = unsafe { f.owner.backend().device().CreateFence(0, D3D12_FENCE_FLAG_NONE) }.unwrap();
    uploader.timeline().bind_disks(LoadLane::ALL.map(|_| Disk::of_test(disk.clone()))).unwrap();
    f.owner
        .book()
        .with(other_key, |host, _| {
            let HostResource::Buffer(buffer) = host else { panic!("a buffer") };
            uploader.timeline().loading(LoadLane::Buffers, 1, buffer.resource(), Region::WHOLE);
        })
        .unwrap();
    f.owner.book().upload(other_key, &bytes[..64], Dst::Buffer { offset: 0 }).unwrap();

    let copy = read(&f.owner, &rec).unwrap();
    // SAFETY: the copy lives until the buffer's release below.
    let got = unsafe { std::slice::from_raw_parts(copy as *const u8, 0x1230) };
    assert!(got == &bytes[0x1_0000..0x1_1230], "the buffer's bytes");
    // SAFETY: a whole record in plain memory.
    unsafe { f.owner.first_words().take(&f.owner, rec.as_mut_ptr().cast()) }.unwrap();
    let word = u32::from_le_bytes(bytes[0x1_0000..0x1_0004].try_into().unwrap());
    // SAFETY: the content pointer of a live record.
    assert_eq!(unsafe { f.owner.first_words().read(&f.owner, field(&rec, off::BACKING) as usize) }, Ok(Some(word)));

    // SAFETY: a live fence.
    unsafe { disk.Signal(1) }.unwrap();
    let words = release_record(field(&rec, off::RESOURCE), 0);
    // SAFETY: a four-word release record.
    unsafe { release(&f.owner, words.as_ptr()) }.unwrap();
    drop_engine_reference(&rec);
    for (chunk, key) in [(chunk, key), (other, other_key)] {
        f.owner.book().release(key, QueueUse::NONE).unwrap();
        streamed_chunks::tests::forget_gpu_chunk(chunk, SIZE);
    }
}
