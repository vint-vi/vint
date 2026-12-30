//! The query records' readback rows.

use enginehook_seam::sitetable::SiteTable;

use super::install::{Form, decode, query_facts};
use super::query_records::{self, QueryFacts, create_args_ok, pitch_ok, texture_ok};

const ROWS: &str = include_str!("../../sites/texture.toml");

const FACTS: QueryFacts = QueryFacts {
    create: 0x29134b0,
    format: 50,
    write_end: 0x2926230,
    state: 0x158,
    texture: 0x278,
    context_device: 8,
    context_list: 0x127c8,
    computer: 0x7665d78,
    computer_pitch: 0x10,
};

#[test]
fn the_three_rows_decode_to_the_expected_facts() {
    let table = SiteTable::parse(ROWS).expect("the rows parse");
    let create = decode(table.entry("query_record_create_1429260e0").unwrap()).unwrap();
    assert_eq!((create.rva, create.form), (0x2926120, Form::QueryRecordCreate { callee_rva: 0x29134b0, format: 50 }));
    let end = decode(table.entry("query_record_write_end_141491050").unwrap()).unwrap();
    assert_eq!(
        (end.rva, end.form),
        (
            0x14917a4,
            Form::QueryRecordWriteEnd { callee_rva: 0x2926230, state: 0x158, texture: 0x278, context_device: 8, context_list: 0x127c8 }
        )
    );
    let reader = decode(table.entry("query_record_reader_141491050").unwrap()).unwrap();
    assert_eq!(
        (reader.rva, reader.form),
        (0x1491356, Form::QueryRecordReader { callee_rva: 0x4fd2940, computer: 0x7665d78, computer_pitch: 0x10 })
    );
    let rows: Vec<_> = table.sites.iter().map(|r| decode(r).unwrap()).collect();
    assert_eq!(query_facts(&rows), Some(FACTS));
    // Without the reader row the facts are incomplete: the install refuses.
    let partial: Vec<_> = rows.into_iter().filter(|r| !matches!(r.form, Form::QueryRecordReader { .. })).collect();
    assert_eq!(query_facts(&partial), None);
    // A create row whose rel32 does not reach its callee is refused.
    let moved = ROWS.replacen("callee = 0x29134b0", "callee = 0x29134b1", 1);
    let moved = SiteTable::parse(&moved).expect("the rows parse");
    assert!(decode(moved.entry("query_record_create_1429260e0").unwrap()).is_err());
}

#[test]
fn the_create_and_its_texture_are_the_decoded_shape() {
    assert!(create_args_ok(&FACTS, 50, 0, 0));
    assert!(create_args_ok(&FACTS, 0xAB00 | 50, 0, 0), "dl only");
    assert!(!create_args_ok(&FACTS, 28, 0, 0), "another format");
    assert!(!create_args_ok(&FACTS, 50, 1, 0), "a4 names another layout");
    assert!(!create_args_ok(&FACTS, 50, 0, 1), "a5 != 0 is not class 3");
    assert!(texture_ok(&FACTS, 64, (64, 64, 1, 1, 50)));
    assert!(!texture_ok(&FACTS, 64, (128, 64, 1, 1, 50)));
    assert!(!texture_ok(&FACTS, 64, (64, 64, 1, 2, 50)), "one mip");
    assert!(!texture_ok(&FACTS, 64, (64, 64, 2, 1, 50)), "one slice");
    assert!(!texture_ok(&FACTS, 64, (64, 64, 1, 1, 49)));
}

/// The XG computer of the records (R8G8 64x64 linear) reads source rows at
/// 256 bytes (`native_host::modules::xg`, `the_query_record_computer_pitch`);
/// the D3D12 footprint of the same texture is 256-byte aligned: equal, so the
/// child's rows are the reader's. Anything else is the named pitch stop.
#[test]
fn the_reader_pitch_must_be_the_child_pitch() {
    assert!(pitch_ok(256, 256));
    assert!(!pitch_ok(128, 256), "packed rows would read the wrong texels");
    assert!(!pitch_ok(0, 0), "no pitch read");
    assert_eq!(query_records::PITCH.name(), "texture-query-record-pitch");
    assert_eq!(query_records::SHAPE.name(), "texture-query-record-shape");
    assert_eq!(query_records::NO_LIST.name(), "texture-query-record-list");
}

/// The RIP-relative target of a whole instruction whose disp32 ends `tail`
/// bytes before its end (image RVAs).
fn rip_target(rva: usize, bytes: &[u8], tail: usize) -> usize {
    let at = bytes.len() - tail - 4;
    let disp = i32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
    (rva + bytes.len()).wrapping_add_signed(disp as isize)
}

/// The row's `computer` is the static the engine itself uses, decoded from the
/// instruction bytes: the builder's store `mov [rip+d], rax` after an engine
/// function and the state-3 load `mov r13, [rip+d]` before the slot-5 call.
/// The 0x10-low address holds `{count 32, 4}`, not a pointer: the 148 s live
/// crash read `0x400000000 + 0x10`.
#[test]
fn the_computer_static_is_the_one_the_engine_stores_and_loads() {
    let store = [0x48, 0x89, 0x05, 0x06, 0x0f, 0x84, 0x05];
    let load = [0x4c, 0x8b, 0x2d, 0x32, 0x4a, 0x1d, 0x06];
    assert_eq!(rip_target(0x1e24e6b, &store, 0), FACTS.computer);
    assert_eq!(rip_target(0x149133f, &load, 0), FACTS.computer);
    assert_ne!(FACTS.computer, 0x7665d68, "not the address 0x10 below it");
    assert_eq!(query_records::NO_COMPUTER.name(), "texture-query-record-computer");
}
