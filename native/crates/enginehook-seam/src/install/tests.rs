//! Unit tests of `install.rs`: each refusal, their order, and the rows' order.

use enginehook_contract::refusal::Refusal;

use super::{Names, every_row, hex_pairs, live, rows};
use crate::sitetable::{ImageIdentity, SiteEntry, SiteTable, blake3_hex, encode_hex};

const NAMES: Names =
    Names { image: Refusal::new("test-image"), row: Refusal::new("test-row"), bytes: Refusal::new("test-bytes") };
const BAD_DECODE: Refusal = Refusal::new("test-decode");

fn table(sites: &[(&str, &str, usize, &[u8])]) -> SiteTable {
    let mut text = format!("format = 1\n\n[image]\nblake3 = \"{}\"\nsize = 64\n", "ab".repeat(32));
    for (seam, name, rva, bytes) in sites {
        text.push_str(&format!(
            "\n[[site]]\nseam = \"{seam}\"\nname = \"{name}\"\nrva = {rva}\nbytes = \"{}\"\nblake3 = \"{}\"\n\
             kind = \"patch\"\npoint = \"patch\"\ninjection = \"bytes\"\nflags = [\"whole-instructions\", \"writes-code\", \"reviewed\"]\n",
            encode_hex(bytes),
            blake3_hex(bytes),
        ));
    }
    SiteTable::parse(&text).expect("the test table parses")
}

fn same(table: &SiteTable) -> ImageIdentity {
    table.image.clone()
}

fn name(entry: &SiteEntry) -> Result<&str, Refusal> {
    if entry.name == "bad" { Err(BAD_DECODE) } else { Ok(&entry.name) }
}

#[test]
fn the_rows_come_seam_by_seam_in_the_tables_order() {
    let t = table(&[("b", "b1", 0, &[1; 5]), ("a", "a1", 8, &[2; 5]), ("b", "b2", 16, &[3; 5])]);
    assert_eq!(rows(&t, &same(&t), &["a", "b"], NAMES, name), Ok(vec!["a1", "b1", "b2"]));
    assert_eq!(rows(&t, &same(&t), &["b", "a"], NAMES, name), Ok(vec!["b1", "b2", "a1"]));
}

#[test]
fn another_image_is_refused_before_any_row_is_read() {
    let t = table(&[("a", "bad", 0, &[1; 5]), ("other", "x", 8, &[2; 5])]);
    let other = ImageIdentity { blake3: "cd".repeat(32), ..same(&t) };
    assert_eq!(rows(&t, &other, &["a"], NAMES, name), Err(NAMES.image));
    assert_eq!(rows(&t, &ImageIdentity::unknown(), &["a"], NAMES, name), Err(NAMES.image));
    let other_size = ImageIdentity { size: Some(65), ..same(&t) };
    assert_eq!(rows(&t, &other_size, &["a"], NAMES, name), Err(NAMES.image));
}

#[test]
fn a_row_that_does_not_decode_is_refused_by_its_own_name_before_the_count() {
    let t = table(&[("a", "a1", 0, &[1; 5]), ("a", "bad", 8, &[2; 5]), ("other", "x", 16, &[3; 5])]);
    assert_eq!(rows(&t, &same(&t), &["a"], NAMES, name), Err(BAD_DECODE));
}

#[test]
fn a_row_no_seam_claims_refuses_the_table() {
    let t = table(&[("a", "a1", 0, &[1; 5]), ("other", "x", 8, &[2; 5])]);
    assert_eq!(rows(&t, &same(&t), &["a"], NAMES, name), Err(NAMES.row));
    assert_eq!(rows(&t, &same(&t), &["a", "other"], NAMES, name), Ok(vec!["a1", "x"]));
    assert_eq!(rows(&t, &same(&t), &[], NAMES, name), Err(NAMES.row));
}

#[test]
fn every_row_is_decoded_whatever_its_seam() {
    let t = table(&[("a", "a1", 0, &[1; 5]), ("other", "x", 8, &[2; 5])]);
    assert_eq!(every_row(&t, &same(&t), NAMES, name), Ok(vec!["a1", "x"]));
    assert_eq!(every_row(&t, &ImageIdentity::unknown(), NAMES, name), Err(NAMES.image));
    let bad = table(&[("a", "bad", 0, &[1; 5])]);
    assert_eq!(every_row(&bad, &same(&bad), NAMES, name), Err(BAD_DECODE));
}

#[test]
fn the_image_must_hold_each_span() {
    let image: Vec<u8> = (0..64).collect();
    let base = image.as_ptr() as usize;
    let spans = |second: &'static [u8]| [(0usize, &[0u8, 1, 2, 3, 4][..]), (10, second)];
    // SAFETY: both spans lie inside `image`.
    assert_eq!(unsafe { live(base, spans(&[10, 11, 12, 13, 14]), NAMES) }, Ok(()));
    // SAFETY: as above.
    assert_eq!(unsafe { live(base, spans(&[10, 11, 12, 13, 15]), NAMES) }, Err(NAMES.bytes));
    // SAFETY: no span is read.
    assert_eq!(unsafe { live(base, [], NAMES) }, Ok(()));
}

#[test]
fn a_field_of_hex_pairs_is_read_whole_or_not_at_all() {
    assert_eq!(hex_pairs("488b4e18"), Some(vec![0x48, 0x8b, 0x4e, 0x18]));
    assert_eq!(hex_pairs("4C8B"), Some(vec![0x4c, 0x8b]));
    assert_eq!(hex_pairs(""), Some(Vec::new()));
    assert_eq!(hex_pairs("488"), None, "an odd count");
    assert_eq!(hex_pairs("48 8b"), None, "nothing stands between the pairs");
    assert_eq!(hex_pairs("zz"), None);
}
