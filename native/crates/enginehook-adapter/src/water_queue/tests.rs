use std::ffi::c_void;

use enginehook_seam::sitetable::{Field, SiteEntry, SiteTable};
use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree};

use super::install::{Form, Row, decode, plan};
use super::*;

const ROWS: &str = include_str!("../../sites/water-queue.toml");

fn table() -> SiteTable {
    SiteTable::parse(ROWS).expect("the rows parse")
}

fn row(table: &SiteTable, name: &str) -> SiteEntry {
    table.sites.iter().find(|row| row.name == name).expect("the row").clone()
}

/// A mapped image that holds the rows' bytes and nothing else.
struct FakeImage(usize);

impl FakeImage {
    fn new(table: &SiteTable) -> FakeImage {
        // SAFETY: a fresh read-write allocation.
        let base = unsafe { VirtualAlloc(std::ptr::null(), 0x1cb_0000, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) } as usize;
        assert_ne!(base, 0);
        let image = FakeImage(base);
        for row in &table.sites {
            image.at(row).copy_from_slice(&row.bytes);
        }
        image
    }

    #[allow(clippy::mut_from_ref)]
    fn at(&self, row: &SiteEntry) -> &mut [u8] {
        // SAFETY: inside the allocation; one borrow at a time in these tests.
        unsafe { std::slice::from_raw_parts_mut((self.0 + row.rva.unwrap() as usize) as *mut u8, row.bytes.len()) }
    }
}

impl Drop for FakeImage {
    fn drop(&mut self) {
        // SAFETY: the allocation made in `new`.
        unsafe { VirtualFree(self.0 as *mut c_void, 0, MEM_RELEASE) };
    }
}

#[test]
fn the_rows_clear_the_two_passes_bits_and_no_other() {
    let table = table();
    assert!(table.verify_sites().is_empty());
    let rows: Vec<Row<'_>> = table.sites.iter().map(|row| decode(row).unwrap()).collect();
    assert_eq!(
        rows.iter().map(|row| row.form).collect::<Vec<_>>(),
        [Form::Mask(0xDE4F), Form::Pass(0x400), Form::Pass(0x8)]
    );
    let plan = plan(&rows).unwrap();
    assert_eq!(plan.mask, 0xDA47);
    assert_eq!(plan.mask ^ 0xDE4F, 0x408);
}

#[test]
fn install_changes_the_immediate_of_both_writes_only() {
    let table = table();
    let image = FakeImage::new(&table);
    install_table(&table, image.0, &table.image).expect("installed");
    let mask = row(&table, "async_mask");
    let mut wanted = mask.bytes.to_vec();
    wanted[1..5].copy_from_slice(&0xDA47u32.to_le_bytes());
    assert_eq!(image.at(&mask), &wanted[..]);
    for name in ["water_pass", "particle_pass"] {
        let pass = row(&table, name);
        assert_eq!(image.at(&pass), &pass.bytes[..], "{name}");
    }
}

#[test]
fn another_image_or_other_bytes_are_refused_unwritten() {
    let table = table();
    let image = FakeImage::new(&table);
    let mask = row(&table, "async_mask");
    let mut other = table.image.clone();
    other.blake3 = "0".repeat(64);
    let refusal = install_table(&table, image.0, &other).unwrap_err();
    assert_eq!(refusal.name(), "water-queue-image-mismatch");
    // The read-only rows count too.
    for name in ["water_pass", "particle_pass"] {
        let pass = row(&table, name);
        image.at(&pass)[2] = 0x02;
        let refusal = install_table(&table, image.0, &table.image).unwrap_err();
        assert_eq!(refusal.name(), "water-queue-site-bytes", "{name}");
        assert_eq!(image.at(&mask), &mask.bytes[..]);
        image.at(&pass).copy_from_slice(&pass.bytes);
    }
}

#[test]
fn a_row_that_disagrees_with_its_bytes_is_refused() {
    let table = table();
    for (name, key) in [
        ("async_mask", "mask"),
        ("async_mask", "low_rva"),
        ("async_mask", "high_rva"),
        ("water_pass", "pass"),
        ("water_pass", "gate_rva"),
        ("particle_pass", "pass"),
        ("particle_pass", "gate_rva"),
    ] {
        let mut changed = row(&table, name);
        changed.fields.insert(key.to_owned(), Field::Int(0x10));
        assert_eq!(decode(&changed).unwrap_err().name(), "water-queue-site-row", "{name} {key}");
    }
}

#[test]
fn a_plan_needs_every_row_and_its_own_bit_of_the_mask() {
    let table = table();
    let rows: Vec<Row<'_>> = table.sites.iter().map(|row| decode(row).unwrap()).collect();
    let (mask, water, particles) = (rows[0], rows[1], rows[2]);
    assert_eq!(plan(&[particles, mask, water]).unwrap().mask, 0xDA47, "in any order");
    for bad in [
        &[][..],
        &[mask],
        &[mask, water],
        &[water, particles],
        &[mask, mask, water],
        &[mask, water, water],
        &[mask, water, particles, particles],
        &[mask, mask, water, particles],
    ] {
        assert_eq!(plan(bad).unwrap_err().name(), "water-queue-site-row");
    }
    // A bit the mask does not have, and more than one bit.
    for bits in [0x100, 0x600, 0] {
        let wrong = Row { form: Form::Pass(bits), ..particles };
        assert!(plan(&[mask, water, wrong]).is_err(), "{bits:#x}");
    }
}

#[test]
fn an_empty_image_fails_the_audit_at_every_row() {
    let table = table();
    let audit = audit(&[], &table.image);
    assert!(audit.whole.is_ok());
    assert_eq!(audit.rows.len(), 3);
    assert!(audit.rows.iter().all(|row| row.verdict.is_err()));
    assert_eq!(audit.rows.iter().filter(|row| row.patches).count(), 1);
}
