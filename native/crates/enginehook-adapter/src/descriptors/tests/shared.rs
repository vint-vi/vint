//! The one writer of a shared table over local arrays; no device: the pure
//! decisions, the rows and the turn between the two hooks.

use std::sync::atomic::{AtomicUsize, Ordering};

use enginehook_seam::sitetable::SiteTable;

use super::SEAM;
use super::install::{Form, ROW_COUNT, Row, SharedPart, decode, facts};
use super::shared::{Shared, TABLES};

fn rows(table: &SiteTable) -> Vec<Row<'_>> {
    table.by_seam(SEAM).map(|entry| decode(entry, 0x1_4000_0000).unwrap()).collect()
}

#[test]
fn the_two_builders_name_one_set_of_tables_flags_and_blocks() {
    let table = SiteTable::parse(include_str!("../../../sites/descriptors.toml")).unwrap();
    let rows = rows(&table);
    assert_eq!(rows.len(), ROW_COUNT);
    let shared = facts(&rows, 0x1_4000_0000).unwrap().shared;
    assert_eq!(shared.tables, 0x1_4765_0D90);
    assert_eq!(shared.flags, 0x1_4765_1190);
    assert_eq!(shared.blocks, 0x1_4765_1178);
    assert_eq!(shared.block as usize, 0x1_44E3_10F0);
    let at = |want: fn(&Form) -> bool| rows.iter().filter(|row| want(&row.form)).map(|row| row.rva).collect::<Vec<_>>();
    assert_eq!(at(|form| matches!(form, Form::SharedOnce(0x4fd29e0))), [0x4d5a17, 0x1029d2]);
    assert_eq!(at(|form| matches!(form, Form::SharedBlock(0x4e310f0))), [0x4d5a4e, 0x102a06]);
}

/// A builder that names another flag array, or calls another writer than the
/// one replaced, is refused: one of the two would escape the lock.
#[test]
fn builders_that_disagree_are_refused() {
    let table = SiteTable::parse(include_str!("../../../sites/descriptors.toml")).unwrap();
    let with = |change: fn(&mut Form) -> bool| {
        let mut rows = rows(&table);
        assert!(rows.iter_mut().any(|row| change(&mut row.form)));
        facts(&rows, 0x1_4000_0000).is_err()
    };
    assert!(with(|form| match form {
        Form::SharedAt(SharedPart::Flags, at) => {
            *at += 1;
            true
        }
        _ => false,
    }));
    assert!(with(|form| match form {
        Form::SharedOnce(to) => {
            *to += 16;
            true
        }
        _ => false,
    }));
}

static CALLS: AtomicUsize = AtomicUsize::new(0);

unsafe extern "system" fn block(_: *mut u8, _: *const u8, _: usize) {
    CALLS.fetch_add(1, Ordering::Relaxed);
}

/// A record finds its table whichever of the two sets it is; the bitmap says
/// which tables have a block, also past its first word.
#[test]
fn a_record_finds_its_table_its_flag_and_its_block() {
    let mut tables = [[0usize; 2]; TABLES];
    for (index, two) in tables.iter_mut().enumerate() {
        *two = [0x1000 + index * 0x20, 0x9000 + index * 0x20];
    }
    let mut flags = [0u8; TABLES];
    flags[40] = 1;
    let bits = [1u32 << 5, 1 << 8];
    let bitmap = bits.as_ptr();
    let shared = Shared {
        tables: tables.as_ptr() as usize,
        flags: flags.as_mut_ptr() as usize,
        blocks: (&raw const bitmap) as usize,
        block,
    };
    // SAFETY: local arrays of the title's shapes.
    unsafe {
        assert_eq!(shared.index((0x1000 + 5 * 0x20) as *const u8), Some(5));
        assert_eq!(shared.index((0x9000 + 61 * 0x20) as *const u8), Some(61));
        assert_eq!(shared.index(0x8_0000 as *const u8), None);
        assert_eq!(shared.flag(40).load(Ordering::Relaxed), 1);
        assert!(shared.has_block(5) && shared.has_block(40));
        assert!(!shared.has_block(4) && !shared.has_block(8));
        (shared.block)(std::ptr::null_mut(), std::ptr::null(), 0);
    }
    assert_eq!(CALLS.load(Ordering::Relaxed), 1);
}
