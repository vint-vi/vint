//! The CPU texel source: the linear pitch the copy uses is the one the host
//! XG computer answers a selector-0 description with, and the rows decode.

use super::cpu_source::{MIPS, PLAN, SELECTOR, linear_pitch, mip_rows, one_mip};
use enginehook_seam::sitetable::SiteTable;

use super::cpu_descriptor::{COMPUTER, MAX_DESCRIPTORS, WRAPPER_PITCH, wrapper_pitch};
use super::install::{CPU_SOURCE_SITES, DESCRIPTOR_SITES, Form, decode, linear_swizzle_bytes, number_descriptors};

#[test]
fn linear_pitch_is_the_layout_pitch_in_bytes() {
    // (dxgi, width, height, pitch bytes): measured through the contract
    // `Layout` (the host XG answer), 256-aligned for every shape.
    for (format, w, h, pitch) in [
        (98, 1024, 2112, 4096),
        (71, 512, 1056, 1024),
        (56, 1024, 2112, 2048),
        (56, 4, 4, 256),
        (28, 256, 128, 1024),
        (28, 512, 8, 2048),
        (41, 256, 256, 1024),
    ] {
        assert_eq!(linear_pitch(format, w, h), Ok(pitch), "{format} {w}x{h}");
    }
    assert_eq!(linear_pitch(0, 4, 4), Err(PLAN));
}

#[test]
fn the_selector_is_the_description_byte_8() {
    assert_eq!(SELECTOR, 8);
    assert_eq!(MIPS, 10);
}

#[test]
fn the_two_readback_item_rows_decode() {
    let table = SiteTable::parse(include_str!("../../sites/texture.toml")).expect("the rows parse");
    let forms: Vec<(usize, Form)> = table.sites.iter().map(|r| decode(r).unwrap()).map(|r| (r.rva, r.form)).collect();
    let computers = forms.iter().filter(|(rva, f)| *rva == 0x979ae9 && *f == Form::LinearComputerCall { callee_rva: 0x979bc0 });
    assert_eq!(computers.count(), CPU_SOURCE_SITES);
    let sources = forms.iter().filter(|(rva, f)| *rva == 0x979b06 && *f == Form::CpuTexelSource);
    assert_eq!(sources.count(), CPU_SOURCE_SITES);
}

#[test]
fn the_descriptor_ramp_and_swizzle_rows_decode() {
    let table = SiteTable::parse(include_str!("../../sites/texture.toml")).expect("the rows parse");
    let mut rows: Vec<_> = table.sites.iter().map(|r| decode(r).unwrap()).collect();
    number_descriptors(&mut rows).expect("eight descriptors fit");
    // (call rva, descriptor computer rva): the rip target of each saver's store
    // before its call.
    let want = [
        (0xb46cb, 0x7ed0420),
        (0xb4751, 0x7ec8960),
        (0xb47d2, 0x7ed03e0),
        (0x1f29d2, 0x7eceb60),
        (0x2deceb, 0x7ed0440),
        (0x2e78289, 0x7eca1e0),
        (0x2e7832b, 0x7ecba60),
        (0x2e783cb, 0x7ed0400),
    ];
    let mut indices = Vec::new();
    for (rva, computer) in want {
        let row = rows.iter().find(|r| r.rva == rva).expect("row");
        let Form::CpuTexelDescriptor { callee_rva, computer_rva, index } = row.form else { panic!("{rva:#x}") };
        assert_eq!((callee_rva, computer_rva), (0x4fd2940, computer), "{rva:#x}");
        indices.push(index);
    }
    indices.sort_unstable();
    assert_eq!(indices, (0..DESCRIPTOR_SITES).collect::<Vec<_>>());
    assert!(DESCRIPTOR_SITES <= MAX_DESCRIPTORS);
    let ramp = rows.iter().find(|r| r.rva == 0x77a75d).expect("ramp");
    assert_eq!(ramp.form, Form::CpuTexelCall { callee_rva: 0x4fd2940 });
    let ramp_computer = rows.iter().find(|r| r.rva == 0x77a876).expect("ramp computer");
    assert_eq!(ramp_computer.form, Form::LinearComputerCall { callee_rva: 0x979bc0 });
    let swizzle = rows.iter().find(|r| r.rva == 0x2e7a6a8).expect("swizzle");
    assert_eq!(swizzle.form, Form::LinearSwizzle);
    assert_eq!(linear_swizzle_bytes(swizzle.bytes), [0x41, 0xb5, 0x00, 0x90, 0x49, 0xc1, 0xe7, 0x04]);
}

#[test]
fn a_ninth_descriptor_is_refused() {
    let table = SiteTable::parse(include_str!("../../sites/texture.toml")).expect("the rows parse");
    let mut rows: Vec<_> = table.sites.iter().map(|r| decode(r).unwrap()).collect();
    let extra = rows.iter().find(|r| matches!(r.form, Form::CpuTexelDescriptor { .. })).expect("one");
    let extra = super::install::Row { name: extra.name, rva: extra.rva, bytes: extra.bytes, form: extra.form };
    rows.push(extra);
    assert!(number_descriptors(&mut rows).is_err());
}

#[test]
fn the_wrapper_pitch_is_its_u32_at_16_and_never_zero() {
    let mut wrapper = [0u8; 0x48];
    wrapper[WRAPPER_PITCH..WRAPPER_PITCH + 4].copy_from_slice(&4096u32.to_le_bytes());
    // SAFETY: a local buffer standing in for the wrapper.
    assert_eq!(unsafe { wrapper_pitch(wrapper.as_ptr() as usize) }, Ok(4096));
    wrapper[WRAPPER_PITCH..WRAPPER_PITCH + 4].copy_from_slice(&0u32.to_le_bytes());
    // SAFETY: a local wrapper covering the pitch field.
    assert_eq!(unsafe { wrapper_pitch(wrapper.as_ptr() as usize) }, Err(COMPUTER));
    // SAFETY: a null wrapper is refused before any read.
    assert_eq!(unsafe { wrapper_pitch(0) }, Err(COMPUTER));
}

#[test]
fn two_threads_on_one_texture_make_one_copy_and_share_it() {
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::{Barrier, Mutex};

    use enginehook_core::resources::Key;

    use crate::first_copy::FirstCopy;

    // The tie table the book keeps: attach refuses a second child by name.
    let gate = FirstCopy::new();
    let tie: Mutex<Option<usize>> = Mutex::new(None);
    let copies = AtomicU32::new(0);
    let parent = Key { index: 7, generation: 1 };
    let other = Key { index: 8, generation: 1 };
    let threads = 8;
    let start = Barrier::new(threads);
    let answers: Vec<_> = std::thread::scope(|s| {
        let handles: Vec<_> = (0..threads)
            .map(|t| {
                let (gate, tie, copies, start) = (&gate, &tie, &copies, &start);
                let key = if t % 4 == 3 { other } else { parent };
                s.spawn(move || {
                    start.wait();
                    gate.run(
                        key,
                        || (key == parent).then(|| *tie.lock().unwrap()).flatten().map(Ok),
                        || {
                            if key == parent {
                                copies.fetch_add(1, Ordering::SeqCst);
                                std::thread::sleep(std::time::Duration::from_millis(20));
                                let mut tie = tie.lock().unwrap();
                                if tie.is_some() {
                                    return Err(enginehook_contract::refusal::Refusal::new("readback-child-twice"));
                                }
                                *tie = Some(0x1000);
                            }
                            Ok(0x1000)
                        },
                    )
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });
    assert!(answers.iter().all(|a| *a == Ok(0x1000)), "{answers:?}");
    assert_eq!(copies.load(Ordering::SeqCst), 1);
}

#[test]
fn a_refused_first_copy_lets_the_next_asker_try() {
    use enginehook_core::resources::Key;

    use super::cpu_source::WAIT;
    use crate::first_copy::FirstCopy;

    let gate = FirstCopy::new();
    let parent = Key { index: 3, generation: 2 };
    assert_eq!(gate.run(parent, || None::<Result<u32, _>>, || Err(WAIT)), Err(WAIT));
    assert_eq!(gate.run(parent, || None, || Ok(5)), Ok(5));
}

/// The builder's description of one item (`+0x00`..`+0x20`).
fn item(w: u16, h: u16, d: u16, kind: u8, format: u8, mips: u8, mip: u32) -> [u8; 0x20] {
    let mut b = [0u8; 0x20];
    b[0..2].copy_from_slice(&w.to_le_bytes());
    b[2..4].copy_from_slice(&h.to_le_bytes());
    b[4..6].copy_from_slice(&d.to_le_bytes());
    b[6] = kind;
    b[7] = format;
    b[8] = 9;
    b[10] = mips;
    b[0x10..0x14].copy_from_slice(&mip.to_le_bytes());
    b
}

#[test]
fn an_item_of_a_later_mip_is_described_as_that_mip_alone() {
    let mut first = item(512, 256, 1, 1, 98, 10, 0);
    // SAFETY: a whole description, here and below.
    assert_eq!(unsafe { one_mip(first.as_mut_ptr()) }, (0, 2048));
    assert_eq!(first, { let mut b = item(512, 256, 1, 1, 98, 1, 0); b[8] = 0; b });
    // Mip 3 of the same texture, and the 1x1 end of the chain.
    let mut third = item(512, 256, 1, 1, 98, 10, 3);
    // SAFETY: a local item of the size `one_mip` rewrites.
    assert_eq!(unsafe { one_mip(third.as_mut_ptr()) }, (3, 256));
    assert_eq!(third, { let mut b = item(64, 32, 1, 1, 98, 1, 0); b[8] = 0; b });
    let mut last = item(512, 256, 1, 1, 98, 10, 9);
    // SAFETY: a local item, as above.
    assert_eq!(unsafe { one_mip(last.as_mut_ptr()) }, (9, 256));
    assert_eq!((last[0], last[2]), (1, 1));
    // A render target's rows in the copy have no metadata plane.
    let mut target = item(64, 64, 1, 1, 28, 1, 0);
    target[0x18] = 0x28;
    // SAFETY: a local item, as above.
    unsafe { one_mip(target.as_mut_ptr()) };
    assert_eq!(target[0x18], 8);
    // Only a volume's depth shrinks: an array keeps its slices.
    let mut volume = item(32, 32, 32, 3, 28, 3, 2);
    // SAFETY: a local item, as above.
    assert_eq!(unsafe { one_mip(volume.as_mut_ptr()) }, (2, 256));
    assert_eq!(volume[4], 8);
    let mut array = item(32, 32, 6, 1, 28, 3, 2);
    // SAFETY: a local item, as above.
    unsafe { one_mip(array.as_mut_ptr()) };
    assert_eq!(array[4], 6);
}

#[test]
fn every_mip_has_its_own_rows_in_the_copy() {
    use enginehook_contract::plan::{Dimension, TextureShape};
    let plan = |dimension, format, width, height, depth_or_array, mips| {
        let mut plan = super::decode::decode(
            &super::record::Record {
                bind: 8,
                flags: super::record::TAG_TEXTURE << 7,
                width: 64,
                height: 64,
                depth_or_array: 1,
                kind: 1,
                format: 28,
                mips: 1,
                ..Default::default()
            },
            None,
        )
        .expect("a static texture")
        .plan;
        plan.format = format;
        plan.shape = TextureShape { dimension, width, height, depth_or_array, mips, samples: 1 };
        plan
    };
    // A stand-in's texels are not the ones the reader expects.
    let mut stand_in = plan(Dimension::Texture2D, 28, 32, 32, 1, 1);
    stand_in.flags.stand_in = true;
    assert_eq!(mip_rows(&stand_in, None).err(), Some(super::STAND_IN_READBACK));
    let bc7 = plan(Dimension::Texture2D, 98, 512, 256, 1, 10);
    let mips = mip_rows(&bc7, None).unwrap();
    assert_eq!(mips.len(), 10);
    assert_eq!((mips[0].offset, mips[0].pitch, mips[0].rows), (0, 2048, 64));
    assert_eq!((mips[1].offset, mips[1].pitch, mips[1].rows), (2048 * 64, 1024, 32));
    for pair in mips.windows(2) {
        assert!(pair[1].offset >= pair[0].end() && pair[1].offset % 512 == 0, "{pair:?}");
    }
    assert_eq!((mips[9].pitch, mips[9].rows, mips[9].depth), (256, 1, 1));
    // A stated pitch is mip 0's only.
    let stated = mip_rows(&bc7, Some(4096)).unwrap();
    assert_eq!((stated[0].pitch, stated[1].pitch, stated[1].offset), (4096, 1024, 4096 * 64));
    // A volume's mips lose depth; an array copies its first slice.
    let volume = mip_rows(&plan(Dimension::Texture3D, 28, 32, 32, 32, 2), None).unwrap();
    assert_eq!((volume[0].depth, volume[1].depth), (32, 16));
    assert_eq!(volume[1].offset, 256 * 32 * 32);
    assert_eq!(mip_rows(&plan(Dimension::Texture2D, 28, 32, 32, 6, 1), None).unwrap()[0].depth, 1);
}
