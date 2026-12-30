use super::ProcMem;
use super::categories::{COUNTS, Machine, Reading, compression_store, count_row, rows, tsv};

fn reading() -> Reading {
    Reading {
        video_local: 14_000,
        video_shared: 2_200,
        cpu_arenas: 2_600,
        chunks_a: 700,
        chunks_b: 600,
        chunks_cached: 60,
        descriptors: 250,
        title_blocks: 30,
        sources_idle: 64,
        sources_out: 10,
        audio: 400,
        own_heap: 900,
    }
}

#[test]
fn the_private_rows_add_up_to_the_process() {
    let memory = ProcMem { private: 29_000, working_set: 13_000, private_working_set: 12_000, ..ProcMem::default() };
    let rows = rows(&reading(), &memory, &Machine::default());
    let sum: i64 = rows.iter().filter(|r| r.0 == "private").map(|r| r.2).sum();
    assert_eq!(sum, 29_000);
    let of = |name: &str| rows.iter().find(|r| r.0 == "private" && r.1 == name).unwrap().2;
    assert_eq!(of("video-shared"), 1_950, "the descriptor regions are counted once");
    assert_eq!(of("own-heap-other"), 426);
    assert_eq!(of("rest"), 29_000 - 14_000 - 2_200 - 2_600 - 1_360 - 30 - 900);
}

#[test]
fn a_negative_remainder_is_shown() {
    let memory = ProcMem { private: 1_000, ..ProcMem::default() };
    let rows = rows(&reading(), &memory, &Machine { compressed: Some(5), ..Machine::default() });
    assert!(rows.iter().any(|r| r.1 == "rest" && r.2 < 0));
    assert!(tsv(1.0, &rows).contains("1.0\tmachine\tcompressed\t5\n"));
}

#[test]
fn the_compression_store_is_found_by_name() {
    const BASE: usize = 0x5000_0000;
    let mut list = vec![0u8; 0x400];
    let mut put = |at: usize, bytes: &[u8]| list[at..at + bytes.len()].copy_from_slice(bytes);
    let name: Vec<u8> = "Memory Compression".encode_utf16().flat_map(u16::to_le_bytes).collect();
    // First record: no name; second: the store.
    put(0, &0x200u32.to_le_bytes());
    put(0x200 + 0x38, &(name.len() as u16).to_le_bytes());
    put(0x200 + 0x40, &((BASE + 0x380) as u64).to_le_bytes());
    put(0x200 + 0x90, &123_456u64.to_le_bytes());
    put(0x380, &name);
    assert_eq!(compression_store(&list, BASE), Some(123_456));
    assert_eq!(compression_store(&list, BASE + 0x1000), None, "a name outside the list is no name");
    assert_eq!(compression_store(&[], BASE), None);
}

/// A counter whose list the dump does not hold would read as "never".
#[test]
fn every_counter_the_report_reads_is_in_a_list() {
    for (row, counter) in COUNTS {
        assert!(crate::measure::counters_dump::events(counter).is_some(), "{row}: no list holds {counter}");
    }
    assert_eq!(crate::measure::counters_dump::events("no/such-counter"), None);
    assert_eq!(count_row("x", None), ("error", "x", -1));
    assert_eq!(count_row("x", Some(3)), ("count", "x", 3));
}
