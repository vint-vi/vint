//! The placement row (decode, shape, refusals) and the reads of an effect.

use enginehook_seam::sitetable::SiteTable;

use super::install::{ROWS, decode, shape};
use super::*;

#[test]
fn the_row_decodes_and_another_is_refused() {
    let table = SiteTable::parse(ROWS).expect("the row parses");
    assert!(table.verify_sites().is_empty());
    assert!(table.image.is_known());
    let rows: Vec<_> = table.by_seam(SEAM).map(|site| decode(site).expect("decodes")).collect();
    assert_eq!(shape(&rows), Ok(()));
    assert_eq!((rows[0].rva, rows[0].target_rva), (0x51E_4251, 0x32_5270));
    assert!(shape(&[]).is_err() && shape(&[rows[0], rows[0]]).is_err());
    let mut changed = table.clone();
    changed.sites[0].bytes[4] ^= 1;
    assert!(decode(&changed.sites[0]).is_err());
}

#[test]
fn an_effect_names_the_programs_of_its_passes_once() {
    // Two passes from 1, one from 300, none.
    let words = [2 << 24 | 1 << 15 | 0x7FFF, 1 << 24 | 300 << 15, 5 << 15];
    assert_eq!(words.map(passes), [1..3, 300..301, 5..5]);
    let mut table = vec![0usize; 301];
    (table[0], table[1], table[2], table[300]) = (0x10, 0x30, 0x20, 0x30);
    let mut effect = vec![0u64; (TECHNIQUE_COUNT + 8) / 8];
    effect[TECHNIQUES / 8] = words.as_ptr() as u64;
    effect[PROGRAMS / 8] = table.as_ptr() as u64;
    effect[TECHNIQUE_COUNT / 8] = 3;
    // SAFETY: a block with the fields of an effect, and its two tables.
    assert_eq!(unsafe { programs(effect.as_ptr() as usize) }, [0x20, 0x30]);
    effect[PROGRAMS / 8] = 0;
    // SAFETY: as above, without the programs.
    assert!(unsafe { programs(effect.as_ptr() as usize) }.is_empty());
}
