//! Decode and refusal of the load instruction; the rows' shape.

use enginehook_seam::sitetable::SiteTable;

use super::decode::{Load, decode_load, patched};

const ROWS: &str = include_str!("../../sites/root-srv.toml");

#[test]
fn a_four_byte_load_decodes_and_patches_its_disp() {
    let window = [0x48, 0x8B, 0x50, 0x18, 0x48, 0x39, 0x93];
    let load = decode_load(&window, 4, 0x18).unwrap();
    assert_eq!(load, Load { len: 4, disp_at: 3 });
    assert_eq!(patched(&window, load, 0x38)[..], [0x48, 0x8B, 0x50, 0x38, 0x48, 0x39, 0x93]);
}

#[test]
fn the_r12_sib_load_decodes_with_five_bytes() {
    let window = [0x49, 0x8B, 0x54, 0x24, 0x18, 0x49, 0x39];
    let load = decode_load(&window, 5, 0x18).unwrap();
    assert_eq!(load.disp_at, 4);
    assert_eq!(patched(&window, load, 0x38)[4], 0x38);
}

#[test]
fn every_other_shape_is_a_named_refusal() {
    let cases: [(&[u8], usize); 7] = [
        (&[0x48, 0x8B, 0x50, 0x20, 0, 0, 0], 4),         // another disp
        (&[0x48, 0x8B, 0x48, 0x18, 0, 0, 0], 4),         // into rcx, not rdx
        (&[0x4C, 0x8B, 0x50, 0x18, 0, 0, 0], 4),         // REX.R: r10
        (&[0x48, 0x89, 0x50, 0x18, 0, 0, 0], 4),         // a store
        (&[0x48, 0x8B, 0x90, 0x18, 0, 0, 0], 4),         // disp32 form
        (&[0x49, 0x8B, 0x54, 0x24, 0x18, 0, 0], 4),      // length does not fit the SIB
        (&[0x48, 0x8B, 0x54, 0x4C, 0x18, 0, 0], 5),      // SIB with an index
    ];
    for (bytes, len) in cases {
        assert!(decode_load(bytes, len, 0x18).is_err(), "{bytes:02x?}");
    }
    assert!(decode_load(&[0x48, 0x8B, 0x50], 4, 0x18).is_err());
    assert!(decode_load(&[0x48, 0x8B, 0x50, 0x18, 0], 6, 0x18).is_err());
}

#[test]
fn the_rows_parse_and_every_load_row_decodes_to_the_buffer_record_va() {
    let table = SiteTable::parse(ROWS).expect("the rows parse");
    assert!(table.verify_sites().is_empty());
    assert!(table.image.is_known());
    let mut loads = 0;
    for row in &table.sites {
        assert_eq!(row.blake3, blake3::hash(&row.bytes).to_hex().to_string(), "{}", row.name);
        let text = |k: &str| row.fields.get(k).and_then(|f| f.as_str());
        let int = |k: &str| row.fields.get(k).and_then(|f| f.as_int());
        if text("form") == Some("load-disp") {
            loads += 1;
            let len = int("load_len").unwrap() as usize;
            decode_load(&row.bytes, len, int("old_disp").unwrap() as u8).expect(&row.name);
            assert_eq!(int("new_disp"), Some(0x38), "{}", row.name);
        }
    }
    assert_eq!(loads, 13);
    assert_eq!(table.sites.len(), 16);
}

/// The compute producer handed the record's CPU mapping to
/// `SetComputeRootShaderResourceView`. Its row rewrites the load the engine's
/// own compare and setter read, and the setter's store is the one into
/// `ctx+0xDAC0`.
#[test]
fn the_compute_producer_row_reads_the_record_va_and_its_setter_store_is_checked() {
    let table = SiteTable::parse(ROWS).expect("the rows parse");
    let load = table.entry("load_call_325a359").expect("the compute producer row");
    assert_eq!(load.rva, Some(0x325a33b));
    let decoded = decode_load(&load.bytes, 4, 0x18).expect("mov rdx,[rax+0x18]");
    let new = patched(&load.bytes, decoded, 0x38);
    // mov rdx,[rax+0x38]; cmp [rcx+0xDAC0],rdx (the skip-compare, unchanged).
    assert_eq!(new[..], [0x48, 0x8B, 0x50, 0x38, 0x48, 0x39, 0x91, 0xC0, 0xDA, 0x00, 0x00]);
    let store = table.entry("callee_store_248ffb8").expect("the compute setter's store");
    // mov [rcx+0xDAC0],rdx, inside the setter the producer calls.
    assert_eq!(store.bytes[..], [0x48, 0x89, 0x91, 0xC0, 0xDA, 0x00, 0x00]);
    assert_eq!(store.fields.get("form").and_then(|f| f.as_str()), Some("store-check"));
    assert!(!store.flags.contains(&enginehook_seam::sitetable::Flag::WritesCode), "a check row patches nothing");
}
