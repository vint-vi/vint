//! The page-constant CBV translation (`constants.rs`) and its rows.

use enginehook_d3d12::descriptor::arena::{ArenaPlan, Video};
use enginehook_seam::sitetable::SiteTable;

use super::arena_rows::{self, Form, SEAM_NODES, Side};
use super::pool;
use super::constants::{Arena, OUTSIDE, UNALIGNED, translate};
use super::regions;

const BASE: usize = 0x1_4000_0000;

const CPU: u64 = 0x1f6_086b_0000;
const BYTES: u64 = 0x8c1_0000;
const CARD: u64 = 0x1f7_0000_0000;
const CARD_BYTES: u64 = 106 << 20;

fn arena() -> Arena {
    let plan = ArenaPlan::new(CPU as usize, BYTES, BYTES).unwrap();
    Arena { plan: plan.with_video(Video { cpu: CARD as usize, bytes: CARD_BYTES }).unwrap(), gpu_va: 0x2_116a_0000 }
}

#[test]
fn constants_inside_the_arena_bind_at_the_gpu_base_with_the_engines_offset() {
    let arena = arena();
    assert_eq!(translate(arena, CPU + 0x2d2_7100, 208), Ok((arena.gpu_va, 0x2d2_7100)));
    // The last bytes of the RAM still fit.
    assert_eq!(translate(arena, CPU + BYTES - 0x100, 0x100), Ok((arena.gpu_va, 0x8c0_ff00)));
    // The card memory follows the RAM in the buffer.
    assert_eq!(translate(arena, CARD, 0x100), Ok((arena.gpu_va, BYTES as u32)));
    assert_eq!(translate(arena, CARD + CARD_BYTES - 0x100, 0x100), Ok((arena.gpu_va, (BYTES + CARD_BYTES) as u32 - 0x100)));
}

#[test]
fn the_live_location_is_refused_as_unaligned_not_rounded() {
    assert_eq!(translate(arena(), CPU + 0x2d2_7010, 208), Err(UNALIGNED));
    assert_eq!(translate(arena(), CARD + 0x10, 208), Err(UNALIGNED));
}

#[test]
fn constants_outside_the_arena_are_refused() {
    let arena = arena();
    for (start, bytes) in [(CPU, BYTES), (CARD, CARD_BYTES)] {
        assert_eq!(translate(arena, start - 0x10, 16), Err(OUTSIDE));
        assert_eq!(translate(arena, start + bytes, 16), Err(OUTSIDE));
        assert_eq!(translate(arena, start + bytes - 0x10, 0x20), Err(OUTSIDE));
    }
    assert_eq!(translate(arena, arena.gpu_va, 16), Err(OUTSIDE), "a GPU address is no CPU address");
}

fn constants_rows(table: &SiteTable, from: u64, to: u64) -> Vec<arena_rows::Row<'_>> {
    table
        .sites
        .iter()
        .filter(|entry| entry.seam == SEAM_NODES && entry.rva.is_some_and(|rva| (from..to).contains(&rva)))
        .map(|entry| arena_rows::decode(entry, BASE).unwrap())
        .collect()
}

#[test]
fn the_rows_name_the_cpu_base_and_the_record_writer() {
    let table = SiteTable::parse(include_str!("../../sites/descriptors.toml")).unwrap();
    let rows = constants_rows(&table, 0x4da8e40, 0x4da8e60);
    let forms: Vec<Form> = rows.iter().map(|row| row.form).collect();
    assert_eq!(
        forms,
        vec![
            Form::ConstantsEntry(Side::A),
            Form::ConstantsBase(Side::A, 0x1_475D_F140),
            Form::ConstantsCall(Side::A, 0x1_44DA_8E70)
        ]
    );
    assert!(rows[0].patches() && !rows[1].patches() && !rows[2].patches());
    let rows = constants_rows(&table, 0x4e6cdf0, 0x4e6ce10);
    let forms: Vec<Form> = rows.iter().map(|row| row.form).collect();
    assert_eq!(
        forms,
        vec![
            Form::ConstantsEntry(Side::B),
            Form::ConstantsBase(Side::B, 0x1_475D_F140),
            Form::ConstantsCall(Side::B, 0x1_44E6_D0A0)
        ]
    );
    assert!(rows[0].patches() && !rows[1].patches() && !rows[2].patches());
    // The base the engine loads is the regions fact `r3_cpu`.
    let all: Vec<_> = table
        .sites
        .iter()
        .filter(|entry| entry.seam == regions::SEAM || entry.seam == SEAM_NODES)
        .map(|entry| arena_rows::decode(entry, BASE).unwrap())
        .collect();
    assert_eq!(arena_rows::facts(&all).unwrap().r3_cpu, 0x1_475D_F140);
}

#[test]
fn the_allocator_kind_table_is_read_by_its_lea_and_aligns_arena_kinds_to_256() {
    let table = SiteTable::parse(include_str!("../../sites/descriptors.toml")).unwrap();
    let rows: Vec<_> = table
        .sites
        .iter()
        .filter(|entry| entry.seam == SEAM_NODES)
        .map(|entry| arena_rows::decode(entry, BASE).unwrap())
        .collect();
    let mut kinds = Vec::new();
    for row in &rows {
        if let Form::KindTable(at, base, first) = row.form {
            assert_eq!((at, first), (0x1_4620_85C0 + 8 * base, 1));
            let new = arena_rows::kind_table(row.bytes, base, first).unwrap();
            kinds.extend(new.chunks_exact(8).map(|e| u64::from_le_bytes(e.try_into().unwrap())));
        }
    }
    let reader = rows.iter().find_map(|row| match row.form {
        Form::KindReader(at) => Some((row.rva, at)),
        _ => None,
    });
    // Lea rdx, table.
    assert_eq!(reader, Some((0x31e45, 0x1_4620_85C0)));
    // Kind 0 (heap 0, outside the arena) keeps 16; kind 9 keeps 48 | 0x300.
    assert_eq!(kinds, vec![0x10, 0x100, 0x100, 0x100, 0x100, 0x100, 0x100, 0x100, 0x100, 0x300, 0x100]);
    assert_eq!(arena_rows::kind_table(&[0u8; 64], 0, 1), None);
}

#[test]
fn the_instance_constants_pool_counts_and_frees_whole_256_byte_blocks() {
    let table = SiteTable::parse(include_str!("../../sites/descriptors.toml")).unwrap();
    let rows: Vec<_> = table
        .sites
        .iter()
        .filter(|entry| entry.seam == SEAM_NODES)
        .map(|entry| arena_rows::decode(entry, BASE).unwrap())
        .collect();
    let units: Vec<usize> = rows.iter().filter(|row| row.form == Form::PoolUnits).map(|row| row.rva).collect();
    assert_eq!(units, vec![0xf9f11]);
    let frees: Vec<(usize, Vec<u8>)> = rows
        .iter()
        .filter_map(|row| match row.form {
            Form::PoolFree(new, len) => Some((row.rva, new[..len].to_vec())),
            _ => None,
        })
        .collect();
    assert_eq!(
        frees,
        vec![
            (0x4fb021b, vec![0x41, 0xB8, 0x00, 0x01, 0x00, 0x00]),
            (0x4fb02ae, vec![0x48, 0xC7, 0x44, 0x06, 0x18, 0x00, 0x01, 0x00, 0x00]),
        ]
    );
    // The stub's unit count equals the free's `((size + 0xFF) & ~0xFF + 15) >> 4`.
    for size in [1u64, 16, 28, 208, 256, 257, 0x2E0, 0x1000] {
        let stub = ((size + 0xFF) >> 8) << 4;
        let free = (((size + 0xFF) & !0xFF) + 15) >> 4;
        assert_eq!(stub, free);
        assert_eq!(stub % 16, 0);
        assert!(stub * 16 >= size);
    }
}

#[test]
fn a_constants_row_without_its_side_or_a_side_twice_is_refused() {
    let table = SiteTable::parse(include_str!("../../sites/descriptors.toml")).unwrap();
    let mut entry = table.sites.iter().find(|entry| entry.name == "constants_entry_4e6cdf0").unwrap().clone();
    entry.fields.remove("side");
    assert!(arena_rows::decode(&entry, BASE).is_err());
    // Both entries on side a: the table is refused whole.
    let mut all: Vec<_> = table
        .sites
        .iter()
        .filter(|entry| entry.seam == regions::SEAM || entry.seam == SEAM_NODES)
        .map(|entry| arena_rows::decode(entry, BASE).unwrap())
        .collect();
    for row in &mut all {
        if row.form == Form::ConstantsEntry(Side::B) {
            row.form = Form::ConstantsEntry(Side::A);
        }
    }
    assert!(arena_rows::facts(&all).is_err());
}

#[test]
fn both_pool_exhaustion_paths_become_the_named_stop() {
    let table = SiteTable::parse(include_str!("../../sites/descriptors.toml")).unwrap();
    let exhausted: Vec<usize> = table
        .sites
        .iter()
        .filter(|entry| entry.seam == SEAM_NODES)
        .map(|entry| arena_rows::decode(entry, BASE).unwrap())
        .filter(|row| row.form == Form::PoolExhausted)
        .inspect(|row| assert!(row.patches()))
        .map(|row| row.rva)
        .collect();
    assert_eq!(exhausted, vec![0xf9fe9, 0xfa018]);
    assert_eq!(pool::EXHAUSTED.name(), "descriptor-constants-pool-exhausted");
    // The stub moves edx/r9/r10/rax into rcx/rdx/r8/r9, then jumps
    // absolutely; it fits a call-stub slot.
    let stub = pool::exhausted_stub();
    assert_eq!(&stub[..12], &[0x48, 0x89, 0xD1, 0x4C, 0x89, 0xCA, 0x4D, 0x89, 0xD0, 0x49, 0x89, 0xC1]);
    assert_eq!(&stub[12..18], &[0xFF, 0x25, 0, 0, 0, 0]);
    assert_eq!(stub.len(), 26);
}

#[test]
fn the_exhaustion_census_counts_free_units_and_the_longest_run() {
    // Bits set = free. Word 0: units 4..=7 and 31; word 1: units 32..=40.
    let words = [0x8000_00F0u32, 0x0000_01FF];
    assert_eq!(pool::census(&words, 64), (14, 10));
    // Only the first `limit` units count.
    assert_eq!(pool::census(&words, 34), (7, 4));
    assert_eq!(pool::census(&[0, 0], 64), (0, 0));
    assert_eq!(pool::census(&[], 0), (0, 0));
}

#[test]
fn the_ped_skinning_transient_constants_are_placed_at_256() {
    use enginehook_seam::sitetable::Field;
    let table = SiteTable::parse(include_str!("../../sites/descriptors.toml")).unwrap();
    let entry = table.sites.iter().find(|entry| entry.name == "cbv_align_49474f").unwrap();
    // `mov r8d, 10h` before `call [ctx+10h]` in an engine function becomes 0x100.
    let row = arena_rows::decode(entry, BASE).unwrap();
    assert_eq!(row.form, Form::CbvAlign([0x41, 0xB8, 0x00, 0x01, 0x00, 0x00]));
    // The row's `old` must be the immediate the bytes hold, `new` the D3D12 placement.
    let mut wrong_old = entry.clone();
    wrong_old.fields.insert("old".into(), Field::Int(0x20));
    assert!(arena_rows::decode(&wrong_old, BASE).is_err());
    let mut wrong_new = entry.clone();
    wrong_new.fields.insert("new".into(), Field::Int(0x80));
    assert!(arena_rows::decode(&wrong_new, BASE).is_err());
    // A table without this row is refused whole (one CBV site short).
    let rows: Vec<_> = table
        .sites
        .iter()
        .filter(|entry| entry.seam == regions::SEAM || entry.seam == SEAM_NODES)
        .filter(|entry| entry.name != "cbv_align_49474f")
        .map(|entry| arena_rows::decode(entry, BASE).unwrap())
        .collect();
    assert!(arena_rows::facts(&rows).is_err());
}
