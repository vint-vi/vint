//! The instance constants pool's rows: its place, its globals and the change of
//! one texture.

use enginehook_seam::sitetable::{Field, SiteEntry, SiteTable};

use super::arena_rows::{self, Form, SEAM_NODES};
use super::regions;

const BASE: usize = 0x1_4000_0000;

fn table() -> SiteTable {
    SiteTable::parse(include_str!("../../sites/descriptors.toml")).unwrap()
}

fn entry(table: &SiteTable, name: &str) -> SiteEntry {
    table.sites.iter().find(|entry| entry.name == name).unwrap().clone()
}

fn all(table: &SiteTable) -> Vec<arena_rows::Row<'_>> {
    table
        .sites
        .iter()
        .filter(|entry| entry.seam == regions::SEAM || entry.seam == SEAM_NODES)
        .map(|entry| arena_rows::decode(entry, BASE).unwrap())
        .collect()
}

#[test]
fn the_rows_name_the_pools_tables_and_what_moves() {
    let table = table();
    let rows = all(&table);
    let facts = arena_rows::facts(&rows).unwrap();
    assert_eq!((facts.pool_limit, facts.pool_bitmap), (0x1_4760_E17C, 0x1_4760_E170));
    // The frame pools' tables.
    let pools = facts.frame_pools;
    assert_eq!((pools.starts, pools.sizes, pools.cursors), (0x1_477A_E1D0, 0x1_477A_E260, 0x1_477A_E340));
    let parts = pools.parts;
    assert_eq!((parts.lists, parts.configured, parts.constants), (16 << 20, 18 << 20, 90 << 20));
    assert_eq!((parts.batches_configured, parts.batches, parts.spare), (1 << 20, 8 << 20, 8 << 20));
    assert_eq!((pools.offsets, pools.current), (0x1_477A_E2A0, 0x1_477A_E310));
    assert_eq!((pools.layout, pools.r4_size, pools.constants_set_up), (0x1_40CC_8170, 0x1_477A_EB18, 0x1_45AC_F0E0));
}

#[test]
fn the_regions_refuse_an_arena_past_the_engines_offsets_by_name() {
    let r3 = 27 << 20;
    let fits = regions::OFFSET_LIMIT - r3 - regions::TAIL - 0x2_0000;
    assert!(regions::Layout::new([0x2_0000, 0x1_0000, r3, fits, 0x1_0000], 0x1_0000).is_ok());
    assert_eq!(regions::Layout::new([0x2_0000, 0x1_0000, r3, fits, 0x2_0000], 0x1_0000), Err(regions::OFFSET_RANGE));
    assert_eq!(regions::Layout::new([0x2_0000, 0x1_0000, r3, fits, 0x1_0000], 0x2_0000), Err(regions::OFFSET_RANGE));
    assert_eq!(regions::OFFSET_RANGE.name(), "regions-offset-range");
}

#[test]
fn a_changed_texture_makes_the_whole_table_again() {
    let table = table();
    let site = entry(&table, "texture_renew_4f66a3e");
    let row = arena_rows::decode(&site, BASE).unwrap();
    assert_eq!(row.form, Form::TextureRenew(0x249a790));
    assert!(row.patches());
    let code = arena_rows::renew(row.rva, 0x249a790).unwrap();
    assert_eq!(code.len(), row.bytes.len());
    // mov rcx, rbx; the call; a short jump back; nop; nop.
    assert_eq!(&code[..4], &[0x48, 0x89, 0xD9, 0xE8]);
    let call = i32::from_le_bytes(code[4..8].try_into().unwrap());
    assert_eq!((row.rva + 8).wrapping_add_signed(call as isize), 0x249a790);
    assert_eq!(code[8], 0xEB);
    assert_eq!((row.rva + 10).wrapping_add_signed(code[9] as i8 as isize), 0x4f66a30);
    assert_eq!(&code[10..], &[0x90, 0x90]);
    // The called function's entry is a row of its own.
    let without: Vec<_> = all(&table).into_iter().filter(|row| row.form != Form::TextureRebuild).collect();
    assert!(arena_rows::facts(&without).is_err());
}

#[test]
fn a_layout_row_with_another_scale_or_no_size_is_refused() {
    let table = table();
    for (field, value) in [("scale", 17), ("scale", 0), ("constants_kib", 1), ("lists_kib", 0), ("pool5_kib", 0), ("batches_kib", 1), ("spare_kib", 3)] {
        let mut row = entry(&table, "frame_pool_layout_cba720");
        row.fields.insert(field.into(), Field::Int(value));
        assert!(arena_rows::decode(&row, BASE).is_err(), "{field} {value}");
        row.fields.remove(field);
        assert!(arena_rows::decode(&row, BASE).is_err(), "{field}");
    }
}

#[test]
fn a_table_without_a_pool_global_or_with_a_wrong_one_is_refused() {
    let table = table();
    let rows = all(&table);
    let without: Vec<_> = all(&table).into_iter().filter(|row| !matches!(row.form, Form::PoolGlobal(true, _))).collect();
    assert!(arena_rows::facts(&without).is_err());
    let mut moved = rows;
    for row in &mut moved {
        if let Form::PoolGlobal(false, at) = row.form {
            row.form = Form::PoolGlobal(false, at + 4);
        }
    }
    assert!(arena_rows::facts(&moved).is_err());
    let mut row = entry(&table, "pool_limit_f9f0a");
    row.fields.insert("global".into(), Field::Str("cursor".into()));
    assert!(arena_rows::decode(&row, BASE).is_err());
}
