//! The native block completion, the slot plan and the entry decisions.

use std::sync::atomic::{AtomicU64, Ordering};

use enginehook_contract::plan::{Decode, Dimension};
use enginehook_contract::texture::Swizzle;

use crate::dstorage::textures::stream::tests::{BC1_1024, BC7_TALL, XG_ARRAY, build};
use super::super::block::*;
use super::super::capture::*;
use super::super::engine::*;
use super::super::load::*;
use super::super::slot::*;
use super::super::stream::{self, LayoutRecord, RECORD_BYTES};
use crate::texture::record::Record;

fn layout(pair: (u64, u64)) -> LayoutRecord {
    LayoutRecord::from_bytes(&build(pair.0, pair.1))
}

#[test]
fn entries_branch_like_the_engine_block() {
    let r = layout(BC1_1024); // 4 streams, max 2
    // Downgrade to a standalone state: clamp, staged slot +0x0C = state.
    assert_eq!(entry_work(&r, 3, 1).unwrap(), EntryWork::Clamp { staged: Some(1) });
    // Unchanged deep state (> max): clamp only.
    assert_eq!(entry_work(&r, 4, 4).unwrap(), EntryWork::Clamp { staged: None });
    // To state 0: nothing staged.
    assert_eq!(entry_work(&r, 2, 0).unwrap(), EntryWork::Clamp { staged: None });
    // Upgrade: the read of the plan, whole mips.
    let EntryWork::Read(read) = entry_work(&r, 0, 1).unwrap() else { panic!() };
    assert_eq!((read.stream, read.image_offset, read.first_mip, read.last_mip), (3, 0, 3, 8));
    let EntryWork::Read(read) = entry_work(&r, 3, 4).unwrap() else { panic!() };
    assert_eq!((read.stream, read.first_mip, read.last_mip), (0, 0, 0));
    // An upgrade past the stream count is refused by name.
    assert_eq!(entry_work(&r, 0, 6).unwrap_err().name(), "texture-stream-state");
    // Downgrades never decode the texture: a descriptor with no streamed
    // layout word downgrades by a clamp, its upgrade stops by name.
    let mut raw = build(BC7_TALL.0, BC7_TALL.1);
    raw[0x08 + 8] = 9;
    let bad = LayoutRecord::from_bytes(&raw);
    assert!(matches!(entry_work(&bad, 2, 1).unwrap(), EntryWork::Clamp { .. }));
    assert_eq!(entry_work(&bad, 0, 1).unwrap_err().name(), "texture-stream-layout-word");
    // The live XG array: an upgrade is a read of every slice.
    let xg = layout(XG_ARRAY);
    let EntryWork::Read(read) = entry_work(&xg, 0, 1).unwrap() else { panic!() };
    assert_eq!((read.planes, read.first_mip, read.last_mip), (32, 2, 9));
}

#[test]
fn the_release_is_what_the_flush_reserved() {
    // Positive net: the flush charged `units << 16`; all of it goes back.
    assert_eq!(reserved_bytes(3), 3 << 16);
    assert_eq!(reserved_bytes(i32::MAX), (i32::MAX as u64) << 16);
    // Zero or a downgrade job's negative net: the flush charged nothing and
    // the credit names charges earlier blocks already returned.
    assert_eq!(reserved_bytes(0), 0);
    assert_eq!(reserved_bytes(-1), 0);
    assert_eq!(reserved_bytes(i32::MIN), 0);
}

/// A downgrade job (negative net) completes and releases nothing; the stop
/// view reads the job's diagnosable fields.
#[test]
fn a_negative_net_job_releases_nothing_and_reads_for_the_stop() {
    let mut table = [0u64; 3];
    table[2] = 8;
    let mut job = vec![0u8; 0x90];
    let p = job.as_mut_ptr();
    // SAFETY: `p` is a local 0x90-byte job, larger than every job field offset.
    unsafe {
        p.add(job::RING).cast::<usize>().write(table.as_mut_ptr() as usize);
        p.add(job::BEGIN).cast::<u32>().write(6);
        p.add(job::END).cast::<u32>().write(2);
        p.add(job::LARGE_UNITS).cast::<i32>().write(-7);
        p.add(job::CAPACITY).cast::<i32>().write(0x1000);
        p.add(job::COUNT).cast::<u32>().write(4);
        p.add(job::POOL_UNITS).cast::<i32>().write(3);
        p.add(job::RESERVED).cast::<i32>().write(-4);
        p.add(job::SEQ).cast::<u64>().write(9);
    }
    // SAFETY: a local job with a local entry table header.
    let v = unsafe { JobView::read(p) };
    assert_eq!(
        v,
        JobView { reserved: -4, pool_units: 3, large_units: -7, capacity: 0x1000, count: 4, seq: 9, begin: 6, end: 2, table_capacity: 8 }
    );
    assert_eq!(reserved_bytes(v.reserved), 0);
}

#[test]
fn entry_parts_split_record_tag_and_state() {
    let entry = 0x0000_1234_5678_9AB8u64 | (3u64 << 61) | 2;
    assert_eq!(entry_parts(entry), (0x1234_5678_9AB8, 2, 3));
}

pub(crate) fn slot_record(desc: &[u8; 14]) -> Record {
    Record {
        bind: 8,
        // kind 1, alloc class 0, tag 19 (`descriptor_write(.., 1, 8, 0, 19)`).
        flags: 1 | (19 << 7),
        width: u16::from_le_bytes([desc[0], desc[1]]),
        height: u16::from_le_bytes([desc[2], desc[3]]),
        depth_or_array: u16::from_le_bytes([desc[4], desc[5]]),
        kind: desc[6],
        format: desc[7],
        selector: desc[8],
        msaa: desc[9],
        mips: desc[10],
        flags_c: desc[12],
        flags_d: desc[13],
        view_format: 0,
        state_slot: 0,
    }
}

#[test]
fn the_slot_record_decodes_to_the_stream_layout() {
    let r = layout(BC1_1024);
    let plan = slot_plan(&slot_record(&r.desc), &r.desc).expect("slot plan");
    assert_eq!(plan.decode, Decode::Detile { swizzle: Swizzle::SW_4KB_S });
    assert_eq!(u32::from(plan.shape.mips), u32::from(r.desc[10]));
    assert_eq!(plan.purpose, enginehook_contract::plan::Purpose::GpuOnly);
    assert_eq!(plan.layout, enginehook_contract::plan::InitialLayout::Common, "a DirectStorage destination");
    // A record that does not carry the layout's shape is refused by name.
    let mut other = slot_record(&r.desc);
    other.mips -= 1;
    assert_eq!(slot_plan(&other, &r.desc).unwrap_err().name(), "texture-stream-slot-mismatch");
    // Not a texture record: the create decode's own refusal.
    let mut foreign = slot_record(&r.desc);
    foreign.flags = 1;
    assert_eq!(slot_plan(&foreign, &r.desc).unwrap_err().name(), crate::texture::RECORD_TAG.name());
    // Selector 9 without the XG branch bit: no streamed layout word.
    let mut desc = r.desc;
    desc[8] = 9;
    assert_eq!(slot_plan(&slot_record(&desc), &desc).unwrap_err().name(), "texture-stream-layout-word");
}

/// The live volume stop (`flags=0x981`): kind 3, 32x64x32, format 10, 1 mip,
/// selector 5. The slot books one `Texture3D` whose console layout is the
/// stream's.
#[test]
fn the_volume_slot_books_one_texture_3d() {
    let a1: u64 = 31 | (63 << 14) | (1 << 32) | (10 << 35) | (31 << 42) | (3 << 53) | (1 << 56);
    let r = layout((a1, 0));
    let plan = slot_plan(&slot_record(&r.desc), &r.desc)
        .unwrap_or_else(|e| panic!("{}: {}", e.name(), slot_diagnosis(&slot_record(&r.desc), &r.desc)));
    assert_eq!(plan.shape.dimension, Dimension::Texture3D);
    assert_eq!((plan.shape.width, plan.shape.height, plan.shape.depth_or_array, plan.shape.mips), (32, 64, 32, 1));
    assert_eq!(plan.decode, Decode::Detile { swizzle: Swizzle::SW_4KB_S });
    // A slot record of another dimension for the same descriptor is refused.
    let mut flat = slot_record(&r.desc);
    flat.kind = 1;
    assert_eq!(slot_plan(&flat, &r.desc).unwrap_err().name(), "texture-stream-slot-mismatch");
}

/// The live cube stop: kind 2, BC7 128x128, 6 faces, 8 mips, selector 5. The
/// slot books one six-slice 2D texture (the engine's view is `TEXTURECUBE`
/// over it).
#[test]
fn the_cube_slot_books_six_faces() {
    let r = crate::dstorage::textures::stream::tests::cube_record(crate::dstorage::textures::stream::tests::CUBE_BC7_128);
    let plan = slot_plan(&slot_record(&r.desc), &r.desc)
        .unwrap_or_else(|e| panic!("{}: {}", e.name(), slot_diagnosis(&slot_record(&r.desc), &r.desc)));
    assert_eq!(plan.shape.dimension, Dimension::Texture2D);
    assert_eq!((plan.shape.width, plan.shape.height, plan.shape.depth_or_array, plan.shape.mips), (128, 128, 6, 8));
    assert_eq!(plan.decode, Decode::Detile { swizzle: Swizzle::SW_4KB_S });
}

/// The live stop's shape: BC7 512x512, 32 slices, 10 mips, XG branch. The
/// slot books the whole array as `SW_64KB_D`, the layout the computer's
/// stream table and the slot's view were built from.
#[test]
fn the_xg_array_slot_decodes_to_the_stream_layout() {
    let r = layout(XG_ARRAY);
    let plan = slot_plan(&slot_record(&r.desc), &r.desc).unwrap_or_else(|e| panic!("{}: {}", e.name(), slot_diagnosis(&slot_record(&r.desc), &r.desc)));
    assert_eq!(plan.decode, Decode::Detile { swizzle: Swizzle::SW_64KB_D });
    assert_eq!((plan.shape.width, plan.shape.height, plan.shape.depth_or_array, plan.shape.mips), (512, 512, 32, 10));
    assert_eq!(plan.format, 98);
    let host = enginehook_d3d12::texture::console_layout(&plan).unwrap();
    assert_eq!(host, stream::texture(&r).unwrap().layout);
    assert!(slot_diagnosis(&slot_record(&r.desc), &r.desc).contains("layouts=equal"));
    // A record off the stream's shape names the first differing field.
    let mut other = slot_record(&r.desc);
    other.depth_or_array = 16;
    assert_eq!(slot_plan(&other, &r.desc).unwrap_err().name(), "texture-stream-slot-mismatch");
    assert!(slot_diagnosis(&other, &r.desc).contains("differs=depth_or_array slot=0x10 stream=0x20"));
}

/// The construct never stores `+0x48..+0x4B`: whatever byte sits at `+0x4B`
/// is no declared view format and the plan has no cast.
#[test]
fn the_slot_ignores_the_unwritten_view_format_byte() {
    let r = layout(BC1_1024);
    let mut record = slot_record(&r.desc);
    let clean = slot_plan(&record, &r.desc).expect("slot plan");
    record.view_format = 0xA7;
    assert_eq!(slot_plan(&record, &r.desc).expect("slot plan with a stale byte"), clean);
}

#[test]
fn a_block_slot_whose_top_mip_is_not_a_multiple_of_4_matches_its_rounded_plan() {
    let r = layout(BC1_1024);
    let mut desc = r.desc;
    let raw = u16::from_le_bytes([desc[0], desc[1]]) - 2;
    desc[0..2].copy_from_slice(&raw.to_le_bytes());
    let height = u16::from_le_bytes([desc[2], desc[3]]) - 1;
    desc[2..4].copy_from_slice(&height.to_le_bytes());
    let plan = slot_plan(&slot_record(&desc), &desc).expect("rounded slot plan");
    assert_eq!(plan.shape.width, u32::from(raw).next_multiple_of(4));
}

static RELEASED: AtomicU64 = AtomicU64::new(0);

extern "system" fn fake_release(bytes: u64) {
    RELEASED.fetch_add(bytes, Ordering::SeqCst);
}

extern "system" fn fake_seq() -> u64 {
    42
}

/// The block over a job of downgrades on a slot without a record (no
/// texture to shrink, no device needed): no read, the staged state, entry[1]
/// cleared, the reservation released, the job moved and stamped.
#[test]
fn the_block_keeps_the_engine_bookkeeping() {
    // Layout table with record 1 = BC1_1024.
    let mut table = vec![0u8; RECORD_BYTES * 2];
    table[RECORD_BYTES..].copy_from_slice(&build(BC1_1024.0, BC1_1024.1));
    // Page record (8-aligned): layout index 1, slot 2.
    let mut page = vec![0u64; 2];
    let page_ptr = page.as_mut_ptr() as usize;
    // SAFETY: a local page record, 16 bytes.
    unsafe {
        (page_ptr as *mut u32).write(1);
        (page_ptr as *mut u8).add(6).cast::<u16>().write(2);
    }
    let mut slots = vec![0u8; 16 * 4];
    let slots_ptr = slots.as_mut_ptr() as usize;
    let slot_table = Box::new(slots_ptr);
    // Ring of capacity 4; the job spans indices 3, 0 (wraps).
    let mut entries = vec![0u64; 8];
    entries[6] = page_ptr as u64 | (1u64 << 61) | 3; // tag 3 -> state 1
    entries[7] = 0xDEAD;
    entries[0] = page_ptr as u64 | (4u64 << 61) | 4; // unchanged
    entries[1] = 0xBEEF;
    let mut ring = [0u64; 3];
    ring[0] = entries.as_mut_ptr() as u64;
    ring[2] = 4; // capacity at +16
    let mut job = vec![0u8; 0x90];
    let next_job = 0x5150usize;
    let job_ptr = job.as_mut_ptr();
    // SAFETY: a local 0x90-byte job.
    unsafe {
        job_ptr.cast::<usize>().write(next_job);
        job_ptr.add(job::RING).cast::<usize>().write(ring.as_ptr() as usize);
        job_ptr.add(job::BEGIN).cast::<u32>().write(3);
        job_ptr.add(job::END).cast::<u32>().write(1);
        job_ptr.add(job::RESERVED).cast::<i32>().write(5);
    }
    let pending = Box::new(job_ptr as usize);
    let done_head = Box::new(0usize);
    let done_tail = Box::new(0usize);
    assert!(set_facts(Facts {
        layout_table: table.as_ptr() as usize,
        slot_table: &*slot_table as *const usize as usize,
        pending_head: &*pending as *const usize as usize,
        done_head: &*done_head as *const usize as usize,
        done_tail: &*done_tail as *const usize as usize,
        release: fake_release as *const () as usize,
        batch_seq: fake_seq as *const () as usize,
        file_offset: 0,
        stream_source: 0,
        texture_update: 0,
        slot_construct: 0,
        submit: 0,
        descriptor_init: 0,
        resource_replace: 0,
        page_locks: 0,
        lock_acquire: 0,
        lock_release: 0,
    }));
    // The pending head's first qword is the next job.
    assert_eq!(block(job_ptr), 42);
    assert_eq!(slots[2 * 16 + 12], 1, "staged state of the downgrade");
    assert_eq!((entries[7], entries[1]), (0, 0), "no arena address reaches the finalise");
    assert_eq!(RELEASED.load(Ordering::SeqCst), 5 << 16);
    assert_eq!(*pending, next_job);
    assert_eq!((*done_head, *done_tail), (job_ptr as usize, job_ptr as usize));
    // SAFETY: the job and list cells are the local buffers above.
    unsafe {
        assert_eq!(job_ptr.cast::<usize>().read(), 0);
        assert_eq!(job_ptr.add(job::SEQ).cast::<u64>().read(), 42);
    }
    drop(page);
}

#[test]
fn a_ring_walk_outside_its_ring_is_refused_by_name() {
    use super::{RING_BOUNDS, ring_bounds};
    assert_eq!(ring_bounds(4, 3, 1), Ok(()), "wrapping walk inside the ring");
    assert_eq!(ring_bounds(4, 0, 0), Ok(()), "empty walk");
    assert_eq!(ring_bounds(4, 4, 1), Err(RING_BOUNDS), "BEGIN at capacity never meets END");
    assert_eq!(ring_bounds(4, 1, 4), Err(RING_BOUNDS), "END at capacity is never reached");
    assert_eq!(ring_bounds(0, 0, 0), Err(RING_BOUNDS), "no ring");
}

/// The construct's request (`+0x10 = 0xFFF`) reaches the engine's update with
/// the slot's booked mip count; any other first mip or count is the named
/// refusal.
#[test]
fn the_slot_request_names_the_booked_mip_chain() {
    let mut raw = [0u8; 0x1C];
    for (at, v) in [(0usize, 2u32), (4, 0), (8, 15), (12, 0), (16, 0xFFF), (20, 0), (24, 0)] {
        raw[at..at + 4].copy_from_slice(&v.to_le_bytes());
    }
    // SAFETY: `raw` is a local request of REQUEST_BYTES.
    let out = unsafe { slot_request(raw.as_ptr() as usize, 1) }.unwrap();
    assert_eq!(out.word(REQUEST_MIP_LEVELS), 1);
    assert_eq!((out.word(0), out.word(4), out.word(16)), (2, 0, 0xFFF));
    assert_eq!(&out.0[..0x1C][12..], &{
        let mut w = raw;
        w[8..12].copy_from_slice(&1u32.to_le_bytes());
        w
    }[12..]);
    // SAFETY: as above.
    assert_eq!(unsafe { slot_request(raw.as_ptr() as usize, 0) }.err(), Some(SLOT_REQUEST));
    raw[4] = 1;
    // SAFETY: as above.
    assert_eq!(unsafe { slot_request(raw.as_ptr() as usize, 1) }.err(), Some(SLOT_REQUEST));
    raw[4] = 0;
    raw[8] = 6;
    // SAFETY: as above.
    assert_eq!(unsafe { slot_request(raw.as_ptr() as usize, 6) }.err(), Some(SLOT_REQUEST));
}

/// A re-upgrade inside the resident mips is answered from the slot texture's
/// own record: covered only when every mip of it was written, on the proof
/// of its producers; a mip never written makes it a full upgrade.
#[test]
fn a_reupgrade_inside_the_resident_mips_completes_on_their_proof() {
    use enginehook_contract::plan::LoadLane;
    use enginehook_contract::proof::Proof;
    use enginehook_d3d12::texture::Resident;
    let load = |value| Proof::load(LoadLane::Textures, value);
    let resident = Resident::default();
    let deep = Resident::mask(3, 6); // mips 3..=8 (BC1_1024's first upgrade)
    assert_eq!(deep, 0b1_1111_1000);
    assert_eq!(resident.covers(deep), None, "nothing written yet");
    resident.mark(deep, load(7));
    assert_eq!(resident.covers(deep), Some(load(7)));
    assert_eq!(resident.covers(Resident::mask(4, 2)), Some(load(7)), "a sub-range of a written range");
    let top = Resident::mask(0, 3);
    assert_eq!(resident.covers(top), None, "mips 0..2 never written: a real upgrade");
    assert_eq!(resident.covers(Resident::mask(2, 7)), None, "one missing mip is enough");
    resident.mark(top, load(9).and(Proof::copy(2)));
    assert_eq!(resident.covers(Resident::mask(0, 9)), Some(load(9).and(Proof::copy(2))), "every producer of it");
    assert_eq!(resident.covers(0), None, "an empty range is never answered");
    assert_eq!(Resident::mask(30, 5), 0xC000_0000);
    assert_eq!(Resident::mask(32, 1), 0);
}

/// Every upgrade gets the same reserved addresses and commits nothing.
#[test]
fn the_read_window_is_one_reservation_without_commit() {
    use windows_sys::Win32::System::Memory::{MEM_RESERVE, MEMORY_BASIC_INFORMATION, VirtualQuery};
    let base = read_window(16).unwrap();
    for len in [0, 1, 22 << 20, 300 << 20, WINDOW_BYTES] {
        assert_eq!(read_window(len).unwrap(), base);
    }
    let other = std::thread::spawn(|| read_window(64 << 20).unwrap()).join().unwrap();
    assert_eq!(other, base, "the addresses carry no content: threads share them");
    // SAFETY: a plain query of this process's address space.
    let info = unsafe {
        let mut info: MEMORY_BASIC_INFORMATION = std::mem::zeroed();
        assert_ne!(VirtualQuery(base as *const _, &mut info, size_of::<MEMORY_BASIC_INFORMATION>()), 0);
        info
    };
    assert_eq!((info.State, info.RegionSize), (MEM_RESERVE, WINDOW_BYTES), "nothing of it is committed");
    assert_eq!(read_window(WINDOW_BYTES + 1).unwrap_err().name(), "texture-stream-read-outside-staging");
}

/// The engine's requests of an upgrade are checked against the staging they
/// land in before any is issued: one past its end is refused, never read.
#[test]
fn a_read_outside_the_staging_is_refused() {
    use crate::dstorage::title::request::{Codec, Read};
    let staging = vec![0u8; 0x3000];
    let base = staging.as_ptr() as usize;
    let read = |at: usize, size: u32| -> Captured {
        (Read { codec: Codec::Zlib, offset: 0, source_size: 16, destination: at as *mut u8, destination_size: size }, std::ptr::null())
    };
    assert!(reads_inside(&[], base, staging.len()));
    assert!(reads_inside(&[read(base, 0x1000), read(base + 0x1000, 0x2000)], base, staging.len()));
    // One byte past the end, before the start, and an end that wraps.
    assert!(!reads_inside(&[read(base, 0x1000), read(base + 0x2000, 0x1001)], base, staging.len()));
    assert!(!reads_inside(&[read(base - 1, 0x10)], base, staging.len()));
    assert!(!reads_inside(&[read(usize::MAX, 0x10)], base, staging.len()));
    assert_eq!(READ_STAGING.name(), "texture-stream-read-outside-staging");
}

/// Every streamed upgrade is a stored load: an upgrade without one stops by
/// name, a plan the conversion does not take before a unit without a key,
/// before a unit without an entry; no normal path is left.
#[test]
fn an_upgrade_without_every_unit_stored_stops_by_name() {
    assert_eq!(missing_refusal(true, 0, 0), None);
    assert_eq!(missing_refusal(true, 0, 2).map(Refusal::name), Some("stored-texture-missing"));
    assert_eq!(missing_refusal(true, 1, 2).map(Refusal::name), Some("stored-texture-unkeyed"));
    assert_eq!(missing_refusal(false, 1, 2).map(Refusal::name), Some("stored-texture-plan"));
}
