use std::sync::atomic::{AtomicU32, Ordering};

use enginehook_seam::sitetable::SiteTable;

use super::super::install::{rows_of, title_of};
use super::*;

const ROWS: &str = include_str!("../../sites/rt-instance-flags.toml");

#[test]
fn only_the_titles_own_flag_words_are_accepted() {
    for flags in [8, 8 | 4] {
        assert_eq!(strand_flags(flags), Ok(()));
    }
    for flags in [0, 4, 8 | 0x10, 8 | 0x40, 8 | 0x100, 8 | 1] {
        assert_eq!(strand_flags(flags), Err(STRAND_FLAGS), "{flags:#x}");
    }
    for flags in [0x10, 0x20, 0x100] {
        assert_eq!(primitive_flags(flags), Ok(()));
    }
    for flags in [0, 0x30, 0x110, 0x14, 0x24, 0x50, 0x1000_0010] {
        assert_eq!(primitive_flags(flags), Err(PRIMITIVE_FLAGS), "{flags:#x}");
    }
}

#[test]
fn a_position_buffer_is_named_by_its_own_views_descriptor() {
    let mut view = [0u64; 4];
    view[VIEW_DESCRIPTOR / 8] = 0x7_0040;
    let mut buffer = [0u64; 8];
    let index_of = |at: usize| (at == 0x7_0040).then_some(2);
    // SAFETY: local records of the layout the function reads.
    unsafe {
        assert_eq!(slot_of(std::ptr::null(), index_of), Err(POSITION_SLOT));
        assert_eq!(slot_of(buffer.as_ptr().cast(), index_of), Err(POSITION_SLOT), "no view");
        buffer[BUFFER_VIEW / 8] = view.as_ptr() as u64;
        assert_eq!(slot_of(buffer.as_ptr().cast(), index_of), Ok(2));
        assert_eq!(slot_of(buffer.as_ptr().cast(), |_| None), Err(POSITION_SLOT), "outside the heap");
    }
}

#[test]
fn the_rows_name_the_two_creates_and_the_two_arms() {
    let table = SiteTable::parse(ROWS).unwrap();
    let rows = rows_of(&table).unwrap();
    for rva in [0xbf_b1f0, 0xbf_b36e, 0x4ee_0ea6, 0x4ee_0fae] {
        assert!(rows.contains(&(rva, None)), "{rva:#x}");
    }
    let title = title_of(&table, 0x1_4000_0000).unwrap();
    assert_eq!(
        title,
        Title { view_create: 0x1_406e_b740, record_word: 0x1_44ee_1290, strand_first_vertex: 0x1_4840_d8f0 }
    );
    // The two calls of a pair must name one function.
    let moved = blake3::hash(&[0xE8, 0xCE, 0x03, 0xAF, 0xFF]).to_hex().to_string();
    let site = table.sites.iter().find(|s| s.rva == Some(0xbf_b36e)).unwrap();
    let old = blake3::hash(&site.bytes).to_hex().to_string();
    let text = ROWS.replace("bytes = \"e8cd03afff\"", "bytes = \"e8ce03afff\"").replace(&old, &moved);
    assert!(title_of(&SiteTable::parse(&text).unwrap(), 0x1_4000_0000).is_err());
}

/// The strand stub gives the record its first vertex and answers as the
/// title's own function; the record's other words stay.
#[test]
fn the_strand_arm_gets_its_first_vertex_and_the_titles_answer() {
    static FIRST: AtomicU32 = AtomicU32::new(0x1234);
    extern "system" fn answer() -> u32 {
        77
    }
    set_title(Title { view_create: 0, record_word: answer as *const () as usize, strand_first_vertex: FIRST.as_ptr() as usize });
    let mut rec = [0u32; record::STRIDE as usize / 4];
    rec[1] = record::flag::STRANDS;
    let got: u32;
    // SAFETY: the stub as the arm calls it: the record in `rsi`, an aligned
    // stack with home space, every volatile register given up.
    unsafe {
        std::arch::asm!(
            "mov r12, rsi",
            "mov rsi, rcx",
            "mov r13, rsp",
            "and rsp, -16",
            "sub rsp, 32",
            "call {stub}",
            "mov rsp, r13",
            "mov rsi, r12",
            stub = sym strand_record_entry,
            out("r12") _,
            out("r13") _,
            inout("rcx") rec.as_mut_ptr() => _,
            lateout("eax") got,
            clobber_abi("system"),
        );
    }
    FIRST.store(0, Ordering::Relaxed);
    assert_eq!(got, 77);
    let mut want = [0u32; record::STRIDE as usize / 4];
    want[1] = record::flag::STRANDS;
    want[record::POSITION_START as usize / 4] = 0x1234;
    assert_eq!(rec, want);
}
