//! The row and the flag decode.

use super::decode::{SHADER_FORCE_BIT, force_of};

#[test]
fn the_force_flag_is_bit_six_of_the_shader_byte() {
    assert!(!force_of(None), "no pixel shader: nothing to keep");
    assert!(!force_of(Some(0)));
    assert!(!force_of(Some(!SHADER_FORCE_BIT)));
    assert!(force_of(Some(SHADER_FORCE_BIT)));
    assert!(force_of(Some(0xFF)));
}

#[cfg(windows)]
#[test]
fn the_row_parses_and_carries_the_decision_entry() {
    use enginehook_seam::sitetable::SiteTable;
    let table = SiteTable::parse(include_str!("../../sites/pipeline-ps-order.toml")).expect("the row parses");
    assert!(table.verify_sites().is_empty());
    assert!(table.image.is_known());
    let rows: Vec<_> = table.by_seam(super::SEAM).map(|e| super::install::decode(e).expect("decodes")).collect();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].rva, 0x2479760);
    assert_eq!(rows[0].bytes, [0x55, 0x41, 0x57, 0x41, 0x56]);
}
