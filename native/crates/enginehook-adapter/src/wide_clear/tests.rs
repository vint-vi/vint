//! The rows (decode, shape, refusals), when the target counts as zero, the
//! arguments the clear's hook hands on, and when the readers run.

use std::sync::atomic::Ordering::SeqCst;

use enginehook_seam::sitetable::SiteTable;

use super::install::{Form, Row, decode, shape};
use super::*;

const ROWS: &str = include_str!("../../sites/wide-clear.toml");
const A: usize = 0x1000;
const B: usize = 0x2000;

fn table() -> SiteTable {
    SiteTable::parse(ROWS).expect("the rows parse")
}

#[test]
fn the_rows_decode_and_have_their_shape() {
    let table = table();
    assert!(table.verify_sites().is_empty());
    let rows: Vec<Row<'_>> = table.sites.iter().map(|s| decode(s).unwrap()).collect();
    assert_eq!(shape(&rows), Ok(()));
    let target = |form| rows.iter().find(|r| r.form == form).unwrap().target_rva;
    assert_eq!(target(Form::Begin), 0x201_57A0);
    assert_eq!(target(Form::Clear), 0xCF_03F0);
    assert_eq!(target(Form::Make), 0x7B_4DC0);
    assert_eq!(target(Form::Read), 0x150_ED50);
    // The set's count and the two draw counts of one block of globals.
    assert_eq!(target(Form::DrawnMain), target(Form::Entries) + 0x10);
    assert_eq!(target(Form::DrawnOther), target(Form::DrawnMain) + 4);
}

#[test]
fn a_missing_a_doubled_and_a_changed_row_are_refused() {
    let table = table();
    let all: Vec<Row<'_>> = table.sites.iter().map(|s| decode(s).unwrap()).collect();
    for skip in 0..all.len() {
        let mut rest = all.clone();
        let row = rest.remove(skip);
        assert!(shape(&rest).is_err(), "row {skip} missing");
        rest.extend([row, row]);
        assert!(shape(&rest).is_err(), "row {skip} twice");
        let mut changed = table.clone();
        let last = changed.sites[skip].bytes.len() - 1;
        changed.sites[skip].bytes[last] ^= 1;
        assert!(decode(&changed.sites[skip]).is_err(), "row {skip} changed");
    }
}

/// One pass: what the one before drew, the set now, and the clear.
fn pass(zero: &Zero, drew: bool, effects: u32, texture: usize) -> bool {
    zero.begins(drew, effects);
    zero.clearing(texture)
}

#[test]
fn the_first_clear_stays_and_an_empty_pass_makes_the_next_needless() {
    let zero = Zero::new();
    assert!(!pass(&zero, false, 0, A), "never cleared yet");
    assert!(pass(&zero, false, 0, A));
    // This pass draws, but on a target that is still zero: its own clear goes.
    assert!(pass(&zero, false, 3, A));
    assert!(!pass(&zero, true, 0, A), "drawn into");
    assert!(pass(&zero, false, 0, A));
}

#[test]
fn effects_without_a_counted_draw_keep_the_clear() {
    let zero = Zero::new();
    pass(&zero, false, 2, A);
    assert!(!pass(&zero, false, 2, A));
    assert_eq!(zero.begins(false, 0), 2);
    assert!(!zero.clearing(A));
}

#[test]
fn a_draw_from_a_set_that_was_empty_keeps_the_clear() {
    let zero = Zero::new();
    pass(&zero, false, 0, A);
    assert!(!pass(&zero, true, 0, A));
}

#[test]
fn a_second_pass_of_a_frame_that_has_no_clear_is_judged_too() {
    let zero = Zero::new();
    pass(&zero, false, 0, A);
    // The title's own branch without a clear: only the begin is seen.
    zero.begins(false, 1);
    assert!(!pass(&zero, true, 0, A));
}

#[test]
fn another_a_remade_and_a_missing_target_are_cleared() {
    let zero = Zero::new();
    pass(&zero, false, 0, A);
    assert!(!pass(&zero, false, 0, B));
    assert!(!pass(&zero, false, 0, A));
    zero.forget();
    assert!(!pass(&zero, false, 0, A));
    assert!(!pass(&zero, false, 0, 0));
    assert!(!pass(&zero, false, 0, 0));
}

#[test]
fn only_a_pass_that_began_empty_and_drew_nothing_leaves_zero() {
    let zero = Zero::new();
    zero.begins(false, 0);
    assert!(!zero.still(false), "never cleared");
    zero.clearing(A);
    assert!(zero.still(false));
    assert!(!zero.still(true), "drawn from a set that was empty");
    pass(&zero, false, 2, A);
    assert!(!zero.still(false), "effects in the set");
    // A frame's second pass, which has no clear, after one that drew.
    pass(&zero, false, 0, A);
    zero.begins(true, 0);
    assert!(!zero.still(false));
    zero.clearing(A);
    assert!(zero.still(false));
    zero.forget();
    assert!(!zero.still(false), "made again");
    pass(&zero, false, 0, 0);
    assert!(!zero.still(false), "no target");
}

static SEEN: [AtomicUsize; 7] = [const { AtomicUsize::new(0) }; 7];

extern "system" fn title_clear(a: usize, b: u32, c: *const usize, d: usize, e: u8, f: u8, g: u8) -> usize {
    for (seen, value) in SEEN.iter().zip([a, b as usize, c as usize, d, e as usize, f as usize, g as usize]) {
        seen.store(value, SeqCst);
    }
    77
}

extern "system" fn title_other(a: usize, _: usize, _: usize, _: usize) -> usize {
    a + 1
}

/// The only test that uses the seam's own state.
#[test]
fn the_hooks_hand_the_titles_arguments_on() {
    let (entries, drawn) = (AtomicU32::new(0), AtomicU32::new(0));
    ENTRIES.store(entries.as_ptr() as usize, SeqCst);
    DRAWN[0].store(drawn.as_ptr() as usize, SeqCst);
    DRAWN[1].store(drawn.as_ptr() as usize, SeqCst);
    BEGIN.store(title_other as *const () as usize, SeqCst);
    MAKE.store(title_other as *const () as usize, SeqCst);
    CLEAR.store(title_clear as *const () as usize, SeqCst);
    READ_CALL.store(title_other as *const () as usize, SeqCst);

    let target = [0usize, A];
    let targets = [target.as_ptr() as usize];
    let frame = |colour: usize| {
        assert_eq!(pass_begins(4, 0, 0, 0), 5);
        assert_eq!(bind_and_clear(11, 1, targets.as_ptr(), 13, 1, 0, 1), 77);
        let seen: Vec<usize> = SEEN.iter().map(|word| word.load(SeqCst)).collect();
        assert_eq!(seen, [11, 1, targets.as_ptr() as usize, 13, colour, 0, 1]);
    };
    const RUN: usize = 7;
    const LEFT_OUT: usize = 0;
    let read = || target_read(6, 0, 0, 0);
    frame(1);
    assert_eq!(read(), LEFT_OUT);
    frame(0);
    drawn.store(1, SeqCst);
    assert_eq!(read(), RUN, "this pass drew");
    frame(1);
    drawn.store(0, SeqCst);
    entries.store(1, SeqCst);
    frame(0);
    assert_eq!(read(), RUN, "effects in the set");
    entries.store(0, SeqCst);
    frame(1);
    assert_eq!(read(), LEFT_OUT);
    assert_eq!(target_made(8, 0, 0, 0), 9);
    assert_eq!(read(), RUN, "made again");
    frame(1);
    // No target bound: the title's call as it is.
    let none = [0usize];
    bind_and_clear(11, 0, none.as_ptr(), 13, 1, 0, 1);
    assert_eq!(SEEN[4].load(SeqCst), 1);
}
