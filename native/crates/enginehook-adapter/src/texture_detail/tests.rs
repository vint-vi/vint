//! The rows, the pair they agree on, the refusals and the factor chosen.

use enginehook_seam::sitetable::SiteTable;

use super::install::{Plan, Row, What, decode, plan};
use super::*;

const ROWS: &str = include_str!("../../sites/texture-detail.toml");

fn pack(factor: f32, square: f32) -> u64 {
    u64::from(square.to_bits()) << 32 | u64::from(factor.to_bits())
}

#[test]
fn the_rows_agree_on_the_titles_factor_and_other_rows_are_refused() {
    let table = SiteTable::parse(ROWS).expect("the rows parse");
    assert!(table.verify_sites().is_empty());
    let all: Vec<Row<'_>> = table.sites.iter().map(|s| decode(s).unwrap()).collect();
    assert_eq!(all.len(), 4);
    assert_eq!(plan(&all), Ok(Plan { call_rva: 0xBD_A5EA, scale_rva: 0x549_7190, pair_rva: 0x712_9328 }));
    for skip in 0..all.len() {
        let mut rest = all.clone();
        let row = rest.remove(skip);
        assert!(plan(&rest).is_err(), "row {skip} missing");
        rest.extend([row, row]);
        assert!(plan(&rest).is_err(), "row {skip} twice");
        let mut other = all.clone();
        other[skip].what = match row.what {
            What::Call(_) => What::Pair(0x712_9328),
            What::Square(at) => What::Square(at + 4),
            What::Pair(at) => What::Pair(at + 8),
        };
        assert!(plan(&other).is_err(), "row {skip} names something else");
        let mut changed = table.clone();
        changed.sites[skip].bytes[4] ^= 1;
        assert!(decode(&changed.sites[skip]).is_err(), "row {skip} changed");
    }
}

#[test]
fn a_lower_factor_takes_the_titles_place_and_nothing_else_is_written() {
    let shipped = pack(1.0, 1.0);
    assert_eq!(lowered(shipped, 100), None);
    assert_eq!(lowered(shipped, 50), Some(pack(0.5, 0.25)));
    assert_eq!(lowered(shipped, 90), Some(pack(0.9, 0.9 * 0.9)));
    // A title that asks less than the user keeps its own.
    assert_eq!(lowered(pack(0.5, 0.25), 80), None);
    assert_eq!(lowered(pack(0.5, 0.25), 50), None);
    assert_eq!(lowered(pack(0.8, 0.64), 60), Some(pack(0.6, 0.6 * 0.6)));
}
