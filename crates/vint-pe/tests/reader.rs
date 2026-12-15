//! Synthetic files. Keep the wire offsets independent of the reader's constants.

use vint_pe::implib::{ImportLibrary, LibImportKind};
use vint_pe::{ImageInfo, ImportSymbol, PeError, layout};

const NT: usize = 0x80;
const OPT: usize = NT + 24;
const SECTION: usize = OPT + 240;
const RAW: usize = 0x200;
const BASE: u64 = 0x1_4000_0000;

fn put16(data: &mut [u8], at: usize, value: u16) {
    data[at..at + 2].copy_from_slice(&value.to_le_bytes());
}

fn put32(data: &mut [u8], at: usize, value: u32) {
    data[at..at + 4].copy_from_slice(&value.to_le_bytes());
}

fn put64(data: &mut [u8], at: usize, value: u64) {
    data[at..at + 8].copy_from_slice(&value.to_le_bytes());
}

/// A single section at RVA 0x1000.
fn image() -> Vec<u8> {
    let mut b = vec![0; RAW + 0x200];
    b[..2].copy_from_slice(b"MZ");
    put32(&mut b, 0x3c, NT as u32);
    b[NT..NT + 4].copy_from_slice(b"PE\0\0");
    put16(&mut b, NT + 4, 0x8664);
    put16(&mut b, NT + 6, 1);
    put16(&mut b, NT + 20, 240);
    put16(&mut b, NT + 22, 0x2002);
    put16(&mut b, OPT, 0x20b);
    put64(&mut b, OPT + 24, BASE);
    put32(&mut b, OPT + 32, 0x1000);
    put32(&mut b, OPT + 36, 0x200);
    put32(&mut b, OPT + 56, 0x2000);
    put32(&mut b, OPT + 60, RAW as u32);
    put16(&mut b, OPT + 68, 14);
    put32(&mut b, OPT + 108, 16);
    b[SECTION..SECTION + 5].copy_from_slice(b".data");
    put32(&mut b, SECTION + 8, 0x200);
    put32(&mut b, SECTION + 12, 0x1000);
    put32(&mut b, SECTION + 16, 0x200);
    put32(&mut b, SECTION + 20, RAW as u32);
    b
}

fn directory(b: &mut [u8], index: usize, rva: u32, size: u32) {
    put32(b, OPT + 112 + index * 8, rva);
    put32(b, OPT + 116 + index * 8, size);
}

fn malformed(b: &[u8]) {
    // Make failures in a truncation sweep reproducible from the test log.
    let result = ImageInfo::parse(b);
    assert!(
        matches!(result, Err(PeError::Malformed(_))),
        "length {} produced {result:?}",
        b.len()
    );
}

#[test]
fn header_offsets_require_complete_fields() {
    let mut b = image();
    assert_eq!(layout::file_header_offset(&b), Some(NT + 4));
    assert_eq!(layout::optional_header_offset(&b), Some(OPT));
    assert_eq!(layout::data_directory_offset(&b, 15), Some(SECTION - 8));
    assert_eq!(layout::data_directory_offset(&b, 16), None);
    assert_eq!(layout::read_u64(&b, usize::MAX), None);
    assert_eq!(layout::file_header_offset(&b[..OPT - 1]), None);
    assert_eq!(layout::optional_header_offset(&b[..OPT + 111]), None);
    assert_eq!(layout::data_directory_offset(&b[..SECTION - 1], 15), None);
    put16(&mut b, NT + 20, 112);
    assert_eq!(layout::data_directory_offset(&b, 0), None);
}

#[test]
fn image_kind_and_file_backed_ranges() {
    let mut b = image();
    for len in 0..b.len() {
        malformed(&b[..len]);
    }
    for (virtual_size, backed) in [(0, 0x200), (0x100, 0x100), (0x300, 0x200)] {
        put32(&mut b, SECTION + 8, virtual_size);
        let info = ImageInfo::parse(&b).unwrap();
        assert!(info.is_dll());
        assert_eq!(info.subsystem_name(), "xbox");
        assert_eq!(info.image_base, BASE);
        assert_eq!(info.rva_to_file_offset(0xfff), None);
        assert_eq!(info.rva_to_file_offset(0x1000), Some(RAW as u32));
        assert_eq!(info.rva_to_file_offset(0x1000 + backed), None);
        assert_eq!(
            info.rva_to_file_offset(0xfff + backed),
            Some(0x1ff + backed)
        );
    }
    put16(&mut b, NT + 4, 0xaa64);
    assert!(matches!(ImageInfo::parse(&b), Err(PeError::Unsupported(_))));
}

#[test]
fn rejects_out_of_range_sections_and_entry_points() {
    for (offset, value) in [
        (SECTION + 8, 0x1001),
        (SECTION + 12, u32::MAX),
        (SECTION + 20, u32::MAX),
        (OPT + 16, 0x2000),
    ] {
        let mut b = image();
        put32(&mut b, offset, value);
        malformed(&b);
    }
}

#[test]
fn directory_flags_respect_zero_fields_and_stripped_relocations() {
    let mut b = image();
    directory(&mut b, 3, 0, 8);
    directory(&mut b, 5, 0x1000, 8);
    directory(&mut b, 10, 0x1080, 0);
    let info = ImageInfo::parse(&b).unwrap();
    assert!(info.has_relocations);
    assert!(!info.has_exception_table && !info.has_load_config);
    put16(&mut b, NT + 22, 0x2003);
    directory(&mut b, 3, 0x1040, 8);
    directory(&mut b, 10, 0x1080, 8);
    let info = ImageInfo::parse(&b).unwrap();
    assert!(!info.has_relocations);
    assert!(info.has_exception_table && info.has_load_config);
}

#[test]
fn tls_preserves_call_order_and_requires_a_terminator() {
    let mut b = image();
    directory(&mut b, 9, 0x1000, 40);
    let tls = ImageInfo::parse(&b).unwrap().tls.unwrap();
    assert!(tls.callback_rvas.is_empty());
    put64(&mut b, RAW + 24, BASE + 0x11e8);
    put64(&mut b, RAW + 0x1e8, BASE + 0x1100);
    put64(&mut b, RAW + 0x1f0, BASE + 0x1080);
    let tls = ImageInfo::parse(&b).unwrap().tls.unwrap();
    assert_eq!(tls.directory_rva, 0x1000);
    assert_eq!(tls.callbacks_va, BASE + 0x11e8);
    assert_eq!(tls.callback_rvas, [0x1100, 0x1080]);
    put64(&mut b, RAW + 0x1f8, BASE + 0x1080);
    malformed(&b);
    // The next slot is now mapped but entirely zero-filled.
    put32(&mut b, SECTION + 8, 0x208);
    let tls = ImageInfo::parse(&b).unwrap().tls.unwrap();
    assert_eq!(tls.callback_rvas, [0x1100, 0x1080, 0x1080]);
    // The final slot straddles file data and zero fill. The low bytes
    // of a nonzero pointer must still be checked.
    put32(&mut b, SECTION + 16, 0x1fc);
    malformed(&b);
    put32(&mut b, RAW + 0x1f8, 0);
    let tls = ImageInfo::parse(&b).unwrap().tls.unwrap();
    assert_eq!(tls.callback_rvas, [0x1100, 0x1080]);
}

#[test]
fn tls_validates_directory_size_and_callback_addresses() {
    let mut b = image();
    directory(&mut b, 9, 0x1000, 31);
    malformed(&b);
    directory(&mut b, 9, 0x1000, 40);
    put64(&mut b, RAW + 24, BASE + 0x1040);
    for va in [BASE - 1, BASE + 0x2000, BASE + 0x1_0000_0000] {
        put64(&mut b, RAW + 0x40, va);
        malformed(&b);
    }
}

#[test]
fn tls_limit_allows_the_null_slot_after_the_last_callback() {
    let mut b = image();
    b.resize(RAW + 0x2200, 0);
    put32(&mut b, SECTION + 8, 0x2200);
    put32(&mut b, SECTION + 16, 0x2200);
    put32(&mut b, OPT + 56, 0x4000);
    directory(&mut b, 9, 0x1000, 40);
    put64(&mut b, RAW + 24, BASE + 0x1080);
    for slot in 0..1024 {
        put64(&mut b, RAW + 0x80 + slot * 8, BASE + 0x1100);
    }
    let tls = ImageInfo::parse(&b).unwrap().tls.unwrap();
    assert_eq!(tls.callback_rvas.len(), 1024);
    put64(&mut b, RAW + 0x2080, BASE + 0x1100);
    malformed(&b);
}

#[test]
fn imports_use_the_correct_lookup_table_and_check_each_iat_slot() {
    let mut b = image();
    // Deliberately short directory size. The null descriptor ends the list.
    directory(&mut b, 1, 0x1000, 1);
    put32(&mut b, RAW + 12, 0x10c0);
    put32(&mut b, RAW + 16, 0x1080); // Old linker, no separate lookup table.
    directory(&mut b, 13, 0x1040, 64);
    put32(&mut b, RAW + 0x40, 1);
    put32(&mut b, RAW + 0x44, 0x10c0);
    put32(&mut b, RAW + 0x4c, 0x1100);
    put32(&mut b, RAW + 0x50, 0x1080);
    put64(&mut b, RAW + 0x80, 0x10d0);
    put64(&mut b, RAW + 0x88, (1 << 63) | 17);
    b[RAW + 0xc0..RAW + 0xcb].copy_from_slice(b"Example.Dll");
    put16(&mut b, RAW + 0xd0, 513);
    b[RAW + 0xd2..RAW + 0xd5].copy_from_slice(b"Run");
    let info = ImageInfo::parse(&b).unwrap();
    assert_eq!(info.import_count(), 2);
    for (module, iat) in [(&info.imports[0], 0x1080), (&info.delay_imports[0], 0x1100)] {
        assert_eq!(module.dll, "Example.Dll");
        let entries = &module.entries;
        assert_eq!(
            entries[0].symbol,
            ImportSymbol::Name {
                hint: 513,
                name: "Run".into()
            }
        );
        assert_eq!(entries[0].iat_slot_rva, iat);
        assert_eq!(entries[1].symbol, ImportSymbol::Ordinal(17));
        assert_eq!(entries[1].iat_slot_rva, iat + 8);
    }
    put32(&mut b, RAW, 0x1080);
    put32(&mut b, RAW + 16, 0x1ff0);
    assert_eq!(
        ImageInfo::parse(&b).unwrap().imports[0].entries[1].iat_slot_rva,
        0x1ff8
    );
    for iat in [0, 0x1ff8, u32::MAX] {
        put32(&mut b, RAW + 16, iat);
        malformed(&b);
    }
}

#[test]
fn exports_preserve_aliases_forwarders_and_ordinal_gaps() {
    let mut b = image();
    directory(&mut b, 0, 0x1000, 0x100);
    put32(&mut b, RAW + 16, 17);
    put32(&mut b, RAW + 20, 5);
    put32(&mut b, RAW + 24, 2);
    put32(&mut b, RAW + 28, 0x1040);
    put32(&mut b, RAW + 32, 0x1060);
    put32(&mut b, RAW + 36, 0x1070); // Both name ordinals are zero.
    for (i, address) in [0x1150, 0, 0x1080, 0x1090, 0x1170].into_iter().enumerate() {
        put32(&mut b, RAW + 0x40 + i * 4, address);
    }
    put32(&mut b, RAW + 0x60, 0x10a0);
    put32(&mut b, RAW + 0x64, 0x10a2);
    b[RAW + 0x80..RAW + 0x86].copy_from_slice(b"DLL.#7");
    b[RAW + 0x90..RAW + 0x96].copy_from_slice(b"Lib.Go");
    b[RAW + 0xa0..RAW + 0xa3].copy_from_slice(b"A\0B");
    let exports = ImageInfo::parse(&b).unwrap().exports;
    assert_eq!(
        exports.iter().map(|e| e.ordinal).collect::<Vec<_>>(),
        [17, 17, 19, 20, 21]
    );
    assert_eq!(exports[0].name.as_deref(), Some("A"));
    assert_eq!(exports[1].name.as_deref(), Some("B"));
    assert_eq!(exports[1].rva, Some(0x1150));
    assert_eq!(exports[2].forward.as_deref(), Some("DLL.#7"));
    assert_eq!(exports[3].forward.as_deref(), Some("Lib.Go"));
    assert_eq!(exports[4].name, None);
    put16(&mut b, RAW + 0x72, 5);
    malformed(&b);
}

#[test]
fn codeview_key_uses_windows_guid_order_and_hex_age() {
    let mut b = image();
    directory(&mut b, 6, 0x1000, 28);
    put32(&mut b, RAW + 12, 2);
    put32(&mut b, RAW + 16, 30);
    let record = RAW + 0x40;
    put32(&mut b, RAW + 24, record as u32);
    b[record..record + 4].copy_from_slice(b"RSDS");
    b[record + 4..record + 20]
        .copy_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8, 0, 10, 11, 12, 13, 14, 15, 16]);
    put32(&mut b, record + 20, 42);
    b[record + 24..record + 30].copy_from_slice(b"a.pdb\0");
    let cv = ImageInfo::parse(&b).unwrap().codeview.unwrap();
    assert_eq!(cv.pdb_path, "a.pdb");
    assert_eq!(cv.symbol_key(), "0403020106050807000A0B0C0D0E0F102A");
}

#[test]
fn archive_deduplicates_imports_and_counts_other_members() {
    fn member(archive: &mut Vec<u8>, data: &[u8]) {
        archive.extend_from_slice(format!("{:<48}{:<10}`\n", "x/", data.len()).as_bytes());
        archive.extend_from_slice(data);
        if !data.len().is_multiple_of(2) {
            archive.push(b'\n');
        }
    }
    let mut lib = b"!<arch>\n".to_vec();
    member(&mut lib, b"other");
    let mut object = vec![0; 20];
    put16(&mut object, 2, 0xffff);
    put16(&mut object, 6, 0x8664);
    let strings = b"Run\0Example.dll\0";
    put32(&mut object, 12, strings.len() as u32);
    put16(&mut object, 16, 17);
    object.extend_from_slice(strings);
    for flags in [1, 4, 4, 6] {
        // Data by ordinal, code twice, constant by name.
        put16(&mut object, 18, flags);
        member(&mut lib, &object);
    }
    let parsed = ImportLibrary::parse(&lib).unwrap();
    assert_eq!(parsed.other_members, 1);
    assert_eq!(parsed.imports.len(), 3);
    assert_eq!(parsed.imports[0].dll, "Example.dll");
    assert_eq!(parsed.imports[0].export.to_string(), "Run");
    assert_eq!(parsed.imports[0].kind, LibImportKind::Code);
    assert_eq!(parsed.imports[1].kind, LibImportKind::Const);
    assert_eq!(parsed.imports[2].export, ImportSymbol::Ordinal(17));
    assert_eq!(parsed.imports[2].kind, LibImportKind::Data);
    lib.pop();
    assert!(matches!(
        ImportLibrary::parse(&lib),
        Err(PeError::Malformed(_))
    ));
    // Here the archive member is complete but its import payload is short.
    let mut lib = b"!<arch>\n".to_vec();
    member(&mut lib, &object[..20]);
    assert!(matches!(
        ImportLibrary::parse(&lib),
        Err(PeError::Malformed(_))
    ));
}
