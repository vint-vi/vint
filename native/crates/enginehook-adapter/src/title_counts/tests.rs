//! The title-count rows (decode, shape, refusals), the entry stub run on a
//! function of ours, and the sums.

use std::sync::atomic::{AtomicU32, AtomicU64};

use enginehook_seam::sitetable::SiteTable;

use super::budgets::Budget;
use super::install::{Fact, Form, Row, decode, shape};
use super::{geometry_reads, phases, sets};

const ROWS: &str = include_str!("../../sites/title-counts.toml");

fn rows(table: &SiteTable) -> Vec<Row<'_>> {
    table.sites.iter().map(|s| decode(s).unwrap()).collect()
}

#[test]
fn the_rows_decode_and_other_rows_are_refused() {
    let table = SiteTable::parse(ROWS).expect("the rows parse");
    assert!(table.verify_sites().is_empty());
    let all = rows(&table);
    assert_eq!(shape(&all), Ok(()));
    let target = |fact| all.iter().find_map(|r| matches!(r.form, Form::Fact { fact: f, .. } if f == fact).then_some(r.form));
    assert_eq!(target(Fact::SkinFirst), Some(Form::Fact { fact: Fact::SkinFirst, target: 0x856_2654 }));
    assert_eq!(target(Fact::MovingWide), Some(Form::Fact { fact: Fact::MovingWide, target: 0x842_07D8 }));
    for skip in 0..all.len() {
        let mut rest = all.clone();
        let row = rest.remove(skip);
        assert!(shape(&rest).is_err(), "row {skip} missing");
        rest.extend([row, row]);
        assert!(shape(&rest).is_err(), "row {skip} twice");
        let mut changed = table.clone();
        changed.sites[skip].bytes[4] ^= 1;
        assert!(decode(&changed.sites[skip]).is_err(), "row {skip} changed");
    }
    // Every entry leaves room for the jump and copies no call.
    for row in all.iter().filter(|r| !matches!(r.form, Form::Fact { .. } | Form::Read { .. })) {
        assert!((5..=19).contains(&row.bytes.len()) && !row.bytes.contains(&0xE8), "{}", row.name);
    }
}

#[test]
#[cfg(all(windows, target_arch = "x86_64"))]
fn the_entry_stub_keeps_the_argument_and_goes_on() {
    static PLACES: [AtomicU64; 1024] = [const { AtomicU64::new(0) }; 1024];
    // `lea rax, [rcx+rdx]; nop`, then `ret` where the function goes on.
    let near = the_entry_stub_keeps_the_argument_and_goes_on as *const () as usize;
    let back = enginehook_seam::place_code(near, &[0xC3]).unwrap();
    let code = phases::stub(PLACES.as_ptr() as usize, &[0x48, 0x8D, 0x04, 0x11, 0x90], back);
    let at = enginehook_seam::place_code(near, &code).unwrap();
    // SAFETY: the stub placed above: two integers in, one out, no stack use.
    let add = unsafe { std::mem::transmute::<usize, extern "system" fn(u64, u64) -> u64>(at) };
    assert_eq!(add(0x7_0027_0025, 3), 0x7_0027_0028);
    // SAFETY: trivially.
    let thread = unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() };
    assert_eq!(phases::kept(&PLACES, thread), Some(0x0027_0025));
    // Another thread on the same place reads nothing of this one.
    assert_eq!(phases::kept(&PLACES, thread + 4096), None);
}

#[test]
fn only_a_create_on_the_stack_gives_phases() {
    let creates = [0x100..0x180, 0x900..0xA00];
    assert!(phases::inside("0x34c001>0x17f>0x55", &creates));
    assert!(!phases::inside("0x34c001>0x180", &creates) && !phases::inside("-", &creates));
}

#[test]
fn a_set_is_written_when_its_answer_changes() {
    let seen: Vec<AtomicU32> = (0..64).map(|_| AtomicU32::new(0)).collect();
    let part = 0x1_2345_6780;
    let asks = [(2048, false), (2048, false), (1024, true), (1024, true), (2048, true)];
    assert_eq!(asks.map(|(resolution, fits)| sets::new_answer(&seen, part, resolution, fits)), [true, false, true, false, true]);
}

#[test]
fn a_batch_of_builds_ends_where_the_scratch_starts_again() {
    use crate::xdxr::capacity::batch_step;
    let mut batch = 0;
    assert_eq!(batch_step(&mut batch, 0, 100, 1024), None);
    assert_eq!(batch_step(&mut batch, 256, 300, 1024), None);
    // 768 in use: 256 more fit, so the title ended this batch for another reason.
    assert_eq!(batch_step(&mut batch, 0, 256, 1024), Some((768, false)));
    assert_eq!(batch_step(&mut batch, 256, 512, 1024), None);
    assert_eq!(batch_step(&mut batch, 0, 257, 1024), Some((768, true)));
}

#[test]
fn a_budget_gives_a_second_and_starts_again() {
    let budget = Budget::new("some");
    for value in [10, 100, 40] {
        budget.frame(value, 100);
    }
    let mut out = String::new();
    budget.row(3, [2, 64], &mut out);
    assert_eq!(out, "3\tsome\t100\t3\t40\t50\t100\t1\t2\t64\n");
    out.clear();
    budget.row(4, [0, 0], &mut out);
    assert_eq!(out, "");
}

#[test]
fn a_vertex_buffer_is_fresh_until_it_was_opened_a_short_time_ago() {
    let seen: Vec<AtomicU64> = (0..64).map(|_| AtomicU64::new(0)).collect();
    let content = 0x1_2345_6780;
    let opens = [0, 5, 10_005, 10_006, 20_007];
    assert_eq!(opens.map(|now| geometry_reads::fresh(&seen, content, now)), [true, false, false, false, true]);
}
