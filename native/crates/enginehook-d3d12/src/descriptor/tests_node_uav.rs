//! Slot `0x238` node UAVs: the engine's three shapes (raw, structured,
//! typed), the element arithmetic and every named refusal. Device-free.

use windows::Win32::Graphics::Direct3D12::{
    D3D12_BUFFER_UAV, D3D12_BUFFER_UAV_FLAGS, D3D12_UAV_DIMENSION_BUFFER, D3D12_UAV_DIMENSION_TEXTURE2D,
    D3D12_UNORDERED_ACCESS_VIEW_DESC, D3D12_UNORDERED_ACCESS_VIEW_DESC_0,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;

use super::node_uav::NodeUavDesc;
use super::node_view::{self as node_uav, NODE_OFFSET, NODE_RANGE, NODE_SHAPE};
use super::shape::{BUFFER_FORMAT, VIEW_FLAGS, VIEW_RAW, VIEW_STRUCTURED_FORMAT};
use super::view;

fn uav(format: i32, first: u64, count: u32, stride: u32, counter: u64, flags: i32) -> D3D12_UNORDERED_ACCESS_VIEW_DESC {
    D3D12_UNORDERED_ACCESS_VIEW_DESC {
        Format: DXGI_FORMAT(format),
        ViewDimension: D3D12_UAV_DIMENSION_BUFFER,
        Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
            Buffer: D3D12_BUFFER_UAV {
                FirstElement: first,
                NumElements: count,
                StructureByteStride: stride,
                CounterOffsetInBytes: counter,
                Flags: D3D12_BUFFER_UAV_FLAGS(flags),
            },
        },
    }
}

fn first_element(view: &D3D12_UNORDERED_ACCESS_VIEW_DESC) -> u64 {
    // SAFETY: every view built here is a buffer view.
    unsafe { view.Anonymous.Buffer.FirstElement }
}

#[test]
fn the_engine_desc_is_the_d3d12_uav_then_the_node_address() {
    // `mov [r10+28h], r8` after the 40-byte UAV desc at r10.
    assert_eq!(std::mem::size_of::<D3D12_UNORDERED_ACCESS_VIEW_DESC>(), 0x28);
    assert_eq!(std::mem::offset_of!(NodeUavDesc, node), 0x28);
}

#[test]
fn the_three_engine_shapes_move_their_first_element_by_the_offset() {
    // Raw: stride 0, R32_TYPELESS, flags RAW.
    let raw = uav(39, 0, 32, 0, 0, 1);
    assert_eq!(node_uav::view_bytes(&raw), Ok(128));
    let (native, bytes, _) = node_uav::native_desc(&raw, 0x100).unwrap();
    assert_eq!((first_element(&native), bytes), (0x40, 0));
    // Structured: format 0, stride 32 or 16: the desc is kept and the whole
    // offset goes to the raw placement.
    let structured = uav(0, 0, 4, 32, 0, 0);
    assert_eq!(node_uav::view_bytes(&structured), Ok(128));
    let (native, bytes, _) = node_uav::native_desc(&structured, 0x30).unwrap();
    assert_eq!((first_element(&native), bytes), (0, 0x30));
    // Typed: R32_UINT (42) with stride 0.
    let typed = uav(42, 0, 8, 0, 0, 0);
    assert_eq!(node_uav::view_bytes(&typed), Ok(32));
    let (native, bytes, _) = node_uav::native_desc(&typed, 0x20).unwrap();
    assert_eq!((first_element(&native), bytes), (8, 0));
    assert_eq!(native.Format.0, 42);
    assert_eq!(node_uav::native_desc(&typed, 0x22).err(), Some(NODE_OFFSET));
    assert_eq!(node_uav::native_desc(&raw, 0x102).err(), Some(NODE_OFFSET));
    // A typed UAV at a whole element lies on the arena buffer (index 0);
    // R32G32B32 has no typed UAV format, so no lead buffer is ever needed.
    assert_eq!(node_uav::native_desc(&uav(6, 0, 1, 0, 0, 0), 0x24).err(), Some(view::VIEW_FORMAT));
    let r32 = uav(41, 0, 3, 0, 0, 0);
    assert_eq!(node_uav::native_desc(&r32, 0x24).map(|(_, b, i)| (b, i)), Ok((0, 0)));
}

#[test]
fn the_live_stride_20_node_is_a_raw_view_at_its_byte() {
    // Stride 20, two records, a node at `8 mod 20` from the arena base (0x1c
    // here).
    let live = uav(0, 0, 2, 20, 0, 0);
    let (mut native, bytes, _) = node_uav::native_desc(&live, 0x1c).unwrap();
    assert_eq!(bytes, 0x1c);
    let word = super::view_word::uav_word_at(&mut native, false, bytes).unwrap();
    // Bytes 0x1c..0x44 -> raw elements 7..17, start aligned to element 4,
    // 12 bytes of prefix in the word, which keeps stride 20.
    assert_eq!(word, 20 | (12 << enginehook_decompiler::engine::layout::START_SHIFT));
    // SAFETY: a buffer view.
    let b = unsafe { native.Anonymous.Buffer };
    assert_eq!((b.FirstElement, b.NumElements, b.StructureByteStride, b.Flags.0), (4, 13, 0, 1));
    assert_eq!(native.Format.0, 39);
}

#[test]
fn node_uav_shapes_outside_the_buffer_forms_are_named() {
    // RAW on a typed format, RAW with a stride, a structured view with a
    // format, flags beyond RAW, a texture view, a format with no element
    // size, a counter and an element count that overflows.
    assert_eq!(node_uav::view_bytes(&uav(42, 0, 4, 0, 0, 1)).err(), Some(VIEW_RAW));
    assert_eq!(node_uav::view_bytes(&uav(39, 0, 4, 4, 0, 1)).err(), Some(VIEW_RAW));
    assert_eq!(node_uav::view_bytes(&uav(2, 0, 4, 16, 0, 0)).err(), Some(VIEW_STRUCTURED_FORMAT));
    assert_eq!(node_uav::view_bytes(&uav(39, 0, 4, 0, 0, 3)).err(), Some(VIEW_FLAGS));
    let mut texture = uav(28, 0, 4, 0, 0, 0);
    texture.ViewDimension = D3D12_UAV_DIMENSION_TEXTURE2D;
    assert_eq!(node_uav::view_bytes(&texture).err(), Some(NODE_SHAPE));
    assert_eq!(node_uav::view_bytes(&uav(71, 0, 4, 0, 0, 0)).err(), Some(BUFFER_FORMAT));
    assert_eq!(node_uav::view_bytes(&uav(39, 0, 4, 0, 16, 1)).err(), Some(view::UAV_COUNTER));
    assert_eq!(node_uav::view_bytes(&uav(0, u64::MAX, 4, 32, 0, 0)).err(), Some(NODE_RANGE));
}

/// The node UAV the slot writes now (scalar arm, desc built once) is the
/// one the desc path wrote before (`native_desc`, then `uav_word_at` and
/// `uav_plan`): same desc, word, plan and refusals.
#[test]
fn a_node_uav_desc_from_scalars_is_the_desc_path_one() {
    use super::view_word::{self, BufferView};
    type Out = (D3D12_UNORDERED_ACCESS_VIEW_DESC, u32, BufferView);
    fn before(view: &D3D12_UNORDERED_ACCESS_VIEW_DESC, offset: u64, width: u64) -> Result<Out, &'static str> {
        let (mut desc, bytes, _) = node_uav::native_desc(view, offset)?;
        let word = view_word::uav_word_at(&mut desc, false, bytes)?;
        let plan = view_word::uav_plan(&mut desc, Some(width))?;
        Ok((desc, word, plan))
    }
    fn now(view: &D3D12_UNORDERED_ACCESS_VIEW_DESC, offset: u64, width: u64) -> Result<Out, &'static str> {
        let (arm, bytes, _) = node_uav::native_arm(view, offset)?;
        view::node_uav_desc(arm, bytes, width)
    }
    fn fields(out: Result<Out, &'static str>) -> Result<(i32, i32, u64, u32, u32, u64, i32, u32, BufferView), &'static str> {
        out.map(|(d, word, plan)| {
            // SAFETY: a buffer view.
            let b = unsafe { d.Anonymous.Buffer };
            (d.Format.0, d.ViewDimension.0, b.FirstElement, b.NumElements, b.StructureByteStride, b.CounterOffsetInBytes, b.Flags.0, word, plan)
        })
    }
    let width = 0x40_0000;
    let cases = [
        (uav(39, 0, 32, 0, 0, 1), 0x100),
        (uav(0, 0, 4, 32, 0, 0), 0x30),
        (uav(42, 0, 8, 0, 0, 0), 0x20),
        (uav(0, 0, 2, 20, 0, 0), 0x1c),
        (uav(42, 0, 8, 0, 0, 0), 0x22),
        (uav(6, 0, 1, 0, 0, 0), 0x24),
        (uav(41, 0, 3, 0, 0, 0), 0x24),
        (uav(39, 0, 4, 0, 16, 1), 0x100),
        (uav(39, 0, 0, 0, 0, 1), 0x100),
        (uav(39, 0, 32, 0, 0, 1), width),
    ];
    for (view, offset) in cases {
        assert_eq!(fields(now(&view, offset, width)), fields(before(&view, offset, width)), "offset {offset:#x}");
    }
}
