//! The native create, lock and release on a real device owner and fake engine
//! records in plain memory. No title is involved.

use enginehook_contract::plan::Purpose;
use windows::Win32::Graphics::Direct3D12::ID3D12Resource;
use windows::core::Interface;

use super::decode::Entry;
use super::native::{self, Released, create, lock, release};
use super::record::{lock_off, off, req_off};
use super::*;
use crate::device::frame::frame_end;
use crate::device::DeviceOwner;
pub(crate) use crate::device::tests_host::TestHost as Fixture;
use enginehook_d3d12::console::queue::{FrameOrder, RetireClocks};

const CAP: u16 = 8;

/// A 0x40-byte engine record with the fields the decode reads.
pub(crate) fn record(elem: u32, count: u16, bind: u16, flags: u16, slot: u16) -> Vec<u64> {
    let mut words = vec![0u64; 8];
    let bytes = words.as_mut_ptr().cast::<u8>();
    // SAFETY: 0x40 writable bytes.
    unsafe {
        bytes
            .add(off::ELEM_SIZE)
            .cast::<u32>()
            .write_unaligned(elem);
        bytes.add(off::COUNT).cast::<u16>().write_unaligned(count);
        bytes.add(off::BIND).cast::<u16>().write_unaligned(bind);
        bytes.add(off::FLAGS).cast::<u16>().write_unaligned(flags);
        bytes.add(off::SLOT).cast::<u16>().write_unaligned(slot);
    }
    words
}

pub(crate) fn field(words: &[u64], at: usize) -> u64 {
    // SAFETY: inside the 0x40-byte record.
    unsafe {
        words
            .as_ptr()
            .cast::<u8>()
            .add(at)
            .cast::<u64>()
            .read_unaligned()
    }
}

pub(crate) fn request(src: &[u8], block: u64) -> Vec<u64> {
    let mut words = vec![0u64; 3];
    words[req_off::SRC / 8] = if src.is_empty() {
        0
    } else {
        src.as_ptr() as u64
    };
    words[req_off::SRC_SIZE / 8] = src.len() as u64;
    words[req_off::BLOCK / 8] = block;
    words
}

pub(crate) fn do_create(
    owner: &DeviceOwner,
    rec: &mut [u64],
    req: Option<&[u64]>,
    entry: Entry,
) -> Result<(), Refusal> {
    let req_ptr = req.map_or(std::ptr::null(), |r| r.as_ptr().cast::<u8>());
    // SAFETY: `rec` has 0x40 writable bytes, `req` 0x18 readable and its
    // source slice outlives the call.
    unsafe { create(owner, rec.as_mut_ptr().cast::<u8>(), req_ptr, entry, CAP, &|| 0) }
}

fn name<T>(result: Result<T, Refusal>) -> &'static str {
    match result {
        Ok(_) => panic!("expected a refusal"),
        Err(refusal) => refusal.name(),
    }
}

/// The engine drops its reference to `+0x20` (what its release does).
pub(crate) fn drop_engine_reference(rec: &[u64]) {
    // SAFETY: `+0x20` holds the one reference `create` gave the engine.
    drop(unsafe { ID3D12Resource::from_raw(field(rec, off::RESOURCE) as *mut _) });
}

fn lockrec(rec: &[u64], mode: u8, word: u32) -> Vec<u64> {
    let mut words = vec![0u64; 8];
    words[lock_off::RECORD / 8] = rec.as_ptr() as u64;
    let bytes = words.as_mut_ptr().cast::<u8>();
    // SAFETY: inside the 0x40-byte lock record.
    unsafe {
        bytes
            .add(lock_off::OFFSET)
            .cast::<u32>()
            .write_unaligned(word);
        bytes.add(lock_off::MODE).write(mode);
        // Poison the outputs: a refusal must leave them alone.
        bytes
            .add(lock_off::PTR)
            .cast::<u64>()
            .write_unaligned(0xAAAA);
        bytes
            .add(lock_off::UNMAP)
            .cast::<u64>()
            .write_unaligned(0xBBBB);
    }
    words
}

fn do_lock(owner: &DeviceOwner, lockrec: &mut [u64]) -> Result<(), Refusal> {
    // SAFETY: a 0x40-byte lock record whose `+0x30` is a live fake record.
    unsafe { lock(owner, lockrec.as_mut_ptr().cast::<u8>()) }.map(|locked| {
        assert_eq!(locked, crate::texture::lock::Locked::Answered);
    })
}

#[test]
fn a_no_device_arm_buffer_is_booked_mapped_and_filled_once() {
    let f = Fixture::new();
    let content: Vec<u8> = (0..64).collect();
    // elem 16 x 4, bind 8 (SRV), no slot: the engine keeps CPU memory.
    let mut rec = record(16, 4, 8, 0, 0);
    let req = request(&content, 0);
    do_create(&f.owner, &mut rec, Some(&req), Entry::Funnel).expect("created");
    let (mapped, resource, va) = (
        field(&rec, off::BACKING),
        field(&rec, off::RESOURCE),
        field(&rec, off::GPU_ADDRESS),
    );
    assert_ne!(mapped, 0, "a CPU-written buffer publishes its mapping");
    assert_ne!(resource, 0);
    assert_ne!(va, 0);
    assert_eq!(rec[2] & 4, 0, "the owned bit stays clear");
    let key = f
        .owner
        .keys()
        .get(resource as usize)
        .expect("the pointer is mapped to its key");
    assert_eq!(f.owner.book().len(), 1);
    let purpose = f.owner.book().with(key, |_, plan| plan.purpose()).unwrap();
    assert_eq!(
        purpose,
        Purpose::Upload {
            persistent_map: true
        }
    );
    // SAFETY: the 64-byte mapping the buffer published.
    let written = unsafe { std::slice::from_raw_parts(mapped as *const u8, 64) };
    assert_eq!(
        written,
        &content[..],
        "the request's content is in the mapping"
    );
    drop_engine_reference(&rec);
    // The book still owns the object: its key stays usable.
    assert!(f.owner.book().with(key, |_, _| ()).is_ok());
}

#[test]
fn a_device_arm_buffer_is_gpu_only_with_its_content_uploaded_once() {
    let f = Fixture::new();
    let content = vec![0x5Au8; 256];
    // State slot 1 <= capacity: the engine's device arm; bind 0x80 (UAV).
    let mut rec = record(16, 16, 0x80, 0, 1);
    let req = request(&content, 0);
    do_create(&f.owner, &mut rec, Some(&req), Entry::Funnel).expect("created");
    assert_eq!(field(&rec, off::BACKING), 0, "GPU-only: no CPU pointer");
    let resource = field(&rec, off::RESOURCE);
    assert_ne!(resource, 0);
    assert_ne!(field(&rec, off::GPU_ADDRESS), 0);
    let key = f.owner.keys().get(resource as usize).unwrap();
    let purpose = f.owner.book().with(key, |_, plan| plan.purpose()).unwrap();
    assert_eq!(purpose, Purpose::GpuOnly);
    // Readiness is the book's fence, not the create.
    for _ in 0..5000 {
        if f.owner.book().ready(key).unwrap() {
            drop_engine_reference(&rec);
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    panic!("the upload fence never completed");
}

#[test]
fn a_gpu_only_buffer_without_a_source_is_never_ready() {
    let f = Fixture::new();
    let mut rec = record(16, 16, 0x80, 0, 1);
    do_create(&f.owner, &mut rec, None, Entry::Funnel).expect("created");
    let key = f
        .owner
        .keys()
        .get(field(&rec, off::RESOURCE) as usize)
        .unwrap();
    assert!(
        !f.owner.book().ready(key).unwrap(),
        "allocation is not content"
    );
    drop_engine_reference(&rec);
}

#[test]
fn the_holder_entry_makes_a_device_arm_buffer_gpu_upload() {
    let f = Fixture::new();
    let mut rec = record(16, 16, 0x88, 0, 1);
    do_create(&f.owner, &mut rec, None, Entry::Holder).expect("created");
    assert_ne!(
        field(&rec, off::BACKING),
        0,
        "the holder's CPU-written copy is mapped"
    );
    let key = f
        .owner
        .keys()
        .get(field(&rec, off::RESOURCE) as usize)
        .unwrap();
    let purpose = f.owner.book().with(key, |_, plan| plan.purpose()).unwrap();
    assert_eq!(
        purpose,
        Purpose::Upload {
            persistent_map: true
        }
    );
    drop_engine_reference(&rec);
}

#[test]
fn a_refusal_writes_nothing_and_books_nothing() {
    let f = Fixture::new();
    let cases: [(Vec<u64>, Option<Vec<u64>>, &str); 4] = [
        (
            record(16, 4, 8, 0, 0),
            Some(request(&[], 0x1000)),
            "buffer-route-not-direct",
        ),
        (record(0, 4, 8, 0, 0), None, "buffer-zero-size"),
        (
            record(16, 4, 0x100, 2 << 3, 0),
            None,
            "buffer-readback-unported",
        ),
        (
            record(16, 4, 8, 0, 0),
            Some(request(&[1u8; 65], 0)),
            "buffer-source-too-large",
        ),
    ];
    for (mut rec, req, expected) in cases {
        let before = rec.clone();
        assert_eq!(
            name(do_create(&f.owner, &mut rec, req.as_deref(), Entry::Funnel)),
            expected
        );
        assert_eq!(rec, before, "{expected}: the record is untouched");
        assert!(f.owner.book().is_empty(), "{expected}: nothing booked");
        assert!(f.owner.keys().is_empty(), "{expected}: no key");
    }
    // SAFETY: a null record is refused before any read.
    let null = unsafe {
        create(
            &f.owner,
            std::ptr::null_mut(),
            std::ptr::null(),
            Entry::Funnel,
            CAP,
            &|| 0,
        )
    };
    assert_eq!(name(null), "buffer-record-null");
}

#[test]
fn a_view_record_create_rolls_back_when_no_record_or_no_destination() {
    let f = Fixture::new();
    // A slot outside every descriptor heap: the CBV write refuses by name.
    let mut stranger = [0u64; 4];
    let stranger_at = stranger.as_mut_ptr() as usize;
    let cases: [(&dyn Fn() -> usize, &str); 2] = [
        (&|| 0, "buffer-va-record-pool-empty"),
        (&move || stranger_at, "descriptor-address-unknown"),
    ];
    for (va_record, expected) in cases {
        let mut rec = record(16, 4, 0xC, 0, 0);
        let before = rec.clone();
        let rec_ptr = rec.as_mut_ptr().cast::<u8>();
        // SAFETY: `rec` has 0x40 writable bytes; no request.
        let outcome = unsafe { create(&f.owner, rec_ptr, std::ptr::null(), Entry::Funnel, CAP, va_record) };
        assert_eq!(name(outcome), expected);
        assert_eq!(rec, before, "{expected}: the record is untouched");
        assert!(f.owner.keys().is_empty(), "{expected}: no key");
        // A release retires at the queue's next submission: that one completes.
        let next = submit_on_engine_queue(&f.owner);
        wait_engine_queue(&f.owner, next);
        f.owner.book().collect();
        assert!(f.owner.book().is_empty(), "{expected}: the entry retired");
    }
}

#[test]
fn a_write_lock_returns_the_mapping_with_no_unmap() {
    let f = Fixture::new();
    let mut rec = record(16, 4, 8, 0, 0);
    do_create(&f.owner, &mut rec, None, Entry::Funnel).unwrap();
    let mapped = field(&rec, off::BACKING);
    for mode in [2u8, 4, 5] {
        let mut lr = lockrec(&rec, mode, 0);
        do_lock(&f.owner, &mut lr).expect("write lock");
        assert_eq!(lr[lock_off::PTR / 8], mapped);
        assert_eq!(lr[lock_off::PITCH / 8], 0);
        assert_eq!(lr[lock_off::UNMAP / 8], 0, "the engine's unlock is a no-op");
        assert_eq!(lr[lock_off::SIZE / 8] & 0xFFFF_FFFF, 64);
    }
    drop_engine_reference(&rec);
}

#[test]
fn a_tag_44_lock_adds_the_byte_offset_and_a_generic_lock_the_record_offset() {
    let f = Fixture::new();
    // Tag 44 (0x1600 in the flags word).
    let mut direct = record(16, 16, 8, 0x1600, 0);
    do_create(&f.owner, &mut direct, None, Entry::Funnel).unwrap();
    let mapped = field(&direct, off::BACKING);
    let mut lr = lockrec(&direct, 2, 0x30);
    do_lock(&f.owner, &mut lr).unwrap();
    assert_eq!(lr[lock_off::PTR / 8], mapped + 0x30);
    // Generic arm: +0x38 is the Map subresource and must be 0.
    let mut generic = record(16, 16, 8, 0x40, 0);
    do_create(&f.owner, &mut generic, None, Entry::Funnel).unwrap();
    generic[2] |= 0x20 << 32; // +0x14 record offset (flags & 0x2040 set)
    let mapped = field(&generic, off::BACKING);
    let mut lr = lockrec(&generic, 2, 0);
    do_lock(&f.owner, &mut lr).unwrap();
    assert_eq!(lr[lock_off::PTR / 8], mapped + 0x20);
    let mut lr = lockrec(&generic, 2, 3);
    assert_eq!(name(do_lock(&f.owner, &mut lr)), "lock-buffer-subresource");
    drop_engine_reference(&direct);
    drop_engine_reference(&generic);
}

#[test]
fn a_tag_44_record_without_backing_takes_the_generic_arm_like_the_engine() {
    // `test [rec+18h]; jz` generic arm. A GPU-only tag-44 record has no backing,
    // so `+0x38` is the Map subresource, not an offset.
    let f = Fixture::new();
    let mut gpu_only = record(16, 16, 0x80, 0x1600, 1);
    do_create(&f.owner, &mut gpu_only, None, Entry::Funnel).unwrap();
    assert_eq!(field(&gpu_only, off::BACKING), 0);
    let mut lr = lockrec(&gpu_only, 2, 0x30);
    assert_eq!(name(do_lock(&f.owner, &mut lr)), "lock-buffer-subresource");
    let mut lr = lockrec(&gpu_only, 2, 0);
    assert_eq!(name(do_lock(&f.owner, &mut lr)), "lock-on-gpu-only");
    drop_engine_reference(&gpu_only);
}

#[test]
fn locks_that_the_contract_refuses_leave_the_lock_record_alone() {
    let f = Fixture::new();
    let mut upload = record(16, 4, 8, 0, 0);
    let mut gpu_only = record(16, 4, 0x80, 0, 1);
    do_create(&f.owner, &mut upload, None, Entry::Funnel).unwrap();
    do_create(&f.owner, &mut gpu_only, None, Entry::Funnel).unwrap();
    // A texture record (tag 0x980) goes to the texture lock: read through
    // its compact descriptor, so 0x48 bytes; `+0x20` is not one of ours.
    let texture = {
        let mut r = record(16, 4, 8, 0x980, 0);
        r.push(0);
        r
    };
    let stranger = {
        let mut r = record(16, 4, 8, 0, 0);
        r[4] = 0xDEAD_0000;
        r
    };
    let cases: [(&[u64], u8, &str); 6] = [
        (&upload, 1, "cpu-read-of-gpu-upload"),
        (&upload, 3, "cpu-read-of-gpu-upload"),
        (&upload, 9, "lock-unknown-mode"),
        (&gpu_only, 2, "lock-on-gpu-only"),
        (&texture, 2, "texture-unknown-key"),
        (&stranger, 2, "buffer-unknown-key"),
    ];
    for (rec, mode, expected) in cases {
        let mut lr = lockrec(rec, mode, 0);
        assert_eq!(name(do_lock(&f.owner, &mut lr)), expected);
        assert_eq!(
            (lr[0], lr[2]),
            (0xAAAA, 0xBBBB),
            "{expected}: outputs untouched"
        );
    }
    drop_engine_reference(&upload);
    drop_engine_reference(&gpu_only);
}

pub(crate) fn release_record(resource: u64, owned_backing: u64) -> [u64; 4] {
    [resource, 0, 2, owned_backing]
}

/// One submission on the engine's direct queue, ordered like the console
/// queue's `ExecuteCommandLists2X`: the value its fence will reach.
fn submit_on_engine_queue(owner: &DeviceOwner) -> u64 {
    FrameOrder::signal_next(&**owner.order()).expect("an empty submission")
}

/// Polls the engine queue's fence to `value` (a test; the product never waits).
fn wait_engine_queue(owner: &DeviceOwner, value: u64) {
    for _ in 0..5000 {
        if owner.order().completed() >= value {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    panic!("engine queue value {value} did not complete");
}

#[test]
fn release_goes_through_the_pointer_map_and_collects_after_the_queue_fence() {
    let f = Fixture::new();
    let mut rec = record(16, 4, 8, 0, 0);
    do_create(&f.owner, &mut rec, None, Entry::Funnel).unwrap();
    let resource = field(&rec, off::RESOURCE);
    assert_eq!(f.owner.keys().len(), 1);
    // The engine's list that used the buffer, then its release.
    let last_use = submit_on_engine_queue(&f.owner);
    let released = release_record(resource, 0);
    assert_eq!(
        // SAFETY: a live four-word release record.
        unsafe { release(&f.owner, released.as_ptr()) },
        Ok(Released::Booked)
    );
    assert!(f.owner.keys().is_empty(), "the pointer left the map");
    // The engine's own release then drops its reference.
    drop_engine_reference(&rec);
    // Stale or double release is refused by name.
    assert_eq!(
        // SAFETY: as above.
        name(unsafe { release(&f.owner, released.as_ptr()) }),
        "buffer-unknown-key"
    );
    // A list recorded before the release may still be submitted after it: the
    // last value used before the release is not enough.
    wait_engine_queue(&f.owner, last_use);
    assert_eq!(f.owner.book().collect(), 0, "not collected at the old value");
    assert!(!f.owner.book().is_empty());
    let next = submit_on_engine_queue(&f.owner);
    assert!(next > last_use);
    wait_engine_queue(&f.owner, next);
    assert_eq!(f.owner.book().collect(), 1);
    assert!(f.owner.book().is_empty(), "retired after the engine queue's fence");
}

#[test]
fn the_frame_end_frees_exactly_the_completed_releases_once() {
    let f = Fixture::new();
    let mut done = record(16, 4, 8, 0, 0);
    let mut busy = record(16, 4, 8, 0, 0);
    do_create(&f.owner, &mut done, None, Entry::Funnel).unwrap();
    do_create(&f.owner, &mut busy, None, Entry::Funnel).unwrap();
    let used_at = submit_on_engine_queue(&f.owner);
    let rec_done = release_record(field(&done, off::RESOURCE), 0);
    // SAFETY: a live four-word release record.
    unsafe { release(&f.owner, rec_done.as_ptr()) }.unwrap();
    // A use no fence reaches yet, booked straight on the book: the release
    // seam reads the queue clocks itself and cannot be told a later value.
    let busy_key = f.owner.keys().remove(field(&busy, off::RESOURCE) as usize).unwrap();
    f.owner.book().release(busy_key, used_at + 1_000).unwrap();
    drop_engine_reference(&done);
    drop_engine_reference(&busy);
    wait_engine_queue(&f.owner, used_at);
    assert_eq!(frame_end(&f.owner), Ok(0), "not collected at the old value");
    let next = submit_on_engine_queue(&f.owner);
    wait_engine_queue(&f.owner, next);
    assert_eq!(frame_end(&f.owner), Ok(1), "only the completed one");
    assert_eq!(f.owner.book().len(), 1);
    assert_eq!(frame_end(&f.owner), Ok(0), "a second boundary frees nothing more");
    assert_eq!(f.owner.book().len(), 1, "the busy one waits for its fence");
}

#[test]
fn owned_backing_nothing_and_strangers_are_named() {
    let f = Fixture::new();
    let mut rec = record(16, 4, 8, 0, 0);
    do_create(&f.owner, &mut rec, None, Entry::Funnel).unwrap();
    let resource = field(&rec, off::RESOURCE);
    let owned = release_record(resource, 0x1000);
    // SAFETY: live four-word release records.
    unsafe {
        assert_eq!(
            name(release(&f.owner, owned.as_ptr())),
            "buffer-record-unreleased-owned"
        );
        assert_eq!(f.owner.keys().len(), 1, "a refusal leaves the map alone");
        let nothing = release_record(0, 0);
        assert_eq!(
            release(&f.owner, nothing.as_ptr()),
            Ok(Released::Nothing)
        );
        let stranger = release_record(0x1234_5000, 0);
        assert_eq!(
            name(release(&f.owner, stranger.as_ptr())),
            "buffer-unknown-key"
        );
        assert_eq!(
            name(release(&f.owner, std::ptr::null())),
            "buffer-record-null"
        );
    }
    drop_engine_reference(&rec);
}

#[test]
fn the_engine_reference_is_independent_of_the_books() {
    let f = Fixture::new();
    let mut rec = record(16, 4, 8, 0, 0);
    do_create(&f.owner, &mut rec, None, Entry::Funnel).unwrap();
    let resource = field(&rec, off::RESOURCE) as *mut std::ffi::c_void;
    // SAFETY: the engine's reference; borrowing it to read the count.
    let probe = unsafe { ID3D12Resource::from_raw_borrowed(&resource) }
        .unwrap()
        .clone();
    // book + engine + probe: dropping the probe and the engine's reference
    // leaves the book's.
    drop(probe);
    drop_engine_reference(&rec);
    let key = f.owner.keys().get(resource as usize).unwrap();
    assert!(f.owner.book().with(key, |_, _| ()).is_ok());
    let _ = native::Released::Nothing;
}

#[test]
fn lock_mode_names_follow_the_lock_byte() {
    use super::lock_stop::mode_name;
    let names: Vec<_> = (0..=6).map(mode_name).collect();
    assert_eq!(names, ["unknown", "read", "write", "read-write", "discard", "no-overwrite", "unknown"]);
}

/// The light grid's index list (CPU-written entry, device arm, class 1):
/// each lock answers a staging slot no recorded copy reads, the unlock
/// records the copy; a read lock is refused by name.
#[test]
fn a_cpu_written_buffer_locks_a_staging_slot_and_its_unlock_records_the_copy() {
    use crate::texture::lock::{Unlocked, unlock};
    let f = Fixture::new();
    let mut rec = record(4, 16, 0x188, 0x1689, 1);
    do_create(&f.owner, &mut rec, None, Entry::CpuWritten).expect("created");
    let staging = field(&rec, off::BACKING);
    assert_ne!(staging, 0, "the staging base is published");
    let mut lr = lockrec(&rec, 2, 0);
    do_lock(&f.owner, &mut lr).expect("write lock");
    let first = lr[lock_off::PTR / 8];
    assert_eq!(first, staging, "the first write takes slot 0");
    assert_eq!(lr[lock_off::UNMAP / 8], 0);
    // SAFETY: the slot the lock answered, 64 bytes.
    unsafe { std::ptr::write_bytes(first as *mut u8, 0x5A, 64) };
    // SAFETY: the lock record the lock filled; `+0x30` is the live record.
    let ended = unsafe { unlock(&f.owner, lr.as_ptr().cast()) }.expect("unlock");
    assert!(matches!(ended, Unlocked::Committed(v) if v != 0), "{ended:?}");
    let mut again = lockrec(&rec, 2, 0);
    do_lock(&f.owner, &mut again).expect("second write lock");
    assert_ne!(again[lock_off::PTR / 8], first, "the recorded copy still reads slot 0");
    let mut read = lockrec(&rec, 1, 0);
    assert_eq!(name(do_lock(&f.owner, &mut read)), "cpu-read-of-gpu-upload");
    // A second lock while the write is open: the STRICT STOP names it with
    // the slots.
    let mut relock = lockrec(&rec, 2, 0);
    let stopped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| do_lock(&f.owner, &mut relock)));
    let why = stopped.expect_err("a relock stops");
    let text = why.downcast_ref::<String>().cloned().unwrap_or_default();
    assert!(text.contains("buffer-cpu-write-relocked") && text.contains("slots"), "{text}");
    drop_engine_reference(&rec);
}

#[test]
fn a_cpu_written_buffer_takes_no_content_through_the_book() {
    let f = Fixture::new();
    let mut rec = record(4, 16, 0x188, 0x1689, 1);
    let req = request(&[1u8; 16], 0);
    assert_eq!(name(do_create(&f.owner, &mut rec, Some(&req), Entry::CpuWritten)), "buffer-cpu-written-shape");
}


/// A GPU-written slot buffer: GPU-only parent, readback child holding the
/// engine's initial content; a read lock answers the child (no copy yet:
/// nothing to wait for), a write lock is refused, the release takes the
/// child with the parent.
#[test]
fn a_readback_slot_reads_its_child_and_releases_it_with_the_parent() {
    let f = Fixture::new();
    let content: Vec<u8> = (0..0x1000u32).map(|i| (i * 7) as u8).collect();
    // kind 2, class 2, tag 62: the live 0x1f12.
    let mut rec = record(0x1000, 1, 0x88, 0x1f12, 1);
    let req = request(&content, 0);
    do_create(&f.owner, &mut rec, Some(&req), Entry::ReadbackSlots).unwrap();
    let resource = field(&rec, off::RESOURCE) as usize;
    let key = f.owner.keys().get(resource).expect("booked");
    assert_eq!(f.owner.keys().entry(resource).unwrap().purpose, Some(Purpose::GpuOnly));
    let tie = f.owner.book().readback().of(key).expect("the child");
    let mut lr = lockrec(&rec, 1, 0);
    do_lock(&f.owner, &mut lr).expect("read lock");
    assert_eq!(lr[lock_off::PTR / 8], tie.mapped as u64);
    assert_eq!(lr[lock_off::UNMAP / 8], 0);
    // SAFETY: the child's persistent mapping, 0x1000 bytes.
    let read = unsafe { std::slice::from_raw_parts(tie.mapped as *const u8, 0x1000) };
    assert_eq!(read, &content[..], "the engine's initial content");
    let mut lr = lockrec(&rec, 2, 0);
    assert_eq!(name(do_lock(&f.owner, &mut lr)), "buffer-readback-lock-write");
    let rr = release_record(resource as u64, 0);
    // SAFETY: a four-word release record.
    assert_eq!(unsafe { release(&f.owner, rr.as_ptr()) }, Ok(Released::Booked));
    assert!(f.owner.book().readback().of(key).is_none(), "the child left with the parent");
    drop_engine_reference(&rec);
}

/// The BVH compacted-size buffer (entry `Bvh`, the live record: 1 x 8
/// bytes, bind 0x300, flags 0x1692 = class 2, tag 0x2d): a readback buffer
/// the title copies into. With no copy recorded the read lock answers the
/// create's initial bytes; a copy in an unsubmitted list or one the direct
/// queue has not completed is the engine's own lock failure, never waited
/// for; a write lock is refused; the release removes the registration.
#[test]
fn a_bvh_size_buffer_reads_only_a_completed_title_copy() {
    use enginehook_d3d12::resource::readback_copy::{self, CopyState};
    let f = Fixture::new();
    let mut rec = record(1, 8, 0x300, 0x1692, 0);
    let zeros = [0u8; 8];
    let req = request(&zeros, 0);
    do_create(&f.owner, &mut rec, Some(&req), Entry::Bvh).unwrap();
    let resource = field(&rec, off::RESOURCE) as usize;
    let entry = f.owner.keys().entry(resource).expect("booked");
    assert_eq!(entry.purpose, Some(Purpose::Readback));
    assert_eq!(readback_copy::state(resource), CopyState::Initial);
    let mut lr = lockrec(&rec, 1, 0);
    do_lock(&f.owner, &mut lr).expect("the initial bytes");
    assert_eq!(lr[lock_off::PTR / 8], entry.mapped as u64);
    assert_eq!(lr[lock_off::UNMAP / 8], 0);
    let mut lr = lockrec(&rec, 2, 0);
    assert_eq!(name(do_lock(&f.owner, &mut lr)), "buffer-readback-lock-write");
    // Many reads with no copy recorded: still the create's bytes.
    for _ in 0..2 * readback_copy::MANY_INITIAL_READS {
        do_lock(&f.owner, &mut lockrec(&rec, 1, 0)).expect("the initial bytes");
    }
    // The engine's own lock failure: nothing written.
    let declined = |lr: &mut [u64]| {
        // SAFETY: a 0x40-byte lock record whose `+0x30` is a live fake record.
        let locked = unsafe { lock(&f.owner, lr.as_mut_ptr().cast::<u8>()) };
        assert_eq!(locked, Ok(crate::texture::lock::Locked::Declined));
        assert_eq!(lr[lock_off::PTR / 8], 0xAAAA);
    };
    // A copy recorded on a list (never dereferenced here) not yet submitted.
    let list = 0x5151_0000usize;
    readback_copy::recorded(resource, list, 9);
    let mut lr = lockrec(&rec, 1, 0);
    declined(&mut lr);
    // Submitted at a value the direct queue has not reached.
    readback_copy::submitted(list, 9, 0, u64::MAX / 2);
    let mut lr = lockrec(&rec, 1, 0);
    declined(&mut lr);
    let rr = release_record(resource as u64, 0);
    // SAFETY: a four-word release record.
    assert_eq!(unsafe { release(&f.owner, rr.as_ptr()) }, Ok(Released::Booked));
    assert_eq!(readback_copy::state(resource), CopyState::Unregistered);
    drop_engine_reference(&rec);
}

/// The streamed-content create over the asset's resource-content buffer
/// (`super::streamed`): a view of that buffer, no second upload; the source
/// may be released first and stays until the view went; wrong block, unknown record and
/// a view longer than the source are named.
#[test]
fn a_streamed_buffer_is_a_view_of_the_assets_buffer_and_holds_it() {
    let f = Fixture::new();
    let content = vec![0x3Cu8; 256];
    // The asset's buffer: resource content, no-device arm, kept block.
    let mut source = record(2, 128, 9, 0, 0);
    let block = content.as_ptr() as u64;
    let req = request(&[], block);
    do_create(&f.owner, &mut source, Some(&req), Entry::ResourceContent).expect("asset buffer");
    assert_eq!(field(&source, off::BACKING), block);
    let source_key = f.owner.keys().get(field(&source, off::RESOURCE) as usize).unwrap();
    let over = |rec: &mut [u64], req: &[u64]| {
        // SAFETY: plain records of 0x40 bytes and a 0x18-byte request.
        unsafe {
            native::create_over(
                &f.owner,
                rec.as_mut_ptr().cast(),
                req.as_ptr().cast(),
                source.as_ptr().cast(),
                CAP,
                &|| 0,
            )
        }
    };
    // Bind 0x88 with the factory's 0x80, device arm (slot 1).
    let mut streamed = record(2, 128, 0x88, 0, 1);
    over(&mut streamed, &req).expect("a view");
    // The same memory: the view's GPU address is the asset buffer's.
    assert_eq!(field(&streamed, off::GPU_ADDRESS), field(&source, off::GPU_ADDRESS));
    assert_eq!(field(&streamed, off::BACKING), 0);
    assert_eq!(f.owner.book().holders_of(source_key).unwrap(), 1);
    assert_eq!(name(over(&mut record(2, 128, 0x88, 0, 1), &request(&[], block + 2))), "buffer-streamed-source-mismatch");
    assert_eq!(name(over(&mut record(2, 256, 0x88, 0, 1), &req)), "buffer-streamed-source-range");
    // The engine's order at a teardown: the asset's buffer first, the
    // streamed one from the deferred list frames later.
    let release = release_record(field(&source, off::RESOURCE), 0);
    // SAFETY: a four-word release record.
    assert_eq!(unsafe { native::release(&f.owner, release.as_ptr()) }.unwrap(), Released::Booked);
    f.owner.book().collect();
    assert_eq!(f.owner.book().holders_of(source_key).unwrap(), 1, "the view holds the released buffer");
    let release = release_record(field(&streamed, off::RESOURCE), 0);
    // SAFETY: a four-word release record.
    assert_eq!(unsafe { native::release(&f.owner, release.as_ptr()) }.unwrap(), Released::Booked);
    drop_engine_reference(&streamed);
    drop_engine_reference(&source);
}
