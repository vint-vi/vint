use super::*;

#[test]
fn every_row_is_whole() {
    let table = SiteTable::parse(ROWS).expect("the rows parse");
    assert!(table.verify_sites().is_empty());
    assert!(table.sites.is_empty(), "none of them is a seam");
    assert_eq!(table.notify.len(), 9);
}

#[test]
fn another_image_and_an_unknown_name_are_refused() {
    let mut other = known();
    assert!(row("save-chunk", &other).is_ok());
    assert_eq!(row("save-chunks", &other).err(), Some(Missing::Row));
    other.blake3 = "0".repeat(64);
    assert_eq!(row("save-chunk", &other).err(), Some(Missing::Image));
}

#[test]
fn a_row_is_in_an_image_that_holds_its_bytes() {
    let row = Row { at: 8, ..row("save-chunk", &known()).unwrap() };
    let mut image = [0u8; 16];
    let base = image.as_mut_ptr() as usize;
    // SAFETY: the array, here and below.
    assert!(!unsafe { row.is_in(base, 16) });
    unsafe { std::ptr::copy_nonoverlapping(row.bytes().as_ptr(), (base + 8) as *mut u8, row.bytes().len()) };
    assert!(unsafe { row.is_in(base, 16) });
    assert!(!unsafe { row.is_in(base, 8 + row.bytes().len() - 1) });
}
