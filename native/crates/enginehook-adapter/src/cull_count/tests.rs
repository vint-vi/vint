//! The culling-count rows (decode, shape, refusals) and the reads of the
//! title's per-thread state, over a synthetic TLS block.

use enginehook_seam::sitetable::SiteTable;

use super::install::{Form, Row, decode, shape};
use super::*;

const ROWS: &str = include_str!("../../sites/cull-count.toml");

fn table() -> SiteTable {
    SiteTable::parse(ROWS).expect("the rows parse")
}

fn rows(table: &SiteTable) -> Vec<Row<'_>> {
    table.sites.iter().map(|s| decode(s).unwrap()).collect()
}

#[test]
fn the_rows_decode_and_have_their_shape() {
    let table = table();
    assert!(table.verify_sites().is_empty());
    let rows = rows(&table);
    assert_eq!(shape(&rows), Ok(()));
    assert_eq!(rows.iter().filter(|r| r.writes()).count(), 8);
    let target = |form| rows.iter().find(|r| r.form == form).unwrap().target_rva;
    assert_eq!(target(Form::FlushClose), 0x39_9BE0);
    assert_eq!(target(Form::Pyramid), 0x356_5230);
    assert_eq!(target(Form::Ring), 0x840_62F0);
    assert_eq!(target(Form::Totals), 0x876_FD90);
    assert_eq!(target(Form::LodScale), 0xA15_E100);
}

#[test]
fn a_missing_a_doubled_and_a_changed_row_are_refused() {
    let table = table();
    let all = rows(&table);
    for skip in 0..all.len() {
        let mut rest = all.clone();
        let row = rest.remove(skip);
        assert!(shape(&rest).is_err(), "row {skip} missing");
        rest.extend([row, row]);
        assert!(shape(&rest).is_err(), "row {skip} twice");
        let mut other = all.clone();
        other[skip].target_rva += 1;
        assert_eq!(shape(&other).is_err(), all.iter().filter(|r| r.form == row.form).count() > 1);
    }
    for at in 0..table.sites.len() {
        let mut changed = table.clone();
        let last = changed.sites[at].bytes.len() - 1;
        changed.sites[at].bytes[last] ^= 1;
        assert!(decode(&changed.sites[at]).is_err(), "row {at}");
    }
}

/// A title TLS block in host memory.
struct Tls(Vec<u64>);

impl Tls {
    fn new() -> Self {
        Self(vec![0; 0x1400 / 8])
    }
    fn at(&self) -> usize {
        self.0.as_ptr() as usize
    }
    fn set<T>(&mut self, offset: usize, value: T) {
        assert!(offset + size_of::<T>() <= self.0.len() * 8);
        // SAFETY: inside the block, checked above.
        unsafe { self.0.as_mut_ptr().cast::<u8>().add(offset).cast::<T>().write_unaligned(value) }
    }
}

#[test]
fn a_close_reports_the_block_the_title_closes() {
    let mut tls = Tls::new();
    tls.set(TLS_PHASE, 67u32);
    for (block, batches) in [(0usize, 10u32), (1, 20)] {
        let at = TLS_BLOCKS + BLOCK_BYTES * block;
        tls.set(at, 0x1000usize);
        tls.set(at + BLOCK_BATCHES, batches);
        tls.set(at + BLOCK_MESHLETS, batches * 16);
    }
    // The first close of a phase starts from index -1: block 0.
    for (flush, batches) in [(u32::MAX, 10), (0, 20), (1, 10), (2, 20)] {
        tls.set(TLS_FLUSH, flush);
        // SAFETY: a live synthetic block.
        let got = unsafe { closing(tls.at()) };
        assert_eq!(got, Flush { phase: 67, batches, meshlets: batches * 16 }, "index {flush}");
    }
    // Closed already, then empty: a flush without batches.
    tls.set(TLS_BLOCKS + BLOCK_BYTES + BLOCK_CLOSED, 1u8);
    tls.set(TLS_BLOCKS, 0usize);
    for flush in [0u32, 1] {
        tls.set(TLS_FLUSH, flush);
        // SAFETY: as above.
        assert_eq!(unsafe { closing(tls.at()) }, Flush { phase: 67, batches: 0, meshlets: 0 });
    }
}

#[test]
fn only_a_perspective_viewport_gives_a_field_of_view() {
    let mut tls = Tls::new();
    // SAFETY: a live synthetic block, here and below.
    assert_eq!(unsafe { camera_fov(tls.at()) }, None);
    let mut viewport = Tls::new();
    viewport.set(VIEWPORT_FOV, 50.0f32);
    tls.set(TLS_VIEWPORT, viewport.at());
    // SAFETY: as above, with a live viewport.
    assert_eq!(unsafe { camera_fov(tls.at()) }, None);
    viewport.set(VIEWPORT_PERSPECTIVE, 1u8);
    // SAFETY: as above.
    assert_eq!(unsafe { camera_fov(tls.at()) }, Some(50.0));
}

#[test]
fn a_slot_resolves_through_the_engine_record() {
    let mut record = Tls::new();
    record.set(RECORD_RESOURCE, 0x1234usize);
    let slot = record.at();
    // SAFETY: a null slot and one naming a live record.
    unsafe {
        assert_eq!(native(std::ptr::from_ref(&0usize) as usize), 0);
        assert_eq!(native(std::ptr::from_ref(&slot) as usize), 0x1234);
    }
}
