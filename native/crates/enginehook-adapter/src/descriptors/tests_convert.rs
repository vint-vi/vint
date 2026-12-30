//! The title's step from a CPU address to a byte of the arena: the stubs run
//! as the title would reach them, and the rows.

use enginehook_d3d12::descriptor::arena::{ArenaPlan, Video};
use enginehook_seam::sitetable::{Field, SiteTable};
use enginehook_seam::{near_data, place_code_at};

use super::arena_rows::{self, ARGUMENT_SITES, Form, SEAM_NODES};
use super::convert::{Cell, Site, stub};

const BASE: usize = 0x1_4000_0000;
const R3: u64 = 0x1f6_086b_0000;
const RAM: u64 = 0xae1_0000;
const BYTES: u64 = 16 << 20;

/// `f(address)` through the stub of `site`: rcx to rax, or rsi in place.
fn built(site: Site, r3: usize, cell: usize) -> extern "system" fn(u64) -> u64 {
    let near = tests_near as *const () as usize;
    let code = place_code_at(near, |at| {
        if site == Site::Function {
            return Ok(stub(site, at, r3, cell).expect("near"));
        }
        // push rsi; mov rsi, rcx; call the stub behind; mov rax, rsi; pop rsi; ret.
        let mut code = vec![0x56, 0x48, 0x89, 0xCE, 0xE8, 5, 0, 0, 0, 0x48, 0x89, 0xF0, 0x5E, 0xC3];
        code.extend(stub(site, at + code.len(), r3, cell).expect("near"));
        Ok(code)
    })
    .expect("a page");
    // SAFETY: the code just placed keeps the calling convention.
    unsafe { std::mem::transmute(code) }
}

fn tests_near() {}

#[test]
fn both_steps_name_the_byte_of_the_buffer() {
    let near = tests_near as *const () as usize;
    let data = near_data(near, 8 + size_of::<Cell>()).expect("near data");
    // SAFETY: the zeroed block above, used only here.
    unsafe { (data as *mut u64).write(R3) };
    let cell = data + 8;
    let steps = [Site::Function, Site::Arguments].map(|site| built(site, data, cell));
    // Before the regions exist, and for null, the title's own subtraction.
    for step in steps {
        assert_eq!((step(R3 + 0x120), step(0)), (0x120, 0u64.wrapping_sub(R3)));
    }
    // Above the RAM and below it: the driver chooses.
    for card in [R3 + 0x1_0000_0000, R3 - 0x1_0000_0000] {
        let plan = ArenaPlan::new(R3 as usize, RAM, RAM).unwrap().with_video(Video { cpu: card as usize, bytes: BYTES }).unwrap();
        // SAFETY: the block above has the cell's size and alignment.
        unsafe { &*(cell as *const Cell) }.set(&plan);
        for step in steps {
            for address in [R3, R3 + 0x120, R3 + RAM - 1, card, card + 0x340, card + BYTES - 1] {
                assert_eq!(Some(step(address)), plan.offset_of(address, 1), "{address:#x}");
            }
            // Any other address keeps the title's answer.
            for address in [0, R3 - 16, card + BYTES, card - 1] {
                assert_eq!(step(address), address.wrapping_sub(R3));
            }
        }
    }
}

#[test]
fn a_stub_out_of_reach_of_its_data_is_none() {
    assert!(stub(Site::Function, BASE, BASE + 0x1000, BASE + (3 << 30)).is_none());
    assert!(stub(Site::Arguments, BASE, BASE + (3 << 30), BASE + 0x1000).is_none());
}

#[test]
fn the_rows_are_every_use_of_the_cpu_base() {
    let table = SiteTable::parse(include_str!("../../sites/descriptors.toml")).unwrap();
    let steps: Vec<_> = table
        .sites
        .iter()
        .filter(|entry| entry.seam == SEAM_NODES)
        .map(|entry| arena_rows::decode(entry, BASE).unwrap())
        .filter_map(|row| match row.form {
            Form::ArenaOffset(site, base) => {
                assert!(row.patches());
                assert_eq!(base, 0x1_475D_F140);
                Some((row.rva, site))
            }
            _ => None,
        })
        .collect();
    let arguments = [0x248ccf4, 0x248cdbf, 0x248d30a, 0x248d65a, 0x555e946].map(|rva| (rva, Site::Arguments));
    assert_eq!(arguments.len(), ARGUMENT_SITES);
    assert_eq!(steps, [&[(0x4da8e10, Site::Function)][..], &arguments].concat());
}

#[test]
fn a_step_of_another_shape_or_a_table_without_one_is_refused() {
    let table = SiteTable::parse(include_str!("../../sites/descriptors.toml")).unwrap();
    let row = table.sites.iter().find(|entry| entry.name == "arena_offset_4da8e10").unwrap();
    let mut other = row.clone();
    other.fields.insert("site".into(), Field::Str("arguments".into()));
    assert!(arena_rows::decode(&other, BASE).is_err());
    let rows = |skip: &str| -> Vec<_> {
        let nodes = table.sites.iter().filter(|entry| entry.seam == SEAM_NODES || entry.seam == super::regions::SEAM);
        nodes.filter(|entry| entry.name != skip).map(|entry| arena_rows::decode(entry, BASE).unwrap()).collect()
    };
    assert!(arena_rows::facts(&rows("")).is_ok());
    for skip in ["arena_offset_4da8e10", "arena_offset_555e946", "frame_pool_layout_cba720", "frame_pool_r4_size_cc84f6"] {
        assert!(arena_rows::facts(&rows(skip)).is_err(), "{skip}");
    }
    // A step from another global.
    let mut moved = rows("");
    for row in &mut moved {
        if let Form::ArenaOffset(Site::Function, base) = row.form {
            row.form = Form::ArenaOffset(Site::Function, base + 8);
        }
    }
    assert!(arena_rows::facts(&moved).is_err());
}
