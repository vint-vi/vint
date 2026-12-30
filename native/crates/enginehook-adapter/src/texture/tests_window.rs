//! The window decode: the console mode is decided once from the engine's
//! builder inputs (selector, gate per arm, kind, bind, `+0x44`) and carried
//! as `Decode::Detile`; every unproven shape is refused by name. No device.

use enginehook_contract::plan::Decode;
use enginehook_contract::refusal::Refusal;
use enginehook_contract::texture::Swizzle;

use super::decode::{Content, Decoded, decode};
use super::record::{Record, Request, TAG_TEXTURE};

/// A resource-file texture: 2D BC7 (98), 256x128, 9 mips, SRV, class 0.
fn rec() -> Record {
    Record {
        bind: 0x08,
        flags: TAG_TEXTURE << 7,
        width: 256,
        height: 128,
        depth_or_array: 1,
        kind: 1,
        format: 98,
        selector: 0xFF,
        msaa: 0,
        mips: 9,
        flags_c: 0,
        flags_d: 0,
        view_format: 0,
        state_slot: 0,
    }
}

fn window(len: u64) -> Request {
    Request { src: 0, window: 0x7000_0000, window_len: len, alias: 0, ..Default::default() }
}

fn ok(r: &Record, q: &Request) -> Decoded {
    decode(r, Some(q)).expect("decoded")
}

fn name(r: Result<Decoded, Refusal>) -> &'static str {
    r.expect_err("a refusal").name()
}

fn swizzle(d: &Decoded) -> Swizzle {
    match d.plan.decode {
        Decode::Detile { swizzle } => swizzle,
        other => panic!("not a detile decode: {other:?}"),
    }
}

#[test]
fn arms_d_and_f_resolve_to_4kb_standard_for_any_selector() {
    // Gate clear (arm D/F): the builder leaves layout 0, the driver's choice.
    for selector in [0xFF, 5, 9, 10] {
        let d = ok(&Record { selector, ..rec() }, &window(1 << 20));
        assert_eq!(swizzle(&d), Swizzle::SW_4KB_S, "selector {selector:#x}");
        let Content::Window { src, len } = d.content else { panic!("window content") };
        assert_eq!(src, 0x7000_0000);
        assert!(len > 256 * 128 && len <= 1 << 20, "the console image size: {len}");
    }
}

#[test]
fn selector_0_is_linear_and_arm_c_is_64kb_display() {
    let linear = ok(&Record { selector: 0, ..rec() }, &window(1 << 20));
    assert_eq!(swizzle(&linear), Swizzle::LINEAR);
    // Arm C: compact `+0x44` bit 4, gate set -> layout 0x10A.
    let placed = ok(&Record { flags_c: 0x10, ..rec() }, &window(1 << 20));
    assert_eq!(swizzle(&placed), Swizzle::SW_64KB_D);
    // Cube and volume content decode too (whole-resource detile).
    let cube = ok(&Record { kind: 2, depth_or_array: 6, ..rec() }, &window(4 << 20));
    assert_eq!((swizzle(&cube), cube.plan.shape.depth_or_array), (Swizzle::SW_4KB_S, 6));
    let volume = ok(&Record { kind: 3, depth_or_array: 8, format: 28, width: 32, height: 16, mips: 3, ..rec() }, &window(1 << 20));
    assert_eq!(swizzle(&volume), Swizzle::SW_4KB_S);
}

#[test]
fn the_window_must_hold_the_whole_console_image() {
    let d = ok(&rec(), &window(1 << 20));
    let Content::Window { len, .. } = d.content else { panic!() };
    assert_eq!(ok(&rec(), &window(len)).content, Content::Window { src: 0x7000_0000, len });
    assert_eq!(name(decode(&rec(), Some(&window(len - 1)))), "texture-detile-source-size");
}

#[test]
fn unproven_window_shapes_are_refused_by_name() {
    // An explicit selector with the gate set: `0x100 | 0x1B` = SW_64KB_R_X.
    // Arm C itself always writes 0x10A, so the gate-set explicit-selector
    // branch is checked through the rule directly.
    use super::decode::{Arm, window_swizzle};
    let shape = ok(&rec(), &window(1 << 20)).plan.shape;
    let xor = Record { selector: 0x1B, ..rec() };
    assert_eq!(window_swizzle(&xor, Arm::PlacedAtWindow, &shape, 4, 16).unwrap_err().name(), "texture-detile-xor-content");
    // A word outside the mode range (selector 0x40 -> 0x140: no mode).
    let unknown = Record { selector: 0x40, ..rec() };
    assert_eq!(window_swizzle(&unknown, Arm::PlacedAtWindow, &shape, 4, 16).unwrap_err().name(), "texture-swizzle-unknown");
    // 3D on arm C: `SW_64KB_D` has no 3D layout.
    let volume = Record { kind: 3, depth_or_array: 8, format: 28, width: 32, height: 16, mips: 3, flags_c: 0x10, ..rec() };
    assert_eq!(name(decode(&volume, Some(&window(1 << 20)))), "texture-detile-unaddressable");
    // Two-plane depth, MSAA, targets and CPU-written textures with a window.
    assert_eq!(name(decode(&Record { format: 20, ..rec() }, Some(&window(1 << 20)))), "texture-depth-stencil-content");
    assert_eq!(name(decode(&Record { msaa: 2, mips: 1, format: 28, ..rec() }, Some(&window(1 << 20)))), "texture-source-msaa");
    assert_eq!(name(decode(&Record { bind: 0x88, ..rec() }, Some(&window(1 << 20)))), "texture-target-with-content");
    assert_eq!(name(decode(&Record { flags: rec().flags | 1 << 3, format: 28, ..rec() }, Some(&window(1 << 20)))), "texture-cpu-write-engine-memory-unported");
}

/// The live shape of the engine's slot render target (512x512 format 28, bind
/// 0x28, flags 0x981, request `{src 0, +0x10 pool slot}`): without the
/// caller's statement the pool slot is refused as content; under the
/// backing-call row it is a GPU-only target without content.
#[test]
fn pool_slot_target_is_backing_only_under_the_caller_statement() {
    use enginehook_contract::plan::Purpose;
    use super::record::WindowRole;
    let target = Record {
        bind: 0x28,
        flags: 0x981,
        width: 512,
        height: 512,
        format: 28,
        mips: 1,
        ..rec()
    };
    let slot = window(0x10_0000);
    assert_eq!(name(decode(&target, Some(&slot))), "texture-target-with-content");
    let stated = Request { window_role: WindowRole::Backing, ..slot };
    let d = ok(&target, &stated);
    assert_eq!(d.content, Content::None);
    assert_eq!(d.plan.decode, Decode::None);
    assert_eq!(d.plan.purpose, Purpose::GpuOnly);
    assert!(d.plan.flags.render_target);
}

/// The live shape of the engine's target (512x1024 format 29, bind 0x28, flags
/// 0x981, 1 mip): refused as content without the caller's statement; a
/// GPU-only target without content under its backing-call row. A linear source
/// under the statement stays `texture-backing-shape`.
#[test]
fn default_target_is_backing_only_under_the_caller_statement() {
    use enginehook_contract::plan::Purpose;
    use super::record::WindowRole;
    let target = Record { bind: 0x28, flags: 0x981, width: 512, height: 1024, format: 29, mips: 1, ..rec() };
    let block = window(0x20_0000);
    assert_eq!(name(decode(&target, Some(&block))), "texture-target-with-content");
    let stated = Request { window_role: WindowRole::Backing, ..block };
    let d = ok(&target, &stated);
    assert_eq!(d.content, Content::None);
    assert_eq!(d.plan.decode, Decode::None);
    assert_eq!(d.plan.purpose, Purpose::GpuOnly);
    assert!(d.plan.flags.render_target);
    let with_source = Request { src: 0x1000, ..stated };
    assert_eq!(name(decode(&target, Some(&with_source))), "texture-backing-shape");
}

/// The shape of the engine's composited clothing texture (block compressed,
/// mips, bind 0x108): under the caller's statement a GPU-only texture without
/// content, although it is no target; the same statement on a target, and the
/// target statement on this texture, stay refused.
#[test]
fn a_texture_the_gpu_copies_into_has_no_content_under_its_statement() {
    use enginehook_contract::plan::Purpose;
    use super::record::WindowRole;
    let texture = Record { bind: 0x108, flags: 0x981, width: 512, height: 512, format: 71, mips: 8, ..rec() };
    let block = window(0x4_0000);
    let stated = Request { window_role: WindowRole::GpuCopied, ..block };
    let d = ok(&texture, &stated);
    assert_eq!((d.content, d.plan.decode, d.plan.purpose), (Content::None, Decode::None, Purpose::GpuOnly));
    assert!(!d.plan.flags.render_target && !d.plan.flags.unordered_access);
    let target = Record { bind: 0x28, mips: 1, format: 28, ..texture };
    assert_eq!(name(decode(&target, Some(&stated))), "texture-backing-shape");
    let as_target = Request { window_role: WindowRole::Backing, ..block };
    assert_eq!(name(decode(&texture, Some(&as_target))), "texture-backing-shape");
    let with_source = Request { src: 0x1000, ..stated };
    assert_eq!(name(decode(&texture, Some(&with_source))), "texture-backing-shape");
}
