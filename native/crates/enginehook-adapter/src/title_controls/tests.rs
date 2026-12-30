use std::cell::RefCell;

use enginehook_seam::sitetable::SiteTable;

use super::install::{What, decode};
use super::*;

const ROWS: &str = include_str!("../../sites/title-controls.toml");

fn table() -> SiteTable {
    SiteTable::parse(ROWS).expect("the rows parse")
}

#[test]
fn the_rows_name_the_three_calls_the_four_functions_and_the_manager() {
    let table = table();
    assert!(table.verify_sites().is_empty());
    let rows: Vec<_> = table.sites.iter().map(|row| decode(row).unwrap()).map(|row| (row.rva, row.what)).collect();
    assert_eq!(
        rows,
        [
            (0x41cb948, What::Commit(0x544ac20)),
            (0x41cc420, What::SetValue),
            (0xb1b050, What::FindControl),
            (0x544ad56, What::Manager(0xab77b90)),
            (0x2c687d0, What::ReelSetting),
            (0x45174b0, What::Partner),
            (0x6fb542, What::PromptShown(0x6fb720)),
            (0x6fab8d, What::RoundEnd(0x6fac20)),
        ]
    );
}

#[test]
fn a_row_that_reaches_something_else_is_refused() {
    for (row, byte) in [(0, 1), (3, 3), (6, 1), (7, 1)] {
        let mut table = table();
        table.sites[row].bytes[byte] ^= 1;
        assert_eq!(decode(&table.sites[row]).err().map(|r| r.name()), Some("title-controls-site-row"));
    }
}

#[test]
fn another_image_is_refused_before_its_code_is_read() {
    let table = table();
    let mut other = table.image.clone();
    other.blake3 = "0".repeat(64);
    assert_eq!(install_table(&table, 0, &other).unwrap_err().name(), "title-controls-image-mismatch");
}

#[test]
fn a_table_without_one_of_its_rows_is_refused() {
    for gone in ["commit_call", "reel_setting", "partner", "prompt_shown_call", "prompts_end_call"] {
        let mut table = table();
        table.sites.retain(|row| row.name != gone);
        assert_eq!(install_table(&table, 0, &table.image).unwrap_err().name(), "title-controls-site-row");
    }
}

#[test]
fn rest_comes_before_pressed_and_unknown_names_do_nothing() {
    let id = |name: u32| ControlId { index: if name == 9 { 0 } else { name as u16 }, generation: 3, zero: 0 };
    let set = RefCell::new(Vec::new());
    let wanted = Wanted { pressed: Names::of(&[5, 9]), held_back: Names::of(&[7, 5]) };
    apply(&wanted, id, |id, value| set.borrow_mut().push((id.index, id.generation, value)));
    assert_eq!(*set.borrow(), [(7, 3, 0.0), (5, 3, 0.0), (5, 3, 1.0)]);
    let many: Vec<u32> = (1..100).collect();
    assert_eq!(Names::of(&many).iter().count(), MOST);
}

/// The engine's array of `items`, which must outlive it.
fn array<T>(items: &[T]) -> [usize; 2] {
    [items.len() << 32 | items.len(), items.as_ptr() as usize]
}

/// A mapping with this array of sources.
fn mapping(sources: &[usize; 2], active: bool) -> [usize; 9] {
    let mut m = [0_usize; 9];
    m[2] = sources.as_ptr() as usize;
    m[8] = usize::from(active) << 8;
    m
}

/// The sources of a mapping with one pad button.
pub(super) fn source(code: u32) -> [[u32; 3]; 1] {
    [[code, NO_SOURCE, 0]]
}

/// A manager of controls from 1 on, each with one active mapping.
pub(super) struct Manager {
    _kept: Vec<Box<[usize]>>,
    table: Vec<u32>,
}

impl Manager {
    pub(super) fn at(&self) -> usize {
        self.table.as_ptr() as usize
    }
}

pub(super) fn manager_of(sources: &[&[[u32; 3]; 1]]) -> Manager {
    let mut kept: Vec<Box<[usize]>> = Vec::new();
    let mut keep = |words: &[usize]| {
        kept.push(words.into());
        kept.last().map_or(0, |words| words.as_ptr() as usize)
    };
    let mut controls = vec![0_usize; (sources.len() + 1) * CONTROL_SIZE / 8];
    for (i, sources) in sources.iter().enumerate() {
        let mut one = mapping(&[0; 2], true);
        one[2] = keep(&array(&sources[..]));
        let mapping = keep(&one);
        let mappings = [1 << 32 | 1, keep(&[mapping])];
        controls[(i + 1) * CONTROL_SIZE / 8..][..2].copy_from_slice(&mappings);
    }
    let mut table = vec![0_u32; 0x60 / 4];
    table[CONTROL_COUNT / 4] = sources.len() as u32 + 1;
    let controls = keep(&controls);
    table[CONTROLS / 4] = controls as u32;
    table[CONTROLS / 4 + 1] = (controls >> 32) as u32;
    Manager { _kept: kept, table }
}

#[test]
fn the_button_is_the_active_mappings_own() {
    // B alone; a chord of X, then X alone.
    let (b, x) = ([[0x3005, NO_SOURCE, 0]], [[0x3007, 0x3008, 0], [0x3007, NO_SOURCE, 0]]);
    let (b_list, x_list) = (array(&b), array(&x));
    let maps = [mapping(&b_list, false), mapping(&x_list, true)];
    let maps: Vec<usize> = maps.iter().map(|m| m.as_ptr() as usize).collect();
    let mut controls = vec![0_usize; 3 * CONTROL_SIZE / 8];
    controls[CONTROL_SIZE / 8..][..2].copy_from_slice(&array(&maps));
    let mut manager = vec![0_u32; 0x60 / 4];
    manager[CONTROL_COUNT / 4] = 3;
    let at = manager.as_mut_ptr() as usize;
    // SAFETY: `manager`, `controls` and the lists have the engine's shape.
    unsafe {
        ((at + CONTROLS) as *mut usize).write_unaligned(controls.as_ptr() as usize);
        let id = |index| ControlId { index, generation: 1, zero: 0 };
        assert_eq!(pad_button(at, id(1)), Some(0x3007));
        assert_eq!(pad_button(at, id(2)), None, "no mapping");
        assert_eq!((pad_button(at, id(0)), pad_button(at, id(3))), (None, None));
    }
}

/// One stick or the other, by the layout; off unless the control is on.
#[test]
fn a_stick_is_told_only_while_its_control_is_on() {
    let (left, right) = ([[0x3010, NO_SOURCE, 0]], [[0x3012, NO_SOURCE, 0]]);
    let (left_list, right_list) = (array(&left), array(&right));
    let read = |layout: [bool; 2], flags: usize| {
        let maps = [mapping(&left_list, layout[0]), mapping(&right_list, layout[1])];
        let maps = [maps[0].as_ptr() as usize, maps[1].as_ptr() as usize];
        let mut controls = vec![0_usize; 2 * CONTROL_SIZE / 8];
        let one = &mut controls[CONTROL_SIZE / 8..];
        one[..2].copy_from_slice(&array(&maps));
        one[CONTROL_FLAGS / 8] = flags;
        let mut manager = vec![0_u32; 0x60 / 4];
        manager[CONTROL_COUNT / 4] = 2;
        let at = manager.as_mut_ptr() as usize;
        // SAFETY: `manager`, `controls` and the lists have the engine's shape.
        unsafe {
            ((at + CONTROLS) as *mut usize).write_unaligned(controls.as_ptr() as usize);
            stick_axis(at, ControlId { index: 1, generation: 1, zero: 0 })
        }
    };
    assert_eq!((read([false, true], 2), read([true, false], 0xA)), (Some(0x3012), Some(0x3010)));
    assert_eq!(read([false, true], 0xD), None, "switched off");
    assert_eq!(read([false, false], 2), None, "no mapping of it is active");
}
