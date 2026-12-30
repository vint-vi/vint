//! The commit breakdown: grouping, owners, and the live walk.

use super::commit::*;
use super::{Region, STATE_COMMIT, STATE_RESERVE};

const RW: u32 = 4;

fn region(alloc_base: usize, base: usize, size: usize, protect: u32, state: u32) -> Region {
    Region { base, alloc_base, size, protect, state }
}

#[test]
fn an_allocation_is_one_block_whatever_its_regions() {
    let regions = [
        region(0x10000, 0x10000, 0x3000, RW, STATE_COMMIT),
        region(0x10000, 0x13000, 0x5000, 0, STATE_RESERVE),
        region(0x10000, 0x18000, 0x1000, RW | 0x100, STATE_COMMIT),
        region(0x20000, 0x20000, 0x9000, 0, STATE_RESERVE),
        region(0x40000, 0x40000, 0x1000, 0, STATE_RESERVE),
        region(0x40000, 0x41000, 0x2000, RW | 0x400, STATE_COMMIT),
    ];
    let got = blocks(&regions, &mut |r| r.size as u64 / 2);
    assert_eq!(got, [
        Block { base: 0x10000, start: 0x10000, commit: 0x4000, first: 0x3000, video: false, guard: true, resident: 0x2000, protect: RW },
        Block { base: 0x40000, start: 0x41000, commit: 0x2000, first: 0x2000, video: true, guard: false, resident: 0x1000, protect: RW | 0x400 },
    ]);
}

#[test]
fn the_owner_rows_add_up_to_the_process_total() {
    let block = |base, commit| Block { base, start: base, commit, first: commit, resident: commit as u64 / 2, ..Block::default() };
    let all = [
        block(1, 100),
        block(2, 50),
        Block { video: true, ..block(3, 1000) },
        block(4, 6),
        Block { guard: true, ..block(5, 8) },
        block(6, 20),
    ];
    let known = |base| (base == 1).then(|| "cpu-heap-arenas".to_string());
    let read = |base| match base {
        2 => Some([9, 9, 0xFFEE_FFEE, 0, 0, 77]),
        4 => Some([9, 9, 0xFFEE_FFEE, 0, 0, 78]),
        _ => None,
    };
    let mapped = vec![line("mapped", "files", 3, 900).resident(300), line("owner", "image-pages-written", 1, 4).resident(4)];
    let whole = Whole { private: 1200, working_set: 900 };
    let lines = breakdown(&all, mapped, whole, true, &|b| owner(b, 77, &known, &read));
    let bytes = |name: &str| lines.iter().find(|l| l.name == name).map(|l| l.bytes);
    assert_eq!(bytes("video-memory"), Some(1000));
    assert_eq!(bytes("cpu-heap-arenas"), Some(100));
    assert_eq!((bytes("process-heap"), bytes("other-heaps"), bytes("thread-stacks")), (Some(50), Some(6), Some(8)));
    let owners: u64 = lines.iter().filter(|l| l.section == "owner").map(|l| l.bytes).sum();
    assert_eq!(owners + bytes("not-walked").unwrap(), 1200);
    let held: u64 = lines.iter().filter(|l| l.section != "total").filter_map(|l| l.resident).sum();
    let of = |name: &str| lines.iter().find(|l| l.name == name).and_then(|l| l.resident).unwrap();
    assert_eq!(held + of("not-walked"), 900);
    // What no row names, and the allocation without an owner.
    assert_eq!((bytes("unexplained"), of("unexplained")), (Some(12 + 20), of("not-walked") + 10));
    assert_eq!((bytes("walked-over"), of("walked-over")), (Some(0), 0));
    assert_eq!(tsv(30.4, &lines[..1]), "30\ttotal\tprivate\t1\t1200\t900\n");
    assert_eq!(tsv(30.4, &[line("count", "threads", 2, 0)]), "30\tcount\tthreads\t2\t0\t\n");
}

#[test]
fn the_machine_rows_add_up_to_the_physical_memory() {
    let sum = |p: &Physical| {
        let rows = machine(p);
        let of = |name: &str| rows.iter().find(|l| l.name == name).unwrap().bytes;
        (rows.iter().skip(1).filter(|l| l.name != "named-over").map(|l| l.bytes).sum::<u64>(), of("rest"), of("named-over"))
    };
    let p = Physical { total: 100, this: 40, video: 5, others: 20, compressed: 3, kernel: 7, available: 15 };
    assert_eq!(sum(&p), (100, 10, 0));
    // Two readings a moment apart: the excess is shown.
    assert_eq!(sum(&Physical { available: 30, ..p }), (105, 0, 5));
}

/// The two heap layouts, read from this machine's own heap; and a block that
/// is given back leaves its row.
#[cfg(windows)]
#[test]
fn the_live_walk_names_the_heaps_blocks() {
    use super::{commit_pass, sys};
    use windows_sys::Win32::System::Memory::{HeapAlloc, HeapFree, MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree};
    const SIZE: usize = 96 << 20;
    let heap = sys::process_heap();
    let find = |lines: &[Line], name: &str| lines.iter().find(|l| l.section == "owner" && l.name == name).map_or(0, |l| l.bytes as usize);
    let before = commit_pass::lines(1, true, true, &[]);
    assert!(find(&before, "process-heap") > 0);
    // SAFETY: the blocks are made and freed here and nothing else uses them.
    unsafe {
        for _ in 0..3 {
            let large = HeapAlloc(heap as _, 0, SIZE);
            let block = VirtualAlloc(std::ptr::null(), SIZE, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE);
            assert!(!large.is_null() && !block.is_null());
            let during = commit_pass::lines(1, false, false, &[]);
            assert!(find(&during, "heap-large-blocks") >= SIZE, "{during:?}");
            assert!(find(&during, "unowned 64M-256M") >= SIZE, "{during:?}");
            assert_ne!(HeapFree(heap as _, 0, large), 0);
            assert_ne!(VirtualFree(block, 0, MEM_RELEASE), 0);
        }
    }
    // The other tests of this process make and free large blocks meanwhile, so
    // one walk of a few has to come out right.
    let held = |lines: &[Line], name: &str| lines.iter().find(|l| l.section == "total" && l.name == name).unwrap().resident.unwrap();
    let mut walks = (0..20).map(|_| {
        std::thread::sleep(std::time::Duration::from_millis(100));
        commit_pass::lines(1, false, true, &[])
    });
    // A block given back leaves its row, and the working set closes: what no
    // row saw is small.
    let after = walks.find(|after| {
        find(after, "unowned 64M-256M") < find(&before, "unowned 64M-256M") + SIZE && held(after, "not-walked") * 10 < held(after, "private")
    });
    let after = after.expect("no walk closes");
    let count = |name: &str| after.iter().find(|l| l.name == name).unwrap().count;
    assert!(count("handles") > 0 && count("threads") == 1);
    let allocated = before.iter().find(|l| l.name == "process-heap-allocated").unwrap().bytes;
    let committed = before.iter().find(|l| l.name == "process-heap-committed").unwrap().bytes;
    assert!(0 < allocated && allocated <= committed);
}

/// What one pass costs, with and without the bytes in RAM, over 1 GiB in RAM
/// and 8 GiB only committed: run by name with `--ignored --nocapture`, in an
/// optimised build.
#[cfg(windows)]
#[test]
#[ignore = "a benchmark"]
fn the_cost_of_a_walk() {
    use super::commit_pass;
    use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree};
    let make = |size: usize| {
        // SAFETY: a fresh allocation, released below.
        let block = unsafe { VirtualAlloc(std::ptr::null(), size, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) };
        assert!(!block.is_null());
        block
    };
    let (held, empty) = (make(1 << 30), make(8 << 30));
    // SAFETY: the first block is this size and writable.
    unsafe { std::ptr::write_bytes(held.cast::<u8>(), 1, 1 << 30) };
    for asked in [false, true] {
        let ms: Vec<u128> = (0..5)
            .map(|_| {
                let started = std::time::Instant::now();
                std::hint::black_box(commit_pass::lines(1, false, asked, &[]));
                started.elapsed().as_millis()
            })
            .collect();
        println!("walk of 9 GiB, bytes in RAM asked {asked}: {ms:?} ms");
    }
    // SAFETY: both were made above.
    unsafe { (VirtualFree(held, 0, MEM_RELEASE), VirtualFree(empty, 0, MEM_RELEASE)) };
}

#[test]
fn video_allocations_are_counted_by_size() {
    let block = |base, commit, video| Block { base, start: base, commit, video, resident: 4096, ..Block::default() };
    let blocks = [block(1, 2 << 20, true), block(2, 2 << 20, true), block(3, 3 << 20, true), block(4, 8192, true), block(5, 9 << 20, false)];
    let rows = video_sizes(&blocks, 2, true);
    let read: Vec<_> = rows.iter().map(|r| (r.name.as_str(), r.count, r.bytes, r.resident)).collect();
    assert_eq!(read, [("video-blocks 2048 KiB", 2, 4 << 20, Some(8192)), ("video-blocks 3072 KiB", 1, 3 << 20, Some(4096))]);
}
