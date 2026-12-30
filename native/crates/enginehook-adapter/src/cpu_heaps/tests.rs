use std::ffi::c_void;

use enginehook_seam::sitetable::{ImageIdentity, SiteTable};
use windows_sys::Win32::System::Memory::{
    MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree,
};

use super::*;

const ROWS: &str = include_str!("../../sites/cpu-heaps.toml");

fn table() -> SiteTable {
    SiteTable::parse(ROWS).expect("the rows parse")
}

/// The tests that book arenas or install run one at a time: an address one
/// of them released may be the next one's arena, and an install names the
/// engine function the block hook calls.
fn booking() -> std::sync::MutexGuard<'static, ()> {
    static ONE: Mutex<()> = Mutex::new(());
    ONE.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn refusal_name(result: Result<(), Refusal>) -> &'static str {
    result.expect_err("a refusal").name()
}

#[test]
fn the_engine_shape_is_accepted() {
    for (flags, protect) in [(0x183, 0x22004), (0x283, 0x2404)] {
        assert!(validate(0, 1 << 30, 0x2000_3000, flags, protect).is_ok());
    }
}

#[test]
fn every_other_shape_is_a_named_refusal() {
    let ok = (0usize, 1usize << 20, 0x2000_3000u32, 0x183u32, 0x22004u32);
    let case = |addr, size, type_, flags, protect| {
        refusal_name(validate(addr, size, type_, flags, protect))
    };
    assert_eq!(
        case(0x1000, ok.1, ok.2, ok.3, ok.4),
        "cpu-heap-address-hint"
    );
    assert_eq!(
        case(0, ok.1, 0x3000, ok.3, ok.4),
        "cpu-heap-unexpected-type"
    );
    assert_eq!(
        case(0, ok.1, ok.2, 0x184, ok.4),
        "cpu-heap-unexpected-flags"
    );
    assert_eq!(
        case(0, ok.1, ok.2, ok.3, 0x4),
        "cpu-heap-unexpected-protect"
    );
    assert_eq!(case(0, 0, ok.2, ok.3, ok.4), "cpu-heap-zero-size");
}

#[test]
fn teardown_shape_is_checked() {
    assert!(validate_free(0, 0x8000).is_ok());
    assert_eq!(
        refusal_name(validate_free(4096, 0x8000)),
        "cpu-heap-unexpected-free"
    );
    assert_eq!(
        refusal_name(validate_free(0, 0x4000)),
        "cpu-heap-unexpected-free"
    );
}

#[test]
fn an_arena_is_2mib_aligned_writable_and_released_by_the_teardown() {
    let _one = booking();
    let size = 16 << 20;
    let base = alloc(Commit::Whole, 0, size, 0x2000_3000, 0x183, 0x22004).expect("allocated") as usize;
    assert_ne!(base, 0);
    assert_eq!(base % ARENA_ALIGNMENT, 0);
    // SAFETY: the arena is committed read-write memory of `size` bytes.
    unsafe {
        (base as *mut u8).write(0xA5);
        ((base + size - 1) as *mut u8).write(0x5A);
        assert_eq!((base as *const u8).read(), 0xA5);
        assert_eq!(((base + size - 1) as *const u8).read(), 0x5A);
    }
    assert!(booked_bytes() >= size);
    assert!(arenas().contains(&(base, size)), "the telemetry pass sees the arena");
    assert_eq!(arena_free(base, 0, 0x8000), 1);
    assert!(!arenas().iter().any(|(entry, _)| *entry == base));
    // The entry is forgotten: a second release is an unknown base.
    assert_eq!(
        refusal_name(release(base, 0, 0x8000)),
        "cpu-heap-unknown-base"
    );
}

#[test]
fn a_refused_request_books_nothing() {
    let _one = booking();
    let before = booked_bytes();
    assert!(alloc(Commit::Whole, 0, 1 << 20, 0x2000_3000, 0x999, 0x22004).is_err());
    assert!(
        booked_bytes() <= before + (64 << 20),
        "other tests may book their own arena"
    );
}

#[test]
fn releasing_a_base_that_was_not_allocated_here_refuses() {
    let _one = booking();
    // A real allocation that is not ours: it must survive the refusal.
    // SAFETY: a fresh allocation, released below.
    let foreign = unsafe {
        VirtualAlloc(
            std::ptr::null(),
            0x10000,
            MEM_RESERVE | MEM_COMMIT,
            PAGE_READWRITE,
        )
    };
    assert!(!foreign.is_null());
    assert_eq!(
        refusal_name(release(foreign as usize, 0, 0x8000)),
        "cpu-heap-unknown-base"
    );
    assert_eq!(refusal_name(release(0, 0, 0x8000)), "cpu-heap-unknown-base");
    // SAFETY: the allocation made above, still ours.
    assert_ne!(unsafe { VirtualFree(foreign, 0, MEM_RELEASE) }, 0);
}

#[test]
fn the_rows_parse_and_every_digest_matches_its_bytes() {
    let table = table();
    assert!(table.verify_sites().is_empty());
    let rows: Vec<_> = table.by_seam(SEAM).collect();
    assert_eq!(rows.len(), 16);
    for row in &rows {
        assert_eq!(
            row.blake3,
            blake3::hash(&row.bytes).to_hex().to_string(),
            "{}",
            row.name
        );
        assert!(!row.fields.contains_key("lever"));
    }
    let forms = |form: &str| {
        rows.iter()
            .filter(|row| row.fields["form"].as_str() == Some(form))
            .count()
    };
    assert_eq!(forms("call-redirect"), 4);
    assert_eq!(forms("range-jmp"), 1);
    assert_eq!(forms("block-alloc-call"), 1);
    assert_eq!(forms("heap-construct-call"), 1);
    assert_eq!(forms("indirect-call-redirect"), 9);
    assert!(table.image.is_known());
}

/// A committed buffer standing in for the loaded image, with the rows' bytes
/// written at their RVAs.
struct FakeImage {
    base: usize,
    len: usize,
}

impl FakeImage {
    fn new(table: &SiteTable) -> FakeImage {
        let len = 0x0222_0000;
        // SAFETY: a fresh read-write allocation of `len` bytes.
        let base = unsafe {
            VirtualAlloc(
                std::ptr::null(),
                len,
                MEM_RESERVE | MEM_COMMIT,
                PAGE_READWRITE,
            )
        } as usize;
        assert_ne!(base, 0);
        for row in table.by_seam(SEAM) {
            let at = base + row.rva.unwrap() as usize;
            // SAFETY: inside the allocation.
            unsafe {
                std::ptr::copy_nonoverlapping(row.bytes.as_ptr(), at as *mut u8, row.bytes.len())
            };
        }
        FakeImage { base, len }
    }

    fn bytes(&self) -> &[u8] {
        // SAFETY: the committed allocation.
        unsafe { std::slice::from_raw_parts(self.base as *const u8, self.len) }
    }

    fn at(&self, rva: u64, len: usize) -> &[u8] {
        &self.bytes()[rva as usize..rva as usize + len]
    }
}

impl Drop for FakeImage {
    fn drop(&mut self) {
        // SAFETY: the allocation made in `new`.
        unsafe { VirtualFree(self.base as *mut c_void, 0, MEM_RELEASE) };
    }
}

#[test]
fn a_byte_mismatch_refuses_and_patches_nothing() {
    let _one = booking();
    let table = table();
    let image = FakeImage::new(&table);
    let last = table.by_seam(SEAM).last().unwrap();
    // SAFETY: inside the allocation.
    unsafe { ((image.base + last.rva.unwrap() as usize + 3) as *mut u8).write(0x77) };
    let before = image.bytes().to_vec();
    let refusal = install_table(&table, image.base, &table.image.clone_identity()).unwrap_err();
    assert_eq!(refusal.name(), "cpu-heap-site-bytes");
    assert_eq!(image.bytes(), &before[..], "no site was patched");
}

#[test]
fn another_image_refuses_before_reading_the_code() {
    let _one = booking();
    let table = table();
    let image = FakeImage::new(&table);
    let mut other = table.image.clone_identity();
    other.blake3 = "0".repeat(64);
    let before = image.bytes().to_vec();
    assert_eq!(
        install_table(&table, image.base, &other)
            .unwrap_err()
            .name(),
        "cpu-heap-image-mismatch"
    );
    assert_eq!(image.bytes(), &before[..]);
}

#[test]
fn install_patches_every_site_and_leaves_the_rest() {
    let _one = booking();
    let table = table();
    let image = FakeImage::new(&table);
    let before = image.bytes().to_vec();
    install_table(&table, image.base, &table.image.clone_identity()).expect("installed");
    let after = image.bytes();
    let mut touched = 0;
    for row in table.by_seam(SEAM) {
        let rva = row.rva.unwrap();
        let new = image.at(rva, row.bytes.len());
        assert_ne!(new, &row.bytes[..], "{} was patched", row.name);
        match row.fields["form"].as_str().unwrap() {
            "call-redirect" | "block-alloc-call" | "heap-construct-call" => assert_eq!(new[0], 0xE8),
            "range-jmp" => assert_eq!(new, [0xE9, 0x91, 0, 0, 0]),
            _ => {
                assert_eq!(new[0], 0xE8);
                assert_eq!(new[5], 0x90);
            }
        }
        touched += row.bytes.len();
    }
    let changed = before.iter().zip(after).filter(|(a, b)| a != b).count();
    assert!(changed <= touched, "only the rows' windows changed");
    assert_eq!(arena_site_rva(0), 0x1e1d181);
    let commits: Vec<Commit> = (0..ARENA_SITES).map(|n| install::arena_site(n).2).collect();
    assert_eq!(commits, [Commit::Whole, Commit::Whole, Commit::OnFirstUse, Commit::OnAllocation], "slots 4 and 2 only");
}

fn arena_site_rva(index: usize) -> usize {
    install::arena_site(index).0
}

trait CloneIdentity {
    fn clone_identity(&self) -> ImageIdentity;
}

impl CloneIdentity for ImageIdentity {
    fn clone_identity(&self) -> ImageIdentity {
        ImageIdentity {
            blake3: self.blake3.clone(),
            sha256: self.sha256.clone(),
            size: self.size,
        }
    }
}

#[test]
fn a_row_of_another_seam_refuses_and_patches_nothing() {
    let _one = booking();
    let mut table = table();
    table.sites.last_mut().unwrap().seam = "create/other".to_owned();
    let image = FakeImage::new(&table);
    let before = image.bytes().to_vec();
    let refusal = install_table(&table, image.base, &table.image.clone_identity()).unwrap_err();
    assert_eq!(refusal.name(), "cpu-heap-site-row");
    assert_eq!(image.bytes(), &before[..], "no site was patched");
}

/// `(committed bytes, reserved bytes)` of the allocation at `base`.
fn committed(base: usize, size: usize) -> usize {
    use windows_sys::Win32::System::Memory::{MEMORY_BASIC_INFORMATION, VirtualQuery};
    let (mut at, mut sum) = (base, 0);
    while at < base + size {
        // SAFETY: a plain query of this process's address space.
        let info = unsafe {
            let mut info: MEMORY_BASIC_INFORMATION = std::mem::zeroed();
            assert_ne!(VirtualQuery(at as *const c_void, &mut info, size_of::<MEMORY_BASIC_INFORMATION>()), 0);
            info
        };
        assert_eq!(info.AllocationBase as usize, base);
        if info.State == MEM_COMMIT {
            sum += info.RegionSize;
        }
        at += info.RegionSize;
    }
    sum
}

/// A stand-in for the engine's block allocator: the arena base at `+0x20`,
/// the state at `+0x38` with the next offset in it.
#[repr(C, align(16))]
struct Allocator([u8; 0x80]);

extern "system" fn bump_state_alloc(state: *mut u8, size: u64, alignment: u64) -> u64 {
    // SAFETY: the state of the local allocator.
    unsafe {
        let next = state.cast::<u64>();
        let at = next.read().next_multiple_of(alignment.max(1));
        if at + size > 32 << 20 {
            return 0xFFFF_FFFF;
        }
        next.write(at + size);
        at
    }
}

/// The whole life of the block arena, in one test (the process has one).
#[test]
fn the_block_arena_commits_what_its_allocator_hands_out_and_nothing_else() {
    let _one = booking();
    use on_demand::{BLOCK_ARENA, CHUNK, Committed, block_state_alloc, set_state_alloc};
    let size = 32 << 20;
    set_state_alloc(bump_state_alloc as *const () as usize);
    for _ in 0..50 {
        let base = alloc(Commit::OnAllocation, 0, size, 0x2000_3000, 0x283, 0x2404).expect("reserved") as usize;
        assert_eq!(base % ARENA_ALIGNMENT, 0);
        assert_eq!(committed(base, size), 0, "a reservation costs no commit");
        assert_eq!(refusal_name(BLOCK_ARENA.accepts(size)), "cpu-heap-block-arena-second");

        let mut allocator = Allocator([0; 0x80]);
        // SAFETY: inside the local allocator.
        unsafe { allocator.0.as_mut_ptr().add(0x20).cast::<usize>().write(base) };
        // SAFETY: as above.
        let state = unsafe { allocator.0.as_mut_ptr().add(0x38) };
        // SAFETY: the state of the local allocator.
        let take = |bytes: u64, align: u64| unsafe { block_state_alloc(state, bytes, align) };
        assert_eq!(take(100, 16), 0);
        assert_eq!(committed(base, size), CHUNK);
        let second = take(3 * CHUNK as u64, 0x10000) as usize;
        assert_eq!(committed(base, size), 4 * CHUNK, "the chunks the range touches");
        // SAFETY: the ranges just committed.
        unsafe {
            (base as *mut u8).write(1);
            ((base + second + 3 * CHUNK - 1) as *mut u8).write(1);
        }
        assert_eq!(take(1, 16) as usize, second + 3 * CHUNK);
        assert_eq!(committed(base, size), 4 * CHUNK, "a range inside committed chunks costs nothing");
        assert_eq!(take(size as u64, 16), 0xFFFF_FFFF, "the engine's own full answer passes through");
        assert_eq!(committed(base, size), 4 * CHUNK);

        // Another allocator's range is not this arena's.
        assert_eq!(BLOCK_ARENA.cover(base + 0x1000, 0, 16).unwrap(), 0);
        assert_eq!(BLOCK_ARENA.cover(base, size - 1, 2).unwrap_err().name(), "cpu-heap-block-range-outside");
        release(base, 0, 0x8000).expect("released whole");
        assert_eq!(BLOCK_ARENA.cover(base, 0, 16).unwrap(), 0, "forgotten with its arena");
    }
    assert!(!arenas().iter().any(|(_, held)| *held == size), "every arena went back");
    assert_eq!(refusal_name(Committed::new().accepts(on_demand::MAX_ARENA + 1)), "cpu-heap-block-arena-size");
}

/// Stand-ins for the engine's heap: the constructor writes the table and one
/// header at the arena's base, the allocation answers from the arena.
static mut ENGINE_TABLE: [usize; 1 + first_use::METHODS] = [0x55; 1 + first_use::METHODS];

fn engine_table() -> usize {
    // SAFETY: the address only.
    unsafe { (&raw const ENGINE_TABLE).cast::<usize>().add(1) as usize }
}

unsafe extern "system" fn heap_construct(object: *mut usize, arena: usize, size: usize) -> usize {
    // SAFETY: the test's object and its arena's first page.
    unsafe {
        object.write(engine_table());
        object.add(1).write(arena);
        object.add(2).write(size);
        if arena != 0 {
            (arena as *mut u8).add(16).cast::<u32>().write(1);
        }
    }
    7
}

unsafe extern "system" fn heap_allocate(object: *mut usize, size: u64, alignment: u64) -> *mut c_void {
    // SAFETY: the test's object; the header is written at the far end, as a
    // split of the one free block does.
    unsafe {
        let end = object.add(1).read() + object.add(2).read();
        let at = (end - size as usize) & !(alignment as usize - 1);
        (at as *mut u8).sub(16).write(1);
        at as *mut c_void
    }
}

/// The whole life of a heap that waits for its first block (one a process).
#[test]
fn a_heap_that_waits_is_committed_by_its_first_block_and_no_other_heap_is_touched() {
    let _one = booking();
    use first_use::{FIRST_PAGE, construct, set_engine};
    // SAFETY: only this test writes the table, under the booking lock.
    unsafe { (engine_table() as *mut usize).write(heap_allocate as *const () as usize) };
    set_engine(heap_construct as *const () as usize, heap_allocate as *const () as usize, engine_table());
    let size = 32 << 20;
    type Method = unsafe extern "system" fn(*mut usize, u64, u64) -> *mut c_void;
    for _ in 0..50 {
        let base = alloc(Commit::OnFirstUse, 0, size, 0x2000_3000, 0x183, 0x22004).expect("reserved") as usize;
        assert_eq!(committed(base, size), FIRST_PAGE, "the constructor's page alone");
        assert!(committed_bytes() < size);
        assert_eq!(
            alloc(Commit::OnFirstUse, 0, size, 0x2000_3000, 0x183, 0x22004).unwrap_err().name(),
            "cpu-heap-first-use-second-arena"
        );
        let (mut other, mut heap) = ([0usize; 4], [0usize; 4]);
        // SAFETY: local objects, the arena above; the second has no arena.
        unsafe {
            assert_eq!(construct(other.as_mut_ptr(), 0, size), 7);
            assert_eq!(construct(heap.as_mut_ptr(), base, size), 7);
        }
        assert_eq!(other[0], engine_table(), "another heap keeps the engine's table");
        assert_ne!(heap[0], engine_table());
        // SAFETY: the object's table: the word before it, then its methods.
        let own = unsafe { std::slice::from_raw_parts((heap[0] as *const usize).sub(1), 1 + first_use::METHODS) };
        assert!(own.iter().enumerate().all(|(index, method)| index == 1 || *method == 0x55), "the other methods are the engine's");
        // SAFETY: method 0 of the prepared object, called as the engine does.
        let block = unsafe { std::mem::transmute::<usize, Method>(own[1])(heap.as_mut_ptr(), 100, 16) } as usize;
        assert_eq!(block, (base + size - 100) & !15);
        assert_eq!(committed(base, size), size, "whole after the first block");
        assert_eq!(heap[0], engine_table(), "from now on the engine's own table");
        release(base, 0, 0x8000).expect("released whole");
    }
    // Released while still waiting: forgotten, so the next one is accepted.
    let base = alloc(Commit::OnFirstUse, 0, size, 0x2000_3000, 0x183, 0x22004).expect("reserved") as usize;
    release(base, 0, 0x8000).expect("released while waiting");
    assert!(first_use::accepts().is_ok());
}

#[test]
fn a_heap_with_another_method_table_stops_by_name() {
    let _one = booking();
    first_use::set_engine(heap_construct as *const () as usize, heap_allocate as *const () as usize, engine_table() + 8);
    let base = alloc(Commit::OnFirstUse, 0, 1 << 20, 0x2000_3000, 0x183, 0x22004).expect("reserved") as usize;
    let mut heap = [0usize; 4];
    let stopped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        // SAFETY: a local object and the arena above. The Rust body is called
        // through a Rust frame that catches the stop.
        unsafe { first_use::prepare(heap.as_mut_ptr(), base) }
    }));
    release(base, 0, 0x8000).expect("released");
    assert!(stopped.is_err());
}
