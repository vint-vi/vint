//! The heap registry's slot reuse and its lock-free read.

use super::*;

fn range(cpu_start: usize, gpu_start: Option<u64>) -> HeapRange {
    HeapRange { cpu_start, count: 8, increment: 32, heap_type: 0, gpu_start, words: crate::descriptor::view_word::WordTable::NONE }
}

#[test]
fn a_retired_slot_is_reused_and_reads_the_new_range() {
    let slots = [const { Slot::new() }; 2];
    assert_eq!(free_index(&slots, 0), Some(0));
    slots[0].write(range(0x1000, None));
    slots[1].write(range(0x2000, Some(0x9000)));
    assert_eq!(free_index(&slots, 2), None, "both live: full");
    slots[0].live.store(false, Ordering::Release);
    assert_eq!(slots[0].read(), None, "a retired slot names nothing");
    assert_eq!(free_index(&slots, 2), Some(0), "the retired index is reused");
    slots[0].write(range(0x3000, Some(0x7000)));
    assert_eq!(slots[0].read(), Some(range(0x3000, Some(0x7000))));
    assert_eq!(slots[1].read(), Some(range(0x2000, Some(0x9000))));
}

#[test]
fn a_long_session_of_heap_churn_reuses_slots_and_the_title_bound_fits() {
    let slots = [const { Slot::new() }; MAX_HEAPS];
    let mut len = 0;
    // The title's live heaps, then many create/release rounds of one more:
    // the table never passes the live count.
    for i in 0..TITLE_HEAPS {
        let at = free_index(&slots, len).expect("the title's heaps fit");
        slots[at].write(range(0x10_0000 + i * 0x1000, None));
        len = len.max(at + 1);
    }
    for round in 0..10_000usize {
        let at = free_index(&slots, len).expect("a released heap's slot is reused");
        slots[at].write(range(0x80_0000 + (round % 64) * 0x1000, None));
        len = len.max(at + 1);
        slots[at].live.store(false, Ordering::Release);
    }
    assert_eq!(len, TITLE_HEAPS + 1);
    // Past the bound with every slot live: the invariant stop.
    for i in len..MAX_HEAPS {
        slots[i].write(range(0x40_0000 + i * 0x1000, None));
    }
    for slot in &slots {
        slot.live.store(true, Ordering::Release);
    }
    assert_eq!(free_index(&slots, MAX_HEAPS), None);
}

#[test]
fn an_increment_that_is_no_power_of_two_is_refused_before_the_registry() {
    for increment in [0, 24, 48] {
        let odd = HeapRange { increment, ..range(0x7F20_0000_0000, None) };
        assert_eq!(register(odd), Err(INCREMENT_NOT_POW2));
        assert_eq!(find(odd.cpu_start, 1), None, "a refused heap is not registered");
    }
}

#[test]
fn a_range_holds_whole_descriptors_up_to_its_end() {
    let heap = range(0x1000, Some(0x9000));
    assert!(heap.holds(0x1000, 8) && heap.holds(0x1000 + 7 * 32, 1));
    assert!(!heap.holds(0x1000, 9) && !heap.holds(0x1000 + 8 * 32, 1) && !heap.holds(0x1000 - 32, 1));
    assert!(heap.contains_gpu(0x9000) && heap.contains_gpu(0x9000 + 8 * 32 - 1));
    assert!(!heap.contains_gpu(0x9000 + 8 * 32) && !heap.contains_gpu(0x8FFF));
    assert!(!range(0x1000, None).contains_gpu(0), "a CPU heap has no GPU range");
}

#[test]
fn a_slot_being_rewritten_is_skipped() {
    let slot = Slot::new();
    slot.write(range(0x1000, None));
    slot.seq.fetch_add(1, Ordering::AcqRel);
    assert_eq!(slot.read(), None, "odd sequence: mid-write");
}

#[test]
fn a_reused_slot_that_outgrows_its_words_gets_a_new_table() {
    // Addresses no real heap takes; the registry is process-global.
    let small = HeapRange { cpu_start: 0x7F00_0000_0000, count: 4, ..range(0, None) };
    let index = register(small).expect("registered");
    let held = find(small.cpu_start, 1).expect("small").words;
    // A slot another test retired may hand over its own larger table.
    assert!(held.len() >= 4);
    held.set(1, 9);
    retire(index);
    assert_eq!(find(small.cpu_start, 1), None, "a retired heap names nothing");
    let large = HeapRange { cpu_start: 0x7F10_0000_0000, count: 64, ..range(0, None) };
    let again = register(large).expect("registered");
    let words = find(large.cpu_start + 63 * 32, 1).expect("large").words;
    assert!(words.len() >= 64, "the slot holds a table of the new size");
    assert_eq!(words.get(1), 0, "a new heap starts with no words");
    assert_eq!(find(large.cpu_start + 63 * 32, 2), None, "past the end");
    assert_eq!(find(large.cpu_start + 33, 1), None, "off a descriptor boundary");
    retire(again);
}

/// The programs' index arithmetic on a sampler table's word names the native
/// descriptor the handle and the entry name, whatever its size.
#[test]
fn a_sampler_tables_word_and_the_programs_offsets_name_the_native_descriptor() {
    for native in crate::gpu_build::SAMPLER_SIZES {
        for table in [0, 1, 67, 127] {
            for entry in [0, 1, 5] {
                let word = sampler_word(table * native, native);
                assert_eq!((word + entry * 16) >> 4, table + entry);
            }
        }
    }
}
