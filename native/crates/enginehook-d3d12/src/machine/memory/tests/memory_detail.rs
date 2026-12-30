use super::*;
use crate::residency::MemorySegment;

const GIB: u64 = 1 << 30;

fn key(kind: &'static str, class: HeapKind, category: HeapCategory, dedicated: bool) -> Key {
    Key { kind, class: Some(class), category: Some(category), dedicated }
}

#[test]
fn the_breakdown_names_dedicated_creators_and_what_is_left_unexplained() {
    let big = key("tex", HeapKind::Default, HeapCategory::Written, true);
    let detail = Detail {
        entries: 3,
        retiring_bytes: 0,
        dedicated_bytes: 2 * GIB,
        groups: vec![
            Group { key: big, count: 1, gpu_bytes: 2 * GIB, cpu_bytes: 0 },
            Group {
                key: Key { kind: "accel-bottom", class: None, category: None, dedicated: false },
                count: 1,
                gpu_bytes: GIB,
                cpu_bytes: GIB / 4,
            },
        ],
        waiting: Waiting { count: 3, bytes: GIB / 4, peak: GIB / 2 },
        targets: Vec::new(),
        creators: vec![CreatorRow { name: "title+0x10".into(), class: Some(HeapKind::Default), count: 1, gpu_bytes: 2 * GIB, cpu_bytes: 0 }],
        dedicated: vec![DedicatedRow { gpu_bytes: 2 * GIB, key: big, plan: "texture".into(), creator: "title+0x10".into() }],
    };
    let video = VideoMemory {
        local: MemorySegment { budget: 20 * GIB, usage: 10 * GIB, ..Default::default() },
        shared: MemorySegment { budget: 16 * GIB, usage: 2 * GIB, ..Default::default() },
    };
    let readings = Readings {
        video: Some(&video),
        heap_bytes: 6 * GIB,
        rows: &[],
        dedicated: &[(HeapKind::Default, 3 * GIB), (HeapKind::Upload, GIB / 2)],
    };
    let (line, tsv) = render(&detail, &readings, 7);
    assert!(line.starts_with("mem-detail entries=3"), "{line}");
    assert!(line.contains("tex.def.written.ded=1/2.00"), "{line}");
    assert!(line.contains("ded.total=3.50 ded.booked=2.00 ded.unbooked=1.50"), "{line}");
    assert!(line.contains("[2.00GiB tex.def.written.ded texture by title+0x10]"), "{line}");
    // 10 GiB local - 6 GiB heaps = 4 outside, of which 1 is a committed structure.
    assert!(line.contains("outside=4.00 outside.accel=1.00 outside.driver=3.00"), "{line}");
    assert!(line.contains(" accel.waiting=3/0.25"), "{line}");
    let waiting = format!("7\tstructures\tfreed-waiting\t3\t{}\tpeak={}", GIB / 4, GIB / 2);
    assert!(tsv.lines().any(|l| l == waiting), "{tsv}");
    assert!(line.contains("shared=2.00 shared.pools=0.00 shared.ded=0.50"), "{line}");
    assert!(tsv.lines().any(|l| l.starts_with("7\tdedicated\ttex.def.written.ded\t1\t")), "{tsv}");
}

#[test]
fn each_pool_says_what_it_holds_and_what_a_few_ranges_keep() {
    let rows = [CategoryStats {
        class: Some(HeapKind::Default),
        category: Some(HeapCategory::Textures),
        heap_bytes: 4 * GIB,
        used_bytes: 2 * GIB,
        blocks: 64,
        empty_blocks: 1,
        sparse_blocks: 20,
        sparse_free_bytes: GIB,
    }];
    let detail = Detail { entries: 5, retiring_bytes: 9, ..Default::default() };
    let readings = Readings { video: None, heap_bytes: 0, rows: &rows, dedicated: &[] };
    let (_, tsv) = render(&detail, &readings, 7);
    let expected = format!(
        "7\tpool\tdef.tex\t64\t{}\tused={} empty-blocks=1 sparse-blocks=20 sparse-free={GIB}",
        4 * GIB,
        2 * GIB
    );
    assert!(tsv.lines().any(|l| l == expected), "{tsv}");
    assert!(tsv.lines().any(|l| l == "7\tbook-total\tentries\t5\t0\t"), "{tsv}");
    assert!(tsv.lines().any(|l| l == "7\tbook-total\tretiring\t0\t9\t"), "{tsv}");
}

#[test]
fn a_creation_site_counts_made_and_the_drop_takes_the_live_total_back() {
    if !enginehook_telemetry::enabled() {
        return;
    }
    let live = || TALLIES[Origin::StageUpload as usize].live_bytes.load(Ordering::Relaxed);
    let before = live();
    made(Origin::StageUpload, 4096);
    assert_eq!(live(), before + 4096);
    released(Origin::StageUpload, 4096);
    assert_eq!(live(), before);
}

#[test]
fn cache_rows_name_each_registered_cache_with_count_bytes_and_note() {
    let caches = [
        CacheReading { name: "pso.live", count: 74_407, bytes: 0, note: "orphaned=12".into() },
        CacheReading { name: "pso.library-blob", count: 1, bytes: GIB / 2, note: String::new() },
    ];
    let (line, tsv) = render_caches(&caches, 7);
    assert_eq!(line, " caches: pso.live=n74407/0.000GiB(orphaned=12) pso.library-blob=n1/0.500GiB");
    assert_eq!(tsv, "7\tcache\tpso.live\t74407\t0\torphaned=12\n7\tcache\tpso.library-blob\t1\t536870912\t\n");
}

#[test]
fn a_reader_registered_twice_is_read_once() {
    fn reader() -> Vec<CacheReading> {
        vec![CacheReading { name: "test.once", count: 1, bytes: 1, note: String::new() }]
    }
    register_cache(reader);
    register_cache(reader);
    assert_eq!(read_caches().iter().filter(|c| c.name == "test.once").count(), 1);
}

/// The caller (the present thread) only queues the report: the book walk
/// runs on the report's thread.
#[test]
fn a_due_breakdown_is_built_off_the_calling_thread() {
    static BUILT_ON: OnceLock<std::thread::ThreadId> = OnceLock::new();
    set_provider(|| {
        let _ = BUILT_ON.set(std::thread::current().id());
        None
    });
    maybe_emit(u64::MAX - 1, &Readings { video: None, heap_bytes: 0, rows: &[], dedicated: &[] });
    assert_ne!(*BUILT_ON.wait(), std::thread::current().id());
}

/// A structure placed in the allocator's heaps is already in `heap_bytes`:
/// it must not be taken from the usage outside them a second time.
#[test]
fn a_placed_structure_is_not_memory_outside_the_allocator() {
    let placed = key("accel-bottom", HeapKind::Default, HeapCategory::Accel, true);
    let detail = Detail { groups: vec![Group { key: placed, count: 1, gpu_bytes: GIB, cpu_bytes: 0 }], ..Default::default() };
    let video = VideoMemory { local: MemorySegment { budget: 20 * GIB, usage: 5 * GIB, ..Default::default() }, shared: MemorySegment::default() };
    let (line, _) = render(&detail, &Readings { video: Some(&video), heap_bytes: 3 * GIB, rows: &[], dedicated: &[] }, 7);
    assert!(line.contains("accel-bottom.def.accel.ded=1/1.00"), "{line}");
    assert!(line.contains("outside=2.00 outside.accel=0.00 outside.driver=2.00"), "{line}");
}
