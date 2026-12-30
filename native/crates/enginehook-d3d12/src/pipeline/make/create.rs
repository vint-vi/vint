//! The host PSO creates of the title's thread and of the variants beside it.
//!
//! Each names its finished description by content ([`super::driver_key`]) and asks
//! the book for the object of it ([`super::book::PipelineBook::object`]): an
//! object the process holds, else the driver's. The driver answers a
//! description it compiled before from its own cache, in well under a
//! millisecond; only a new one compiles. Without a book for this device, or on
//! a root signature without a blob key, the create goes straight to the driver.
//!
//! What the create lists for the next preparation, and the records of the
//! variants it links ([`super::super::prepare::precreate::Listing`]), are known before the
//! driver is asked; the record is sent once the pipeline exists.

use std::time::Instant;

use windows::Win32::Graphics::Direct3D12::{
    D3D12_COMPUTE_PIPELINE_STATE_DESC, D3D12_GRAPHICS_PIPELINE_STATE_DESC, D3D12_PIPELINE_STATE_STREAM_DESC, ID3D12Device,
    ID3D12Device2, ID3D12PipelineState, ID3D12RootSignature,
};

use super::book::{self, Built, Links};
use super::super::prepare::compiling::{Compile, LONG, Shape, Stages};
use super::driver_key::{self, DriverKey};
use super::super::prepare::precreate::{Listing, StageKey};
use super::super::{GraphicsPipelinePlan, PixelForm};
use crate::error::{Result, Step, hr};

fn len(code: &windows::Win32::Graphics::Direct3D12::D3D12_SHADER_BYTECODE) -> usize {
    if code.pShaderBytecode.is_null() { 0 } else { code.BytecodeLength }
}

/// What a create says of itself in the lines about it, and what it does first
/// when the driver must be asked.
pub(in crate::pipeline) struct Asked<'p, C: FnOnce(&Links)> {
    pub(in crate::pipeline) stages: Stages<'p>,
    pub(in crate::pipeline) form: PixelForm,
    /// Runs before the driver is asked, with the records of the variants.
    pub(in crate::pipeline) ahead: C,
}

impl<'p, C: FnOnce(&Links)> Asked<'p, C> {
    pub(in crate::pipeline) fn of(plan: &'p GraphicsPipelinePlan<'p>, ahead: C) -> Self {
        Self { stages: Stages::Plan(plan.stages), form: plan.pixel, ahead }
    }
}

/// The object of the description `key` on `root`, the driver's (`call`) when
/// the process holds none; then `listing` is sent.
fn made(
    device: &ID3D12Device,
    root: Option<&ID3D12RootSignature>,
    key: DriverKey,
    shape: Shape<'_>,
    listing: Listing,
    ahead: impl FnOnce(&Links),
    call: impl FnOnce() -> windows::core::Result<ID3D12PipelineState>,
) -> Result<Built> {
    enginehook_contract::progress::note(enginehook_contract::progress::Signal::Pso);
    let mut compiled = false;
    let make = || {
        ahead(&listing.links);
        let begun = Instant::now();
        let pso = hr(Step::Pipeline, Compile::title(&key, shape).create(call))?;
        compiled = begun.elapsed() >= LONG;
        super::super::prepare::burst::boot().created();
        Ok(pso)
    };
    let keyed = root.is_some_and(|root| driver_key::root_key(root) != 0);
    let pso = match book::of(device).filter(|_| keyed) {
        Some(book) => book.object(key, make)?,
        None => make()?,
    };
    let links = listing.send(compiled);
    Ok(Built { pso, links })
}

/// `CreateGraphicsPipelineState`.
pub(in crate::pipeline) fn graphics(
    device: &ID3D12Device,
    desc: &D3D12_GRAPHICS_PIPELINE_STATE_DESC,
    listing: impl FnOnce(&DriverKey) -> Listing,
    asked: Asked<'_, impl FnOnce(&Links)>,
) -> Result<Built> {
    let key = driver_key::graphics(desc);
    let shape = Shape {
        kind: "graphics",
        bytes: [len(&desc.VS), len(&desc.PS), len(&desc.GS)],
        stages: asked.stages,
        form: Some(asked.form.into()),
    };
    // SAFETY: `desc` is a complete description whose pointers outlive the call.
    let call = || enginehook_telemetry::timed!(super::super::prepare::compiling::DRIVER_GRAPHICS, unsafe { device.CreateGraphicsPipelineState(desc) });
    made(device, (*desc.pRootSignature).as_ref(), key, shape, listing(&key), asked.ahead, call)
}

/// `CreateComputePipelineState`. `cs` is the compute stage's stage-store key,
/// for the pre-create list.
pub(in crate::pipeline) fn compute(device: &ID3D12Device, desc: &D3D12_COMPUTE_PIPELINE_STATE_DESC, stages: Stages<'_>, cs: Option<StageKey>) -> Result<Built> {
    let key = driver_key::compute(desc);
    let shape = Shape { kind: "compute", bytes: [len(&desc.CS), 0, 0], stages, form: Some(Default::default()) };
    // SAFETY: as `graphics`.
    let call = || enginehook_telemetry::timed!(super::super::prepare::compiling::DRIVER_COMPUTE, unsafe { device.CreateComputePipelineState(desc) });
    made(device, (*desc.pRootSignature).as_ref(), key, shape, Listing::compute(&key, desc, cs), |_| (), call)
}

/// `ID3D12Device2::CreatePipelineState` for the stream `desc` on `root`, whose
/// content is `key`. `shape` names its kind and stage sizes.
#[allow(clippy::too_many_arguments)]
pub(in crate::pipeline) fn stream(
    device: &ID3D12Device,
    device2: &ID3D12Device2,
    root: Option<&ID3D12RootSignature>,
    key: DriverKey,
    desc: &D3D12_PIPELINE_STATE_STREAM_DESC,
    shape: Shape<'_>,
    listing: Listing,
    ahead: impl FnOnce(&Links),
) -> Result<Built> {
    // SAFETY: the stream and every pointer in it outlive the call.
    let call = || enginehook_telemetry::timed!(super::super::prepare::compiling::DRIVER_STREAM, unsafe { device2.CreatePipelineState(desc) });
    made(device, root, key, shape, listing, ahead, call)
}
