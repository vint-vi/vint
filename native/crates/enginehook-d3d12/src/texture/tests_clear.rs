//! Optimized clear values at the placed create and the target census
//! (`texture::clear`).

use std::sync::Arc;

use enginehook_contract::plan::{ClearValue, Decode, Dimension, InitialLayout, Purpose, TextureFlags, TexturePlan, TextureShape};

use super::clear::{census, clear_value, color_matches, depth_matches};
use super::tests_layout::{debug_device, messages};
use super::*;

fn target(format: u32, flags: TextureFlags, layout: InitialLayout, clear: Option<ClearValue>) -> TexturePlan {
    TexturePlan {
        shape: TextureShape { dimension: Dimension::Texture2D, width: 256, height: 128, depth_or_array: 1, mips: 1, samples: 1 },
        format,
        flags,
        purpose: Purpose::GpuOnly,
        decode: Decode::None,
        cast: 0,
        layout,
        clear,
    }
}

const RT: TextureFlags = TextureFlags { render_target: true, ..NONE };
const DS: TextureFlags = TextureFlags { depth_stencil: true, ..NONE };
const NONE: TextureFlags = TextureFlags {
    render_target: false,
    depth_stencil: false,
    unordered_access: false,
    deny_shader_resource: false,
    display: false,
    uav_companion: enginehook_contract::plan::UavCompanion::None,
    copy_source: false,
    latest_readback: false,
    stand_in: false,
};

fn colour() -> ClearValue {
    ClearValue::Color { format: 10, rgba: [0, 0, 0, 1.0f32.to_bits()] }
}

fn depth() -> ClearValue {
    ClearValue::DepthStencil { format: 20, depth: 0.0f32.to_bits(), stencil: 0 }
}

#[test]
fn a_clear_value_goes_only_to_a_resource_of_its_target_kind() {
    let rt = target(10, RT, InitialLayout::RenderTarget, Some(colour()));
    let desc = texture_desc(&rt).unwrap();
    let value = clear_value(&rt, &desc).expect("a render target takes its colour");
    assert_eq!(value.Format.0, 10);
    // SAFETY: the colour arm was written.
    assert_eq!(unsafe { value.Anonymous.Color }, [0.0, 0.0, 0.0, 1.0]);
    // A depth value on a colour target, or no value: nothing.
    assert!(clear_value(&target(10, RT, InitialLayout::RenderTarget, Some(depth())), &desc).is_none());
    assert!(clear_value(&target(10, RT, InitialLayout::RenderTarget, None), &desc).is_none());
    let ds = target(19, DS, InitialLayout::DepthStencilWrite, Some(depth()));
    let value = clear_value(&ds, &texture_desc(&ds).unwrap()).expect("a depth target takes its depth");
    assert_eq!(value.Format.0, 20, "the typed depth format on the typeless resource");
}

#[test]
fn a_title_clear_matches_bit_exactly_on_the_planes_it_clears() {
    assert!(color_matches(&colour(), &[0.0, 0.0, 0.0, 1.0]));
    assert!(!color_matches(&colour(), &[0.0, 0.0, 0.0, 0.5]));
    assert!(!color_matches(&depth(), &[0.0; 4]));
    assert!(depth_matches(&depth(), 1, 0.0, 9), "stencil not cleared");
    assert!(!depth_matches(&depth(), 3, 0.0, 9));
    assert!(!depth_matches(&depth(), 1, 1.0, 0));
    assert!(!depth_matches(&colour(), 1, 0.0, 0));
}

#[test]
fn the_census_names_targets_only() {
    assert!(census(&target(28, NONE, InitialLayout::Common, None), false).is_none());
    let row = census(&target(19, TextureFlags { uav_companion: enginehook_contract::plan::UavCompanion::Depth, ..DS }, InitialLayout::DepthStencilWrite, None), false).unwrap();
    assert!(row.typeless && row.uav && row.depth_stencil && !row.clear);
    let row = census(&target(10, TextureFlags { unordered_access: true, ..RT }, InitialLayout::RenderTarget, Some(colour())), true).unwrap();
    assert!(!row.typeless && row.uav && row.render_target && row.clear);
}

/// A colour target and a typeless D32S8 depth target with their optimized
/// values place clean on the debug layer, and a matching clear warns nothing.
#[test]
#[ignore = "enables the process-wide debug layer: run alone"]
fn targets_with_clear_values_place_clean_on_the_debug_layer() {
    use crate::device::DeviceInfo;
    use crate::resource::alloc::AllocatorConfig;
    let (device, info) = debug_device();
    let facts = DeviceInfo::from_device(&device).unwrap();
    let allocator = Arc::new(Allocator::new(device.clone(), &facts, AllocatorConfig { block_bytes: 16 << 20 }).unwrap());
    let rt = create_texture(&allocator, &target(10, RT, InitialLayout::RenderTarget, Some(colour()))).unwrap();
    let ds = create_texture(&allocator, &target(19, DS, InitialLayout::DepthStencilWrite, Some(depth()))).unwrap();
    assert_eq!(messages(&info), Vec::<String>::new(), "create");
    drop((rt, ds));
}
