//! The walk's stream creates: depth-bounds graphics entries and mesh entries.
//!
//! Each rebuilds the stream the title's create built ([`crate::pipeline::make::bounds`],
//! [`crate::pipeline::make::mesh_stream`]) and has the driver make it through
//! `ID3D12Device2::CreatePipelineState`.

use windows::Win32::Graphics::Direct3D12::{
    D3D12_GRAPHICS_PIPELINE_STATE_DESC, D3D12_PIPELINE_STATE_STREAM_DESC, ID3D12Device2,
};
use windows::core::Interface;

use super::super::compiling::{Shape, Stages};
use crate::pipeline::make::driver_key::{self, DriverKey};
use crate::pipeline::{ShaderStage, make::{bounds, mesh_stream}};
use super::list::{Graphics, Mesh};
use super::{Made, Outcome, Walker, graphics_shape, stage};

/// Makes the stream `desc`, whose content is `key`.
/// `shape` names it in the compile progress and the slow-compile log.
fn compile(walker: &Walker<'_>, key: &DriverKey, desc: &D3D12_PIPELINE_STATE_STREAM_DESC, shape: Shape<'_>) -> Made {
    let Ok(device2) = walker.device.cast::<ID3D12Device2>() else { return Outcome::Skipped(super::SKIP_NO_DEVICE2).into() };
    walker.make(
        key,
        shape,
        // SAFETY: the stream and everything it points at outlive the call.
        || unsafe { device2.CreatePipelineState(desc) },
    )
}

/// A graphics entry recorded from a depth-bounds create: `desc` is the
/// rebuilt plain description.
pub(super) fn bounded(walker: &Walker<'_>, desc: &D3D12_GRAPHICS_PIPELINE_STATE_DESC, g: &Graphics) -> Made {
    let key = driver_key::graphics_bounded(desc, 1);
    let mut stream = bounds::stream(desc);
    let stream_desc = D3D12_PIPELINE_STATE_STREAM_DESC {
        SizeInBytes: bounds::STREAM_BYTES,
        pPipelineStateSubobjectStream: std::ptr::from_mut(&mut stream).cast(),
    };
    let shape = Shape { kind: "bounds", ..graphics_shape(desc, g) };
    compile(walker, &key, &stream_desc, shape)
}

/// A mesh entry: its final stages from the stage store, on its root.
pub(super) fn mesh(walker: &Walker<'_>, m: &Mesh) -> Made {
    let Some(root) = walker.roots.get(&m.root) else { return Outcome::Skipped(super::SKIP_NO_ROOT).into() };
    let Some(ms) = stage(walker.shaders, &m.ms, ShaderStage::Mesh) else { return Outcome::Skipped(super::SKIP_STAGE_MISSING).into() };
    let ps = match &m.ps {
        Some(key) => match stage(walker.shaders, key, ShaderStage::Pixel) {
            Some(ps) => Some(ps),
            None => return Outcome::Skipped(super::SKIP_STAGE_MISSING).into(),
        },
        // A depth-only pass's masked variant: the host depth pixel a mesh
        // pair reads the position by semantic with (row 0).
        None if super::derive::depth_pixel(m) => match crate::pipeline::variant::masked::depth_pixel(0) {
            Ok(pixel) => Some(pixel),
            Err(_) => return Outcome::Skipped(super::SKIP_DEPTH_PIXEL).into(),
        },
        None => None,
    };
    let key = mesh_stream::key(root.raw(), &ms, ps.as_deref(), &m.state);
    let mut stream = mesh_stream::stream(root.raw(), &ms, ps.as_deref(), &m.state);
    let desc = mesh_stream::desc(&mut stream);
    let shape = Shape { kind: "mesh", bytes: [ms.len(), ps.as_deref().map_or(0, <[u8]>::len), 0], stages: Stages::Keys([Some(&m.ms), m.ps.as_ref(), None]), form: m.source.map(|s| s.pixel_form().into()) };
    compile(walker, &key, &desc, shape)
}
