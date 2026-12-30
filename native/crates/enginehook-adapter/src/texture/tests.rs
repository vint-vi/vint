//! The pure decode: arms in the engine's order, shape, flags, content and
//! every named refusal. No device.

use enginehook_contract::plan::{Decode, Dimension, Purpose, UavCompanion};
use enginehook_contract::refusal::Refusal;

use super::decode::{Arm, Content, decide_arm, decode, linear_size, samples, shape};
use super::record::{RECORD_READ_LEN, REQUEST_READ_LEN, Record, Request, TAG_TEXTURE, off, req_off};


/// A 2D RGBA8 SRV record (tag 19, class 0), 64x32, 3 mips, one slice.
pub(super) fn rec() -> Record {
    Record {
        bind: 0x08,
        flags: TAG_TEXTURE << 7,
        width: 64,
        height: 32,
        depth_or_array: 1,
        kind: 1,
        format: 28,
        selector: 0,
        msaa: 0,
        mips: 3,
        flags_c: 0,
        flags_d: 0,
        view_format: 0,
        state_slot: 0,
    }
}

fn src() -> Request {
    Request { src: 0x1000, window: 0, window_len: 0, alias: 0, ..Default::default() }
}

fn name(r: Result<super::decode::Decoded, Refusal>) -> &'static str {
    r.expect_err("a refusal").name()
}

#[test]
fn the_record_and_request_are_read_at_their_offsets() {
    let mut b = vec![0u8; RECORD_READ_LEN];
    b[off::BIND..off::BIND + 2].copy_from_slice(&0x88u16.to_le_bytes());
    b[off::FLAGS..off::FLAGS + 2].copy_from_slice(&0x0988u16.to_le_bytes());
    b[off::WIDTH..off::WIDTH + 2].copy_from_slice(&0x20u16.to_le_bytes());
    b[off::HEIGHT..off::HEIGHT + 2].copy_from_slice(&0x10u16.to_le_bytes());
    b[off::DEPTH_OR_ARRAY..off::DEPTH_OR_ARRAY + 2].copy_from_slice(&1u16.to_le_bytes());
    b[off::KIND] = 1;
    b[off::FORMAT] = 0x1c;
    b[off::SELECTOR] = 5;
    b[off::MSAA] = 0;
    b[off::MIPS] = 1;
    b[off::FLAGS_C] = 0x40;
    let r = Record::parse(&b).unwrap();
    assert_eq!((r.bind, r.width, r.height, r.kind, r.format), (0x88, 0x20, 0x10, 1, 0x1c));
    assert_eq!((r.tag(), r.alloc_class()), (TAG_TEXTURE, 1));
    assert!(Record::parse(&b[..RECORD_READ_LEN - 1]).is_err());
    let mut q = vec![0u8; REQUEST_READ_LEN];
    q[req_off::WINDOW..req_off::WINDOW + 8].copy_from_slice(&7u64.to_le_bytes());
    q[req_off::WINDOW_LEN..req_off::WINDOW_LEN + 8].copy_from_slice(&0x4000u64.to_le_bytes());
    q[req_off::ALIAS..req_off::ALIAS + 4].copy_from_slice(&9u32.to_le_bytes());
    assert_eq!(Request::parse(&q).unwrap(), Request { src: 0, window: 7, window_len: 0x4000, alias: 9, ..Default::default() });
    // Only the dword is the alias: the byte at +0x24 and the stack padding
    // after it never select arm A.
    let mut q = vec![0u8; 0x28];
    q[0x24..0x28].copy_from_slice(&[1, 0xCC, 0xCC, 0xCC]);
    assert_eq!(Request::parse(&q).unwrap().alias, 0);
}

#[test]
fn arms_follow_the_engine_order() {
    let mut r = rec();
    let alias = Request { alias: 1, ..src() };
    r.flags_c = 0x18;
    assert_eq!(decide_arm(&r, Some(&alias)), Arm::Alias, "A before everything");
    let mut b = rec();
    b.bind = 0x100;
    b.flags |= 1 << 3;
    b.flags_c = 0x18;
    assert_eq!(decide_arm(&b, None), Arm::CpuAccess, "B before C/E");
    b.flags &= !(3 << 3);
    assert_eq!(decide_arm(&b, None), Arm::PlacedAtWindow, "B needs class 1/2");
    assert_eq!(decide_arm(&r, None), Arm::PlacedAtWindow, "C before E");
    r.flags_c = 0x08;
    assert_eq!(decide_arm(&r, None), Arm::Display);
    assert_eq!(decide_arm(&rec(), Some(&src())), Arm::Placed);
}

#[test]
fn a_linear_source_is_a_gpu_only_plan_with_its_tight_engine_size() {
    let d = decode(&rec(), Some(&src())).unwrap();
    assert_eq!(d.plan.purpose, Purpose::GpuOnly);
    assert_eq!(d.plan.decode, Decode::None);
    assert_eq!(d.plan.format, 28);
    assert_eq!((d.plan.shape.width, d.plan.shape.height, d.plan.shape.mips), (64, 32, 3));
    let len = (64 * 32 + 32 * 16 + 16 * 8) * 4;
    assert_eq!(d.content, Content::Linear { src: 0x1000, len });
    // Arrays and cubes are slice-major: the chain times the slices.
    let mut cube = rec();
    cube.kind = 2;
    cube.depth_or_array = 6;
    let d = decode(&cube, Some(&src())).unwrap();
    assert_eq!(d.plan.shape.dimension, Dimension::Texture2D);
    assert_eq!(d.content, Content::Linear { src: 0x1000, len: len * 6 });
}

#[test]
fn targets_have_their_flags_and_no_content() {
    let mut r = rec();
    r.bind = 0x188 & !0x100 | 0x20;
    let d = decode(&r, None).unwrap();
    assert_eq!(d.content, Content::None);
    assert!(d.plan.flags.render_target && d.plan.flags.unordered_access);
    assert!(!d.plan.flags.depth_stencil && !d.plan.flags.display);
    // Depth without SRV denies the SRV; with SRV the engine's typeless twin.
    let mut ds = rec();
    ds.bind = 0x40;
    ds.format = 40;
    let d = decode(&ds, None).unwrap();
    assert!(d.plan.flags.depth_stencil && d.plan.flags.deny_shader_resource);
    assert_eq!(d.plan.format, 40);
    ds.bind = 0x48;
    for (console, twin) in [(55u8, 53u32), (20, 19), (40, 39)] {
        ds.format = console;
        let d = decode(&ds, None).unwrap();
        assert_eq!(d.plan.format, twin);
        assert!(!d.plan.flags.deny_shader_resource);
    }
    // The console D16S8 goes through `host_format` (host D32S8), and its SRV
    // twin is the D32S8 typeless.
    ds.bind = 0x40;
    ds.format = 118;
    assert_eq!(decode(&ds, None).unwrap().plan.format, 20);
    ds.bind = 0x48;
    assert_eq!(decode(&ds, None).unwrap().plan.format, 19);
}

#[test]
fn display_targets_are_ordinary_render_targets() {
    let mut r = rec();
    r.bind = 0x28;
    r.mips = 1;
    r.flags_c = 0x08;
    let d = decode(&r, None).unwrap();
    assert!(d.plan.flags.render_target && !d.plan.flags.display);
    assert!(!d.plan.flags.unordered_access);
    r.flags_d = 0x10;
    assert!(decode(&r, None).unwrap().plan.flags.unordered_access, "+0x45 bit 4");
    assert_eq!(name(decode(&r, Some(&src()))), "texture-target-with-content");
}

#[test]
fn shapes_follow_the_builder() {
    let mut r = rec();
    r.format = 71; // BC1: rounded to 4.
    r.width = 30;
    r.height = 2;
    let s = shape(&r).unwrap();
    assert_eq!((s.width, s.height), (32, 4));
    r.kind = 3;
    r.depth_or_array = 8;
    assert_eq!(shape(&r).unwrap().dimension, Dimension::Texture3D);
    assert_eq!(samples(0), Some(1));
    assert_eq!(samples(3), Some(8));
    assert_eq!(samples(5), Some(1));
    assert_eq!(samples(17), Some(16));
    assert_eq!(samples(18), None);
    let s = shape(&rec()).unwrap();
    assert_eq!(linear_size(&s, 4, 1), Some((64 * 32 + 32 * 16 + 16 * 8) * 4));
}

#[test]
fn every_unported_arm_and_shape_is_named() {
    let alias = Request { alias: 1, ..src() };
    assert_eq!(name(decode(&rec(), Some(&alias))), "texture-alias-unported");
    let mut b = rec();
    b.bind = 0x100;
    b.flags |= 2 << 3;
    assert_eq!(name(decode(&b, Some(&src()))), "texture-readback-with-content");
    let mut b2 = b;
    b2.format = 71;
    assert_eq!(name(decode(&b2, None)), "texture-readback-unported", "block rows");
    // Class 2 on a placed texture is GPU memory (only the alloc rounding);
    // at a console window it stays refused.
    let mut placed2 = rec();
    placed2.flags |= 2 << 3;
    assert_eq!(decode(&placed2, None).expect("placed class 2").plan.purpose, Purpose::GpuOnly);
    let mut windowed2 = rec();
    windowed2.flags |= 2 << 3;
    windowed2.flags_c = 0x10;
    assert_eq!(name(decode(&windowed2, None)), "texture-readback-unported", "class 2 at a window");
    let mut cpu_rt = rec();
    cpu_rt.flags |= 1 << 3;
    cpu_rt.bind = 0x228;
    assert_eq!(name(decode(&cpu_rt, None)), "texture-cpu-write-unported", "a CPU-access (arm B) target");
    let mut cpu_3d = rec();
    cpu_3d.flags |= 1 << 3;
    cpu_3d.kind = 3;
    assert_eq!(name(decode(&cpu_3d, None)), "texture-cpu-write-unported", "a CPU-written volume");
    let mut holder = rec();
    holder.flags |= 3 << 3;
    assert_eq!(name(decode(&holder, None)), "texture-alloc-class-unknown");
    let mut tag = rec();
    tag.flags = 0x2C << 7;
    assert_eq!(name(decode(&tag, None)), "texture-record-tag");
    let window = Request { src: 0, window: 0x2000, window_len: 1 << 20, alias: 0, ..Default::default() };
    let mut two_plane = rec();
    two_plane.format = 20;
    assert_eq!(name(decode(&two_plane, Some(&window))), "texture-depth-stencil-content");
    assert_eq!(name(decode(&two_plane, Some(&src()))), "texture-depth-stencil-content");
    let mut placed = rec();
    placed.flags_c = 0x10;
    assert_eq!(name(decode(&placed, None)), "texture-placed-without-window");
    assert_eq!(name(decode(&placed, Some(&Request { window_len: 16, ..window }))), "texture-detile-source-size");
    let mut uav = rec();
    uav.bind = 0x88;
    let landed = decode(&uav, Some(&src())).expect("a UAV texture takes linear initial content");
    assert!(matches!(landed.content, Content::Linear { .. }));
    assert!(landed.plan.flags.unordered_access);
    let mut rt = rec();
    rt.bind = 0x28;
    let landed = decode(&rt, Some(&src())).expect("a render target takes linear initial content");
    assert!(matches!(landed.content, Content::Linear { .. }));
    let mut ds = rec();
    ds.bind = 0x48;
    assert_eq!(name(decode(&ds, Some(&src()))), "texture-target-with-content");
    // Block sources (the DDS loader's images): blocks per mip, the engine's
    // `+3 & ~3` edges times its bits per texel.
    let mut bc = rec();
    bc.format = 71;
    let landed = decode(&bc, Some(&src())).expect("a BC1 linear source lands");
    // 64x32, 3 mips: 16x8 + 8x4 + 4x2 blocks of 8 bytes.
    assert_eq!(landed.content, Content::Linear { src: 0x1000, len: (16 * 8 + 8 * 4 + 4 * 2) * 8 });
    let mut tail = Record { format: 77, width: 8, height: 8, mips: 4, ..rec() };
    // BC3 8x8 with mips down to 1x1: 2x2 + 1 + 1 + 1 blocks of 16 bytes.
    let landed = decode(&tail, Some(&src())).expect("a BC3 chain to 1x1 lands");
    assert_eq!(landed.content, Content::Linear { src: 0x1000, len: (4 + 1 + 1 + 1) * 16 });
    tail.kind = 2;
    tail.depth_or_array = 6;
    let cube = decode(&tail, Some(&src())).expect("a BC3 cube lands");
    assert_eq!(cube.content, Content::Linear { src: 0x1000, len: 6 * (4 + 1 + 1 + 1) * 16 });
    let mut bc_volume = Record { kind: 3, depth_or_array: 4, ..bc };
    bc_volume.mips = 1;
    let landed = decode(&bc_volume, Some(&src())).expect("a BC1 volume lands");
    assert_eq!(landed.content, Content::Linear { src: 0x1000, len: 16 * 8 * 4 * 8 });
    // An edge off the 4-grid whose rows still agree at every mip lands
    // (70 -> 72: 18, 9, 5 blocks either way); one that differs is refused.
    let odd = Record { width: 70, ..bc };
    assert!(decode(&odd, Some(&src())).is_ok());
    let differ = Record { width: 9, height: 4, mips: 2, ..bc };
    assert_eq!(name(decode(&differ, Some(&src()))), "texture-source-block-unported");
    let mut msaa = rec();
    msaa.msaa = 2;
    msaa.mips = 1;
    assert_eq!(name(decode(&msaa, Some(&src()))), "texture-source-msaa");
    for (fmt, why) in [(1u8, "texture-unknown-format"), (121, "texture-unknown-format")] {
        let mut f = rec();
        f.format = fmt;
        assert_eq!(name(decode(&f, None)), why, "format {fmt}");
    }
    for bad in [
        |r: &mut Record| r.width = 0,
        |r: &mut Record| r.mips = 0,
        |r: &mut Record| r.mips = 17,
        |r: &mut Record| r.depth_or_array = 0,
        |r: &mut Record| r.msaa = 18,
        |r: &mut Record| r.kind = 4,
        |r: &mut Record| r.kind = 0,
    ] {
        let mut r = rec();
        bad(&mut r);
        assert_eq!(name(decode(&r, None)), "texture-shape");
    }
}

#[test]
fn class_1_is_cpu_written_and_arm_b_class_2_is_readback() {
    use enginehook_contract::plan::Purpose;
    // The holder (bind 8, class 1) with its zero source: uploaded at create,
    // then written by the CPU through the lock.
    let mut holder = rec();
    holder.flags |= 1 << 3;
    let d = decode(&holder, Some(&src())).unwrap();
    assert_eq!(d.plan.purpose, Purpose::Upload { persistent_map: false });
    assert!(matches!(d.content, Content::Linear { .. }));
    // Arm B class 1 (bind 0x100): CPU-written too.
    let mut b = rec();
    b.bind = 0x100;
    b.flags |= 1 << 3;
    let d = decode(&b, None).unwrap();
    assert_eq!(d.plan.purpose, Purpose::Upload { persistent_map: false });
    // No view bind: the engine's linear upload source, never a texture.
    assert!(d.plan.flags.copy_source);
    assert!(!decode(&holder, Some(&src())).unwrap().plan.flags.copy_source, "the holder stays a texture");
    // Arm B class 2: the readback staging of an engine function.
    b.flags ^= 3 << 3;
    let d = decode(&b, None).unwrap();
    assert_eq!(d.plan.purpose, Purpose::Readback);
    assert_eq!(d.content, Content::None);
}

#[test]
fn a_volume_source_is_linear_with_halving_depth_per_mip() {
    // 64x32x4 RGBA8, 3 mips: each mip holds max(1, 4 >> m) contiguous
    // slices of w x h x 4 bytes.
    let mut volume = rec();
    volume.kind = 3;
    volume.depth_or_array = 4;
    let d = decode(&volume, Some(&src())).unwrap();
    assert_eq!(d.plan.shape.dimension, Dimension::Texture3D);
    assert_eq!(d.plan.decode, Decode::None);
    let len = 64 * 32 * 4 * 4 + 32 * 16 * 2 * 4 + 16 * 8 * 4;
    assert_eq!(d.content, Content::Linear { src: 0x1000, len });
    // Depth clamps at 1 below its last halving; the volume is one chain.
    volume.depth_or_array = 2;
    volume.mips = 3;
    let shape = shape(&volume).unwrap();
    assert_eq!(linear_size(&shape, 4, 1), Some(64 * 32 * 2 * 4 + 32 * 16 * 4 + 16 * 8 * 4));
    // The engine's default volumes: 1x1x1 RGBA8, one texel.
    let mut texel = rec();
    texel.kind = 3;
    (texel.width, texel.height, texel.mips) = (1, 1, 1);
    assert_eq!(decode(&texel, Some(&src())).unwrap().content, Content::Linear { src: 0x1000, len: 4 });
}

/// The UI texture class's compressed images (class 1, arm F, no request):
/// CPU-written block rows. The arm-B upload source stays refused.
#[test]
fn class_one_placed_block_texture_is_cpu_written() {
    for format in [71, 74, 77, 98] {
        let mut ui = rec();
        (ui.bind, ui.format, ui.width, ui.height, ui.mips) = (0x108, format, 256, 130, 1);
        ui.flags |= 1 << 3;
        let d = decode(&ui, None).expect("a CPU-written block texture");
        assert_eq!(d.plan.purpose, Purpose::Upload { persistent_map: false }, "{format}");
        assert_eq!((d.plan.shape.height, d.content), (132, Content::None));
        ui.bind = 0x100;
        assert_eq!(name(decode(&ui, None)), "texture-cpu-write-unported", "arm B, {format}");
    }
}

/// The UI texture class's 4K A8 target (class 1, arm F, no content): a DEFAULT
/// render target, never CPU-written.
#[test]
fn class_one_placed_target_is_gpu_only() {
    let mut ui = rec();
    ui.flags |= 1 << 3;
    ui.bind = 0x128;
    ui.mips = 1;
    let d = decode(&ui, None).unwrap();
    assert_eq!(d.plan.purpose, Purpose::GpuOnly);
    assert!(d.plan.flags.render_target);
    assert_eq!(d.content, Content::None);
    // The same class-1 texture without a target bit stays CPU-written.
    ui.bind = 0x108;
    assert_eq!(decode(&ui, None).unwrap().plan.purpose, Purpose::Upload { persistent_map: false });
}

/// A declared view format (`+0x4B`) the family cast rule admits makes the
/// plan castable; any other pair is refused by name; none leaves it plain.
#[test]
fn declared_view_format_is_a_castable_pair_or_a_refusal() {
    let mut r = Record { format: 42, bind: 0x88, mips: 1, ..rec() };
    assert_eq!(decode(&r, None).unwrap().plan.cast, 0);
    r.view_format = 67;
    let d = decode(&r, None).unwrap();
    assert_eq!(d.plan.cast, 67, "R9G9B9E5_SHAREDEXP");
    assert_eq!(d.plan.format, 42);
    // The generated family rule: another member of the family, or the same
    // element size, casts; a block, depth or other-size pair is refused.
    r.format = 28;
    assert_eq!(decode(&r, None).unwrap().plan.cast, 67, "RGBA8 -> RGB9E5, both 4 bytes");
    r.view_format = 29;
    assert_eq!(decode(&r, None).unwrap().plan.cast, 29, "UNORM -> UNORM_SRGB");
    r.view_format = 28;
    assert_eq!(decode(&r, None).unwrap().plan.cast, 0, "its own format");
    r.view_format = 10;
    assert_eq!(name(decode(&r, None)), "texture-view-cast-incompatible");
    r.view_format = 40;
    assert_eq!(name(decode(&r, None)), "texture-view-cast-incompatible");
    r.view_format = 103;
    assert_eq!(name(decode(&r, None)), "texture-unknown-format");
}

#[test]
fn the_record_reads_the_view_format_at_0x4b() {
    let mut b = vec![0u8; RECORD_READ_LEN];
    b[off::VIEW_FORMAT] = 67;
    assert_eq!(off::VIEW_FORMAT, 0x4B);
    assert_eq!(Record::parse(&b).unwrap().view_format, 67);
}

/// The tiled-lighting class buffer: D32S8 with DS + UAV (+SRV, +0x100) is a DS
/// + SRV texture with a depth companion; the display-size D16S8 target of an
/// engine function (bind 200 = 0xC8) is a DS + SRV D32S8 host texture with
/// depth and stencil companions; other DS + UAV shapes (incl. D16 55) are
/// refused.
#[test]
fn a_depth_target_with_unordered_access_gets_a_companion_or_a_refusal() {
    let r = Record { format: 20, bind: 0x1c8, mips: 1, width: 2560, height: 1440, ..rec() };
    let plan = decode(&r, None).unwrap().plan;
    let flags = plan.flags;
    assert!(flags.depth_stencil && flags.uav_companion == UavCompanion::Depth);
    assert!(!flags.unordered_access, "D3D12 has no DS + UAV resource");
    assert!(!flags.deny_shader_resource);
    assert_eq!(plan.format, 19);
    let d16s8 = Record { format: 118, bind: 0xc8, ..r };
    let plan = decode(&d16s8, None).unwrap().plan;
    assert_eq!(plan.flags.uav_companion, UavCompanion::DepthStencil);
    assert!(plan.flags.depth_stencil && !plan.flags.unordered_access && !plan.flags.deny_shader_resource);
    assert_eq!(plan.format, 19, "host D32S8, typeless for its SRVs");
    // D32 with no stencil, at output size (bind 0x1C8): R32_TYPELESS host.
    let d32 = Record { format: 40, ..r };
    let plan = decode(&d32, None).unwrap().plan;
    assert_eq!((plan.flags.uav_companion, plan.format), (UavCompanion::Depth32, 39));
    assert!(plan.flags.depth_stencil && !plan.flags.unordered_access && !plan.flags.deny_shader_resource);
    // The light-depth slot D16 array (6 slices, bind 0xC8): R16_TYPELESS host
    // with one R16_UNORM companion over the array.
    let d16 = Record { format: 55, bind: 0xc8, width: 768, height: 768, depth_or_array: 6, ..r };
    let plan = decode(&d16, None).unwrap().plan;
    assert_eq!(plan.flags.uav_companion, UavCompanion::Depth16);
    assert_eq!((plan.format, plan.shape.depth_or_array), (53, 6));
    assert!(plan.flags.depth_stencil && !plan.flags.unordered_access);
    // The live record carries the engine's backing (shared by the slot's
    // 6/1/3-slice textures) as the request backing word: a depth target with one
    // stays refused by name until the backing-vs-content and aliasing decision is
    // made.
    let backing = Request { src: 0, window: 0x2_7078_dc0000, window_len: 0x70_0000, alias: 0, ..Default::default() };
    assert_eq!(name(decode(&d16, Some(&backing))), "texture-target-with-content");
    // Stated by the caller seam (`backing.rs`): backing only, the texture gets
    // its own GPU memory and no content; the same plan as without a request.
    use super::record::WindowRole;
    let stated = Request { window_role: WindowRole::Backing, ..backing };
    let d = decode(&d16, Some(&stated)).expect("backing only");
    assert_eq!(d.content, Content::None);
    assert_eq!(d.plan, decode(&d16, None).unwrap().plan);
    for slices in [1, 3] {
        let alias = Record { depth_or_array: slices, ..d16 };
        assert_eq!(decode(&alias, Some(&stated)).unwrap().content, Content::None, "{slices}");
    }
    // The slots of an engine function are only copied into: no companion.
    let copied = Request { window_role: WindowRole::CopiedBacking, ..backing };
    let d = decode(&d16, Some(&copied)).expect("backing only");
    assert_eq!((d.content, d.plan.flags.uav_companion), (Content::None, UavCompanion::Depth16Copied));
    assert_eq!((d.plan.format, d.plan.flags.depth_stencil, d.plan.flags.unordered_access), (53, true, false));
    // Under the statement every other shape is refused by name: a source, no
    // window, a sampled-only texture.
    assert_eq!(name(decode(&d16, Some(&Request { src: 0x1000, ..stated }))), "texture-backing-shape");
    assert_eq!(name(decode(&d16, Some(&Request { window: 0, ..stated }))), "texture-backing-shape");
    assert_eq!(name(decode(&rec(), Some(&stated))), "texture-backing-shape");
    for other in [
        Record { mips: 2, ..r },
        Record { mips: 2, ..d32 },
        Record { depth_or_array: 6, ..d32 },
        Record { bind: 0x1c8 & !0x08, ..d32 },
        Record { format: 45, ..r },
        Record { bind: 0x1c8 & !0x08, ..r },
        Record { bind: 0xc8 & !0x08, ..d16s8 },
        Record { mips: 2, ..d16s8 },
        Record { depth_or_array: 6, ..d16s8 },
        Record { depth_or_array: 6, ..r },
    ] {
        assert_eq!(name(decode(&other, None)), "texture-depth-uav-unported");
    }
}

/// The engine's initial layout: the low bits win over UAV, UAV over SRV, SRV
/// over RT and DS. Live: an RT + SRV and a DS + SRV target's first barrier
/// names `SHADER_RESOURCE` as its before.
#[test]
fn the_initial_layout_is_the_engine_state_code_order() {
    use super::decode::initial_layout;
    use enginehook_contract::plan::InitialLayout::*;
    assert_eq!(initial_layout(0x00), Common);
    assert_eq!(initial_layout(0x08), ShaderResource);
    assert_eq!(initial_layout(0x28), ShaderResource, "RT + SRV");
    assert_eq!(initial_layout(0x48), ShaderResource, "DS + SRV");
    assert_eq!(initial_layout(0x20), RenderTarget);
    assert_eq!(initial_layout(0x40), DepthStencilWrite);
    assert_eq!(initial_layout(0xC8), UnorderedAccess, "DS + SRV + UAV");
    assert_eq!(initial_layout(0xA8), UnorderedAccess);
    assert_eq!(initial_layout(0x18), Common, "bit 0x10 before SRV");
    assert_eq!(initial_layout(0x8C), Common, "bit 4 first");
    assert_eq!(initial_layout(0x108), ShaderResource, "the high byte is not read");
    assert_eq!(decode(&rec(), None).map(|d| d.plan.layout), Ok(ShaderResource));
}

#[test]
fn a_placed_class_3_target_is_gpu_memory_and_other_class_3_shapes_are_refused() {
    use super::decode::{Arm, purpose};
    assert_eq!(purpose(3, Arm::Placed, true), Ok(Purpose::GpuOnly));
    assert_eq!(purpose(3, Arm::Placed, false), Err(super::ALLOC_CLASS_UNKNOWN));
    assert_eq!(purpose(3, Arm::CpuAccess, true), Err(super::ALLOC_CLASS_UNKNOWN));
}

/// The light grid's cell volume: R32_UINT 32x32x36, kind 3, bind 0x188, class
/// 1, no request. Without the caller's statement it is a GPU-only UAV target;
/// under it, CPU-written.
fn light_grid() -> Record {
    Record {
        bind: 0x188,
        flags: (TAG_TEXTURE << 7) | (1 << 3),
        width: 32,
        height: 32,
        depth_or_array: 36,
        kind: 3,
        format: 42,
        mips: 1,
        ..rec()
    }
}

#[test]
fn the_cpu_written_statement_makes_the_light_grid_an_upload_volume() {
    use super::decode::decode_stated;
    let g = light_grid();
    assert_eq!(decode(&g, None).unwrap().plan.purpose, Purpose::GpuOnly, "no statement: the target rule");
    let d = decode_stated(&g, None, true).unwrap();
    assert_eq!(d.plan.purpose, Purpose::Upload { persistent_map: false });
    assert_eq!(d.plan.shape.dimension, Dimension::Texture3D);
    assert_eq!(d.plan.shape.depth_or_array, 36);
    assert!(d.plan.flags.unordered_access);
    assert_eq!(d.content, Content::None);
    // The engine's create state (UAV bind: state 5) and its consumer's
    // layout (state 259: SHADER_RESOURCE) between fills.
    assert_eq!(d.plan.layout, enginehook_contract::plan::InitialLayout::UnorderedAccess);
}

#[test]
fn the_cpu_written_statement_refuses_other_shapes_by_name() {
    use super::decode::decode_stated;
    let mut rt = light_grid();
    rt.bind |= 0x20;
    assert_eq!(name(decode_stated(&rt, None, true)), "texture-cpu-written-shape", "render target");
    let mut class0 = light_grid();
    class0.flags &= !(3 << 3);
    assert_eq!(name(decode_stated(&class0, None, true)), "texture-cpu-written-shape", "class 0");
    assert_eq!(name(decode_stated(&light_grid(), Some(&src()), true)), "texture-cpu-written-shape", "content");
    let mut block = light_grid();
    block.format = 71;
    assert_eq!(name(decode_stated(&block, None, true)), "texture-cpu-written-shape", "block format");
    let mut display = light_grid();
    display.flags_c = 0x08;
    assert_eq!(name(decode_stated(&display, None, true)), "texture-cpu-written-shape", "display arm");
}

/// The record of the live stop (create under the CPU-written row, 7.0 s):
/// flags 0x989 (tag 19, class 1, bits 0-1 = 1), bind 0x188, R32_UINT
/// 32x32x36 kind 3, selector 0, no request, arm F (Placed).
#[test]
fn the_live_light_grid_record_decodes_cpu_written_on_the_placed_arm() {
    use super::decode::decode_stated;
    let g = Record { flags: 0x989, selector: 0, ..light_grid() };
    assert_eq!(decide_arm(&g, None), Arm::Placed);
    let d = decode_stated(&g, None, true).unwrap();
    assert_eq!(d.plan.purpose, Purpose::Upload { persistent_map: false });
    assert!(d.plan.flags.unordered_access && !d.plan.flags.render_target);
    assert_eq!((d.plan.shape.dimension, d.plan.shape.depth_or_array, d.plan.shape.mips), (Dimension::Texture3D, 36, 1));
}

#[test]
fn the_hash_table_staging_keeps_its_rows_and_its_destination_is_gpu_only() {
    // +8 = create_common(.., bind 0x100, class 1) is locked for write and
    // written one row per new key (a partial writer: earlier rows must
    // stay), then copied by the engine into +0 = create_common(..,
    // bind 0x108, class 0). The staging must
    // decode to the persistent linear source (no rotating staging slot).
    for format in [28u8, 29, 41] {
        let mut staging = rec();
        staging.width = 64;
        staging.height = 320;
        staging.mips = 1;
        staging.format = format;
        staging.bind = 0x100;
        staging.flags |= 1 << 3;
        let d = decode(&staging, None).unwrap();
        assert_eq!(d.plan.purpose, Purpose::Upload { persistent_map: false });
        assert!(d.plan.flags.copy_source, "fmt {format}");
        let mut dest = staging;
        dest.bind = 0x108;
        dest.flags &= !(3 << 3);
        assert_eq!(decode(&dest, None).unwrap().plan.purpose, Purpose::GpuOnly, "fmt {format}");
    }
}
