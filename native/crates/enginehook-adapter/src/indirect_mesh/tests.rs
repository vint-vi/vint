//! The host-record mesh-execute rows: decode, the shape between them, the
//! buffer checks, the ring's reset records and the named refusals.

use enginehook_seam::sitetable::SiteTable;

use super::install::{
    BATCH_TASKS, HOST_GROUPS, Row, TASK_MESHLETS, TITLE_TASKS, call_target, decode, lea_target, load_target, shape,
    store_target, tasks_load,
};
use super::*;

const ROWS: &str = include_str!("../../sites/indirect-mesh.toml");

fn table() -> SiteTable {
    SiteTable::parse(ROWS).expect("the rows parse")
}

fn rows(table: &SiteTable) -> Vec<Row<'_>> {
    table.sites.iter().map(|s| decode(s).unwrap()).collect()
}

fn named<'a>(table: &'a SiteTable, name: &str) -> &'a enginehook_seam::sitetable::SiteEntry {
    table.sites.iter().find(|s| s.name == name).expect("the row exists")
}

#[test]
fn the_rows_decode_and_have_their_shape() {
    let table = table();
    assert!(table.verify_sites().is_empty());
    assert_eq!(table.sites.len(), 19);
    let rows = rows(&table);
    assert!(shape(&rows).is_ok());
    let writes = rows.iter().filter(|r| r.writes()).count();
    // Tessellation, ring, two arena calls, three creates, two task loads.
    assert_eq!(writes, 9);
}

#[test]
fn the_tessellation_rows_name_the_draw_pass_call_and_the_record_buffer() {
    let table = table();
    let Row::Execute { rva, bytes, execute_rva, buffer_rva } = decode(named(&table, "host_records_execute_call")).unwrap()
    else {
        panic!("the call row")
    };
    assert_eq!((rva, execute_rva, buffer_rva), (0x325b44c, 0x4e33e10, 0x84062a0));
    assert_eq!(call_target(rva, bytes), Some(0x4e33e10));
    let Row::BufferLoad { rva, bytes, buffer_rva } = decode(named(&table, "record_buffer_load")).unwrap() else {
        panic!("the load row")
    };
    assert_eq!(load_target(rva, bytes), Some(buffer_rva));
}

#[test]
fn the_ring_rows_name_the_batch_cull_call_and_the_ring() {
    let table = table();
    let Row::RingExecute { rva, bytes, execute_rva, ring_rva } = decode(named(&table, "ring_execute_call")).unwrap() else {
        panic!("the ring call")
    };
    assert_eq!((rva, execute_rva, ring_rva), (0x325c070, 0x4e33e10, 0x84062f0));
    assert_eq!(call_target(rva, bytes), Some(execute_rva));
    let Row::RingLoad { rva, bytes, .. } = decode(named(&table, "ring_base_load")).unwrap() else { panic!("the lea") };
    assert_eq!(lea_target(rva, bytes), Some(0x84062f0));
    for (i, name) in ["ring_store_0", "ring_store_1", "ring_store_2"].into_iter().enumerate() {
        let Row::RingStore { rva, bytes, slot_rva } = decode(named(&table, name)).unwrap() else { panic!("a store") };
        assert_eq!(store_target(rva, bytes), Some(0x84062f0 + 8 * i));
        assert_eq!(slot_rva, 0x84062f0 + 8 * i);
    }
    for name in ["ring_create_0", "ring_create_1", "ring_create_2"] {
        let Row::RingCreate { create_rva, .. } = decode(named(&table, name)).unwrap() else { panic!("a create") };
        assert_eq!(create_rva, 0x6ebaa0);
    }
}

#[test]
fn the_arena_rows_name_the_pool_call_and_the_batch_call_with_its_direct_draw() {
    let table = table();
    let Row::ArenaExecute { execute_rva, .. } = decode(named(&table, "arena_execute_13f0ec")).unwrap() else {
        panic!("the pool call")
    };
    assert_eq!(execute_rva, 0x555e800);
    let row = decode(named(&table, "arena_execute_6b7d6")).unwrap();
    let Row::ArenaBatchExecute { execute_rva, .. } = row else { panic!("the batch call") };
    assert_eq!(execute_rva, 0x555e800);
    let row = decode(named(&table, "arena_direct_call")).unwrap();
    assert!(!row.writes());
    let Row::ArenaDirect { rva, bytes, direct_rva } = row else { panic!("the direct call") };
    assert_eq!(call_target(rva, bytes), Some(direct_rva));
    assert_eq!(direct_rva, 0x555e640);
    // Another register, another field, another bit.
    for (name, byte) in [("batch_load", 2), ("batch_flag_test", 2), ("batch_flag_test", 6)] {
        let mut table = self::table();
        let at = table.sites.iter().position(|s| s.name == name).unwrap();
        table.sites[at].bytes[byte] ^= 8;
        assert!(decode(&table.sites[at]).is_err(), "{name} {byte}");
    }
}

#[test]
fn only_a_flagged_batch_of_the_awaited_batcher_draws_its_count_directly() {
    use super::batch::{PER_INSTANCE, Run, run};
    let owner = 0x5000_0000;
    assert_eq!(run(PER_INSTANCE, owner, owner, 7), Run::Direct(7));
    assert_eq!(run(PER_INSTANCE | 0x81, owner, owner, 65_535), Run::Direct(65_535));
    assert_eq!(run(PER_INSTANCE, owner, owner, 0), Run::Nothing);
    for x in [0, 7] {
        // A pool record, a pass without a wait, a wait for another batcher.
        assert_eq!(run(!PER_INSTANCE, owner, owner, x), Run::Indirect);
        assert_eq!(run(PER_INSTANCE, 0, owner, x), Run::Indirect);
        assert_eq!(run(PER_INSTANCE, 0, 0, x), Run::Indirect);
        assert_eq!(run(PER_INSTANCE, owner + 8, owner, x), Run::Indirect);
    }
}

#[test]
fn a_call_to_another_function_or_another_target_is_refused() {
    for name in ["host_records_execute_call", "ring_execute_call", "arena_execute_6b7d6", "ring_create_1"] {
        let mut table = table();
        let at = table.sites.iter().position(|s| s.name == name).unwrap();
        table.sites[at].bytes[1] ^= 1;
        assert!(decode(&table.sites[at]).is_err(), "{name}");
    }
    for name in ["record_buffer_load", "ring_base_load", "ring_store_2"] {
        let mut table = table();
        let at = table.sites.iter().position(|s| s.name == name).unwrap();
        table.sites[at].bytes[3] ^= 0x10;
        assert!(decode(&table.sites[at]).is_err(), "{name}");
    }
    // `mov rcx, [rip+d32]` / `lea rcx`: another register.
    assert_eq!(load_target(0x325b434, &[0x48, 0x8B, 0x0D, 0x65, 0xAE, 0x1A, 0x05]), None);
    assert_eq!(lea_target(0x325c04d, &[0x48, 0x8D, 0x0D, 0x9C, 0xA2, 0x1A, 0x05]), None);
}

#[test]
fn rows_that_miss_or_disagree_are_refused() {
    let table = table();
    let all = rows(&table);
    for skip in 0..all.len() {
        let rest: Vec<Row<'_>> = table.sites.iter().enumerate().filter(|(i, _)| *i != skip).map(|(_, s)| decode(s).unwrap()).collect();
        assert!(shape(&rest).is_err(), "row {skip} missing");
    }
    // A store into another slot than its create's turn.
    let mut swapped = rows(&table);
    for row in swapped.iter_mut() {
        if let Row::RingStore { slot_rva, .. } = row {
            *slot_rva ^= 0x10;
        }
    }
    assert!(shape(&swapped).is_err());
    // A second tessellation call.
    let mut doubled = rows(&table);
    doubled.push(decode(named(&table, "host_records_execute_call")).unwrap());
    assert!(shape(&doubled).is_err());
}

#[test]
fn the_ring_argument_splits_into_offset_and_product() {
    assert_eq!(unpack(0x0001_0000_0000_7FE0), (0x7FE0, 0x1_0000));
    assert_eq!(unpack(u64::MAX), (u32::MAX, u32::MAX));
}

#[test]
fn the_product_rows_come_before_the_ring_call_in_their_order() {
    let table = table();
    for name in ["ring_product", "ring_product_use"] {
        let row = decode(named(&table, name)).unwrap();
        assert!(!row.writes(), "{name}");
        let mut other = self::table();
        let at = other.sites.iter().position(|s| s.name == name).unwrap();
        *other.sites[at].bytes.last_mut().unwrap() ^= 1;
        assert!(decode(&other.sites[at]).is_err(), "{name}");
    }
    let mut late = rows(&table);
    for row in &mut late {
        if let Row::RingProduct { rva, .. } = row {
            *rva += 0x200;
        }
    }
    assert!(shape(&late).is_err(), "after the call");
}

#[test]
fn only_the_proven_buffers_pass() {
    assert_eq!(proven_buffer(0x2000_1000, 0x2000_1000), Ok(()));
    assert_eq!(proven_buffer(0x2000_1000, 0x2000_2000), Err(OTHER_BUFFER));
    assert_eq!(proven_buffer(0x2000_1000, 0), Err(OTHER_BUFFER));
    assert_eq!(proven_buffer(0, 0), Err(OTHER_BUFFER));
    let ring = [0x3000_1000, 0x3000_2000, 0x3000_3000];
    for buffer in ring {
        assert_eq!(ring_buffer(buffer, ring), Ok(()));
    }
    assert_eq!(ring_buffer(0x3000_4000, ring), Err(OTHER_RING));
    assert_eq!(ring_buffer(0, [0, 0, 0]), Err(OTHER_RING));
}

#[test]
fn the_ring_starts_at_the_titles_reset_value() {
    let bytes = ring_records(3 * RECORD_STRIDE).unwrap();
    for record in bytes.chunks_exact(RECORD_STRIDE) {
        let words: Vec<u32> = record.chunks_exact(4).map(|w| u32::from_le_bytes(w.try_into().unwrap())).collect();
        assert_eq!(words, [0, 1, 1, 0, 0, 0, 0, 0]);
    }
    assert_eq!(ring_records(0x8000).unwrap().len(), 0x8000);
    assert!(ring_records(0).is_err());
    assert!(ring_records(RECORD_STRIDE + 4).is_err());
}

#[test]
fn an_arena_record_must_hold_the_cpu_default_tail() {
    assert_eq!(arena_address(0x4000_0010), Ok(()));
    assert_eq!(arena_address(0), Err(ARENA_ADDRESS));
    assert_eq!(arena_address(0x4000_0012), Err(ARENA_ADDRESS));
    assert_eq!(arena_record([0, 1, 1]), Ok(()));
    // Unwritten (all ones), zero (the console ignores it), or one of the two.
    for tail in [[u32::MAX, u32::MAX], [0, 0], [1, 0], [0, 1], [2, 1]] {
        assert_eq!(arena_record([3, tail[0], tail[1]]), Err(ARENA_RECORD), "{tail:?}");
    }
}

#[test]
fn an_arena_record_over_the_group_limit_is_refused() {
    assert_eq!(arena_record([65_535, 1, 1]), Ok(()));
    assert_eq!(arena_record([65_536, 1, 1]), Err(ARENA_GROUPS));
    assert_eq!(arena_record([u32::MAX, 1, 1]), Err(ARENA_GROUPS));
}

#[test]
fn a_full_batch_never_launches_more_groups_than_a_host_dispatch() {
    assert_eq!(TITLE_TASKS * TASK_MESHLETS, HOST_GROUPS + 1, "the title's own limit is one too many");
    assert_eq!(BATCH_TASKS, 1023);
    assert!(BATCH_TASKS * TASK_MESHLETS <= HOST_GROUPS);
    // One instance of the largest mesh (0x7FFF meshlets) still fits a batch.
    assert!(0x7FFFu32.div_ceil(TASK_MESHLETS) <= BATCH_TASKS);
    let table = table();
    for (name, new) in [
        ("batch_tasks_capacity", &[0x48, 0xBA, 0, 0, 0, 0, 0xFF, 0x03, 0, 0][..]),
        ("batch_tasks_split", &[0x66, 0xB8, 0xFF, 0x03, 0x31, 0xD2][..]),
    ] {
        let Row::BatchTasks { bytes, .. } = decode(named(&table, name)).unwrap() else { panic!("a task load") };
        assert_eq!(tasks_load(bytes, BATCH_TASKS).as_deref(), Some(new), "{name}");
    }
    // `mov eax, imm32`: another instruction.
    assert_eq!(tasks_load(&[0xB8, 0, 4, 0, 0], BATCH_TASKS), None);
    let mut other = table;
    let at = other.sites.iter().position(|s| s.name == "batch_tasks_split").unwrap();
    other.sites[at].bytes[3] = 0x08;
    assert!(decode(&other.sites[at]).is_err(), "another count");
}
