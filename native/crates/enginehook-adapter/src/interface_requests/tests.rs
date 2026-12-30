//! The rule on the title's 494 prepared programs, the rows and their refusals.

use std::collections::HashSet;

use enginehook_seam::sitetable::SiteTable;

use super::install::{Form, ROWS, decode, shape};
use super::numbers::{Use, selectable};
use super::rule::{Interface, Shared, States};
use super::*;

/// The numbers of the slots the builder prepares, from the title's table.
#[rustfmt::skip]
const PREPARED: [u32; 494] = [
    0x1, 0x2, 0x3, 0x4, 0x5, 0x6, 0x7, 0x8, 0x9, 0xa, 0xb, 0xc, 0xd, 0xe, 0xf, 0x10, 0x11, 0x12, 0x13, 0x14, 0x15,
    0x16, 0x17, 0x18, 0x19, 0x1a, 0x1b, 0x1c, 0x1d, 0x1e, 0x1f, 0x20, 0x101, 0x102, 0x103, 0x104, 0x105, 0x106,
    0x107, 0x108, 0x109, 0x10a, 0x10b, 0x10c, 0x10d, 0x10e, 0x10f, 0x110, 0x111, 0x112, 0x113, 0x114, 0x115, 0x116,
    0x117, 0x118, 0x119, 0x11a, 0x11b, 0x11c, 0x11d, 0x11e, 0x11f, 0x120, 0x201, 0x203, 0x205, 0x207, 0x209, 0x20b,
    0x20d, 0x20f, 0x211, 0x213, 0x215, 0x217, 0x219, 0x21b, 0x21d, 0x21f, 0x301, 0x303, 0x305, 0x307, 0x309, 0x30b,
    0x30d, 0x30f, 0x311, 0x313, 0x315, 0x317, 0x319, 0x31b, 0x31d, 0x31f, 0x1001, 0x1002, 0x1003, 0x1004, 0x1005,
    0x1006, 0x1007, 0x1008, 0x1009, 0x100a, 0x100b, 0x100c, 0x100d, 0x100e, 0x100f, 0x1010, 0x1011, 0x1012, 0x1013,
    0x1014, 0x1015, 0x1016, 0x1017, 0x1018, 0x1019, 0x101a, 0x101b, 0x101c, 0x101d, 0x101e, 0x101f, 0x1020, 0x1201,
    0x1203, 0x1205, 0x1207, 0x1209, 0x120b, 0x120d, 0x120f, 0x1211, 0x1213, 0x1215, 0x1217, 0x1219, 0x121b, 0x121d,
    0x121f, 0x2001, 0x2002, 0x2003, 0x2004, 0x2005, 0x2006, 0x2007, 0x2008, 0x2009, 0x200a, 0x200b, 0x200c, 0x200d,
    0x200e, 0x200f, 0x2010, 0x2011, 0x2012, 0x2013, 0x2014, 0x2015, 0x2016, 0x2017, 0x2018, 0x2019, 0x201a, 0x201b,
    0x201c, 0x201d, 0x201e, 0x201f, 0x2020, 0x2201, 0x2203, 0x2205, 0x2207, 0x2209, 0x220b, 0x220d, 0x220f, 0x2211,
    0x2213, 0x2215, 0x2217, 0x2219, 0x221b, 0x221d, 0x221f, 0x40001, 0x40002, 0x40005, 0x40006, 0x400020, 0x400021,
    0x400024, 0x400025, 0x400028, 0x400029, 0x40002c, 0x40002d, 0x400120, 0x400121, 0x400124, 0x400125, 0x400128,
    0x400129, 0x40012c, 0x40012d, 0x400220, 0x400224, 0x400228, 0x40022c, 0x400320, 0x400324, 0x400328, 0x40032c,
    0x401020, 0x401021, 0x401024, 0x401025, 0x401028, 0x401029, 0x40102c, 0x40102d, 0x401220, 0x401224, 0x401228,
    0x40122c, 0x402020, 0x402021, 0x402024, 0x402025, 0x402028, 0x402029, 0x40202c, 0x40202d, 0x402220, 0x402224,
    0x402228, 0x40222c, 0x404000, 0x404001, 0x404004, 0x404005, 0x404008, 0x404009, 0x40400c, 0x40400d, 0x404100,
    0x404101, 0x404104, 0x404105, 0x404108, 0x404109, 0x40410c, 0x40410d, 0x404200, 0x404204, 0x404208, 0x40420c,
    0x404300, 0x404304, 0x404308, 0x40430c, 0x405000, 0x405001, 0x405004, 0x405005, 0x405008, 0x405009, 0x40500c,
    0x40500d, 0x405200, 0x405204, 0x405208, 0x40520c, 0x406000, 0x406001, 0x406004, 0x406005, 0x406008, 0x406009,
    0x40600c, 0x40600d, 0x406200, 0x406204, 0x406208, 0x40620c, 0x800000, 0x800002, 0x800008, 0x80000a, 0x800010,
    0x800012, 0x800018, 0x80001a, 0x880000, 0x880002, 0x880008, 0x88000a, 0x880010, 0x880012, 0x880018, 0x88001a,
    0x900000, 0x900001, 0x900002, 0x900003, 0x900008, 0x900009, 0x90000a, 0x90000b, 0x900010, 0x900011, 0x900012,
    0x900013, 0x900018, 0x900019, 0x90001a, 0x90001b, 0xc00000, 0x1400000, 0x1400002, 0x1400004, 0x1400006,
    0x1400020, 0x1400022, 0x1400024, 0x1400026, 0x1800000, 0x1800002, 0x1800020, 0x1800022, 0x1880000, 0x1880002,
    0x1880020, 0x1880022, 0x1c00000, 0x1c00002, 0x1c00020, 0x1c00022, 0x1c00800, 0x1c00802, 0x1c00820, 0x1c00822,
    0x1c01000, 0x1c01002, 0x1c01020, 0x1c01022, 0x1c04000, 0x1c04002, 0x1c04020, 0x1c04022, 0x1c04800, 0x1c04802,
    0x1c04820, 0x1c04822, 0x1c05000, 0x1c05002, 0x1c05020, 0x1c05022, 0x1c10000, 0x1c10002, 0x1c10020, 0x1c10022,
    0x1c10800, 0x1c10802, 0x1c10820, 0x1c10822, 0x1c12000, 0x1c12002, 0x1c12020, 0x1c12022, 0x1c14000, 0x1c14002,
    0x1c14020, 0x1c14022, 0x1c14800, 0x1c14802, 0x1c14820, 0x1c14822, 0x1c16000, 0x1c16002, 0x1c16020, 0x1c16022,
    0x1c48000, 0x1c48002, 0x1c48020, 0x1c48022, 0x1c48800, 0x1c48802, 0x1c48820, 0x1c48822, 0x1c4a000, 0x1c4a002,
    0x1c4a020, 0x1c4a022, 0x1c4c000, 0x1c4c002, 0x1c4c020, 0x1c4c022, 0x1c4c800, 0x1c4c802, 0x1c4c820, 0x1c4c822,
    0x1c4e000, 0x1c4e002, 0x1c4e020, 0x1c4e022, 0x1c60000, 0x1c60002, 0x1c60020, 0x1c60022, 0x1c60800, 0x1c60802,
    0x1c60820, 0x1c60822, 0x1c62000, 0x1c62002, 0x1c62020, 0x1c62022, 0x1c64000, 0x1c64002, 0x1c64020, 0x1c64022,
    0x1c64800, 0x1c64802, 0x1c64820, 0x1c64822, 0x1c66000, 0x1c66002, 0x1c66020, 0x1c66022, 0x2000000, 0x2000020,
    0x2000200, 0x2000220, 0x2000400, 0x2000420, 0x3400000, 0x3400001, 0x3400004, 0x3400005, 0x3400010, 0x3400011,
    0x3400014, 0x3400015, 0x3400020, 0x3400021, 0x3400024, 0x3400025, 0x3400030, 0x3400031, 0x3400034, 0x3400035,
    0x3400100, 0x3400101, 0x3400104, 0x3400105, 0x3400110, 0x3400111, 0x3400114, 0x3400115, 0x3400120, 0x3400121,
    0x3400124, 0x3400125, 0x3400130, 0x3400131, 0x3400134, 0x3400135, 0x3404000, 0x3404001, 0x3404004, 0x3404005,
    0x3404010, 0x3404011, 0x3404014, 0x3404015, 0x3404100, 0x3404101, 0x3404104, 0x3404105, 0x3404110, 0x3404111,
    0x3404114, 0x3404115, 0x3c00000, 0x3c00001, 0x4000000,
];

/// Handles as the title interns them: the prepared blends are six states.
fn states() -> States {
    let mut blend: [u16; BLENDS] = std::array::from_fn(|index| 100 + index as u16);
    // Normal, premultiplied, and the two the premultiplied half repeats.
    blend[1] = blend[0];
    blend[20] = blend[21];
    blend[23] = blend[3];
    let mut depth: [u16; DEPTHS] = std::array::from_fn(|mode| 200 + mode as u16);
    depth[5] = depth[4];
    States { blend, depth }
}

fn use_of(number: u32) -> Use {
    selectable().get(&number).copied().unwrap_or(Use::Never)
}

#[test]
fn the_prepared_programs_by_use() {
    let selectable = selectable();
    let count = |how| PREPARED.iter().filter(|n| selectable.get(n).copied().unwrap_or(Use::Never) == how).count();
    assert_eq!([Use::Never, Use::Plain, Use::Multiply, Use::Any].map(count), [136, 77, 79, 202]);
    assert_eq!(PREPARED.iter().collect::<HashSet<_>>().len(), PREPARED.len());
}

#[test]
fn numbers_the_code_writes_itself_are_drawn_with_every_blend() {
    // The clears, the rectangle and its batch, the text layer, filter type 11;
    // a number the title does not know falls to the first slot, number 1.
    for number in [4, 0x80_0000, 0x80_0008, 0xC0_0000, 1, 9, 0xA, 0x209, 0x400_0000] {
        assert_eq!(use_of(number), Use::Any, "{number:#x}");
    }
}

#[test]
fn colour_goes_with_the_depth_modes_that_write_it() {
    let states = states();
    let pair = |how, blend: usize, mode: usize| states.unselectable(how, states.blend[blend], states.depth[mode]);
    for blend in [0, 1, 3, 8, 21, 36, 38] {
        assert!(!pair(Use::Any, blend, 1) && !pair(Use::Any, blend, 6));
        assert!([2, 3, 4, 5].into_iter().all(|mode| pair(Use::Any, blend, mode)));
    }
    assert!(pair(Use::Any, 40, 1) && pair(Use::Any, 40, 6));
    assert!([2, 3, 4, 5].into_iter().all(|mode| !pair(Use::Any, 40, mode)));
}

#[test]
fn the_multiply_programs_take_multiply_or_blending_off() {
    let states = states();
    let left = |how| {
        [0, 1, 3, 8, 21, 36, 38, 40].map(|blend: usize| {
            states.unselectable(how, states.blend[blend], states.depth[if blend == 40 { 2 } else { 1 }])
        })
    };
    assert_eq!(left(Use::Plain), [false, false, true, false, false, false, false, false]);
    assert_eq!(left(Use::Multiply), [false, false, false, true, false, true, true, false]);
    assert_eq!(left(Use::Any), [false; 8]);
    assert_eq!(left(Use::Never), [true; 8]);
}

#[test]
fn a_state_the_builder_does_not_request_is_not_judged() {
    let states = states();
    // Depth mode 9, blend 5, and a handle of neither table.
    assert!(!states.unselectable(Use::Any, states.blend[1], states.depth[9]));
    assert!(!states.unselectable(Use::Plain, states.blend[5], states.depth[4]));
    assert!(!states.unselectable(Use::Any, 7, states.depth[1]));
    assert!(states.unselectable(Use::Never, 7, 7));
}

#[test]
fn a_program_is_known_by_its_object_and_a_rebuild_replaces_it() {
    let states = states();
    let mut interface = Interface::new();
    let (normal, off) = (states.blend[0], states.depth[1]);
    assert_eq!(interface.left_out(0x10, normal, off), None);
    let never = PREPARED.into_iter().find(|&n| use_of(n) == Use::Never).expect("one is never drawn");
    interface.note(0x10, never, states).expect("new");
    interface.note(0x20, 1, states).expect("new");
    interface.note(0x20, 1, states).expect("the same again");
    assert_eq!(interface.left_out(0x10, normal, off), Some(never));
    assert_eq!(interface.left_out(0x20, normal, off), None);
    assert_eq!(interface.left_out(0x20, states.blend[40], off), Some(1));
    assert_eq!(interface.note(0x10, 1, states), Err(Shared { had: never }));
    // Another object for the number: the old address says nothing any more.
    interface.note(0x30, never, states).expect("a rebuild");
    assert_eq!(interface.left_out(0x10, normal, off), None);
    assert_eq!(interface.left_out(0x30, normal, off), Some(never));
}

/// The builder's walk, once for each set of targets.
#[test]
fn the_whole_build_leaves_out_28781() {
    const COLOURS: [usize; 8] = [0, 1, 3, 8, 21, 36, 38, 40];
    let mut states = states();
    // Add and mode 16 are the two other colour states; mode 18 is premultiplied.
    states.blend[38] = states.blend[21];
    let mut interface = Interface::new();
    for (slot, number) in PREPARED.into_iter().enumerate() {
        interface.note(0x1000 + slot, number, states).expect("one object each");
    }
    let (mut left, mut passed) = (HashSet::new(), HashSet::new());
    // Four colour formats without and with depth, then the G-buffer's set.
    for (targets, with_depth) in (0..4).map(|t| (t, false)).chain((0..4).map(|t| (t, true))).chain([(4, false)]) {
        for (slot, number) in PREPARED.into_iter().enumerate() {
            for blend in COLOURS {
                let modes: &[usize] = match (with_depth, number) {
                    (false, _) => &[1],
                    (true, 0x80_0008) => &[1, 2, 3, 4, 6],
                    (true, _) => &[1, 4, 6],
                };
                for &mode in modes {
                    let (object, b, d) = (0x1000 + slot, states.blend[blend], states.depth[mode]);
                    let set = if interface.left_out(object, b, d).is_some() { &mut left } else { &mut passed };
                    set.insert((object, b, d, targets, with_depth));
                }
            }
        }
    }
    // 102 states each, and the 48 more of the clear.
    assert_eq!(left.len() + passed.len(), 494 * 102 + 48);
    assert_eq!(left.len(), 28_781);
}

#[test]
fn the_rows_decode_and_another_shape_is_refused() {
    let table = SiteTable::parse(ROWS).expect("the rows parse");
    assert!(table.verify_sites().is_empty());
    assert!(table.image.is_known());
    let rows: Vec<_> = table.by_seam(SEAM).map(|site| decode(site).expect("decodes")).collect();
    assert_eq!((rows.len(), table.sites.len()), (29, 29));
    assert_eq!(shape(&rows), Ok(()));
    // No row, a request missing, one twice, or two targets for one form.
    assert!(shape(&[]).is_err() && shape(&rows[1..]).is_err());
    let request = rows.iter().position(|row| row.form == Form::Request).expect("a request");
    let mut fewer = rows.clone();
    fewer.remove(request);
    assert!(shape(&fewer).is_err());
    let mut twice = rows.clone();
    twice[request] = twice[request + 1];
    assert!(shape(&twice).is_err());
    let mut other = rows.clone();
    other[request].target_rva += 1;
    assert!(shape(&other).is_err());
    let mut changed = table.clone();
    changed.sites[0].bytes[4] ^= 1;
    assert!(decode(&changed.sites[0]).is_err());
}

#[test]
fn a_key_is_read_where_the_title_writes_it() {
    let mut key = [0u8; 0x20];
    key[..8].copy_from_slice(&0x1234_5678_9ABCu64.to_le_bytes());
    key[0x10..0x14].copy_from_slice(&[0x01, 0x02, 0x03, 0x04]);
    // SAFETY: a block of a key's size.
    assert_eq!(unsafe { states_of(key.as_ptr()) }, (0x1234_5678_9ABC, 0x0201, 0x0403));
}
