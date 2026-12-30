//! The record-bound rows and the batch bound.

use super::install::{BAD_ROW, Form, ROWS, decode, shape};
use super::*;
use enginehook_seam::sitetable::SiteTable;

#[test]
fn the_rows_decode_and_have_their_shape() {
    let table = SiteTable::parse(ROWS).expect("the rows parse");
    assert!(table.verify_sites().is_empty());
    let rows: Vec<_> = table.by_seam(SEAM).map(|s| decode(s).expect("a row")).collect();
    assert_eq!(rows.len(), table.sites.len());
    assert_eq!(shape(&rows), Ok(()));
    let call = rows.iter().find(|r| matches!(r.form, Form::WordCall(_))).expect("the call");
    assert_eq!((call.rva, call.form), (0x6b335, Form::WordCall(0x3a990)));
    assert_eq!(shape(&rows[1..]), Err(BAD_ROW), "a missing row");
}

#[test]
fn changed_bytes_and_unknown_forms_are_refused() {
    let table = SiteTable::parse(ROWS).expect("the rows parse");
    for site in &table.sites {
        let mut changed = site.clone();
        *changed.bytes.last_mut().expect("bytes") ^= 1;
        assert!(decode(&changed).is_err(), "{}", site.name);
    }
}

#[test]
fn a_batch_bound_reads_the_instances_of_its_set() {
    let set: [u64; 2] = [0, 40];
    let batch: [u64; 1] = [set.as_ptr() as u64];
    let at = batch.as_ptr() as usize;
    // SAFETY: the two local records.
    unsafe {
        assert_eq!(batch_bound(at, 100), 40 * 128);
        assert_eq!(batch_bound(at, 0), UNKNOWN, "no mesh asked for");
    }
}
