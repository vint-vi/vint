//! The recipe of a create: the title's plan as one value, before any stage is
//! read.
//!
//! The root signature is named by the key of its blob, a console stage by its
//! source key ([`super::super::stage_key`]), host DXIL by its content; the state
//! follows field by field. The base and the variants the host makes of it
//! ([`super::super::variant::masked_job`]) share one recipe: a variant is its base's in
//! another [`Form`], so its key is known without touching a stage. Only a plan
//! that names a variant by itself (no base beside it) has the form's own facts
//! in its recipe.
//!
//! One process, one device: what else a stage's host program depends on (the
//! translator, the card, the choice of passes, the effects left out) does not
//! change while the book lives.
//!
//! [`asked`] reads a kept recipe back into the description it names. A change
//! to what is written here takes new kind numbers: recipes are kept in files.

use enginehook_core::pipelines::{Form, RecipeWriter};
use windows::Win32::Graphics::Direct3D12::{D3D12_BLEND_DESC, D3D12_DEPTH_STENCIL_DESC, D3D12_RASTERIZER_DESC};

use super::book::Name;
use super::ids::Ids;
use super::super::stage::mesh_memo::StageId;
use super::super::{ComputePipelinePlan, GraphicsPipelinePlan, ShaderStage};

#[cfg_attr(not(test), expect(dead_code, reason = "for the preparation's walk over kept recipes"))]
pub(in crate::pipeline) mod asked;

const GRAPHICS: u8 = 1;
const COMPUTE: u8 = 2;

/// The name of the graphics or mesh plan `plan`, whose stages are `ids`.
/// `None`: it cannot be named without its bytes (a root signature without a
/// blob key, or a stage whose container kind the seam did not record).
pub(in crate::pipeline) fn graphics(plan: &GraphicsPipelinePlan<'_>, ids: &Ids) -> Option<Name> {
    let root = named_root(plan.root_signature.raw())?;
    let mut w = RecipeWriter::new(GRAPHICS, root);
    w.number(plan.stages.len() as u32);
    for (index, shader) in plan.stages.iter().enumerate() {
        stage(&mut w, shader.stage, ids.get(index)?);
    }
    let form = plan.pixel;
    let flags = [form.force_z_order, form.mask_early, form.mask_row.is_some(), plan.rect_list, plan.depth_bounds];
    w.number(flags.iter().enumerate().map(|(bit, set)| u32::from(*set) << bit).sum());
    if let Some(row) = form.mask_row {
        w.number(row);
    }
    w.number(plan.input_layout.len() as u32);
    for e in plan.input_layout {
        w.text(e.semantic_name.as_bytes());
        w.number(e.semantic_index);
        w.signed(e.format.0);
        w.number(e.input_slot);
        w.number(e.aligned_byte_offset);
        w.signed(e.input_slot_class.0);
        w.number(e.instance_data_step_rate);
    }
    blend(&mut w, &plan.blend_state);
    w.number(plan.sample_mask);
    rasterizer(&mut w, &plan.rasterizer_state);
    depth(&mut w, &plan.depth_stencil_state);
    w.signed(plan.strip_cut_value.0);
    w.signed(plan.topology.0);
    w.number(plan.num_render_targets);
    for format in plan.render_target_formats {
        w.signed(format.0);
    }
    w.signed(plan.dsv_format.0);
    w.number(plan.sample_desc.Count);
    w.number(plan.sample_desc.Quality);
    w.number(plan.node_mask);
    w.signed(plan.flags.0);
    Some(Name::new(w.finish(), Form::of(form.quad_mask, form.mesh_limit)))
}

/// The name of the compute plan `plan`; as for [`graphics`].
pub(in crate::pipeline) fn compute(plan: &ComputePipelinePlan<'_>, ids: &Ids) -> Option<Name> {
    let mut w = RecipeWriter::new(COMPUTE, named_root(plan.root_signature.raw())?);
    stage(&mut w, plan.stage.stage, ids.get(0)?);
    w.number(plan.node_mask);
    w.signed(plan.flags.0);
    Some(Name::new(w.finish(), Form::Base))
}

fn named_root(root: &windows::Win32::Graphics::Direct3D12::ID3D12RootSignature) -> Option<u128> {
    Some(super::driver_key::root_key(root)).filter(|key| *key != 0)
}

fn stage(w: &mut RecipeWriter, stage: ShaderStage, id: StageId) {
    let (source, id) = match &id {
        StageId::Console(id) => (1, id),
        StageId::Host(id) => (2, id),
    };
    w.stage(stage as u8, source, id);
}

fn blend(w: &mut RecipeWriter, b: &D3D12_BLEND_DESC) {
    w.signed(b.AlphaToCoverageEnable.0);
    w.signed(b.IndependentBlendEnable.0);
    for rt in &b.RenderTarget {
        let fields = [
            rt.BlendEnable.0,
            rt.LogicOpEnable.0,
            rt.SrcBlend.0,
            rt.DestBlend.0,
            rt.BlendOp.0,
            rt.SrcBlendAlpha.0,
            rt.DestBlendAlpha.0,
            rt.BlendOpAlpha.0,
            rt.LogicOp.0,
            i32::from(rt.RenderTargetWriteMask),
        ];
        fields.into_iter().for_each(|field| w.signed(field));
    }
}

fn rasterizer(w: &mut RecipeWriter, r: &D3D12_RASTERIZER_DESC) {
    let fields = [
        r.FillMode.0,
        r.CullMode.0,
        r.FrontCounterClockwise.0,
        r.DepthBias,
        r.DepthClipEnable.0,
        r.MultisampleEnable.0,
        r.AntialiasedLineEnable.0,
        r.ConservativeRaster.0,
    ];
    fields.into_iter().for_each(|field| w.signed(field));
    w.number(r.DepthBiasClamp.to_bits());
    w.number(r.SlopeScaledDepthBias.to_bits());
    w.number(r.ForcedSampleCount);
}

fn depth(w: &mut RecipeWriter, d: &D3D12_DEPTH_STENCIL_DESC) {
    let fields = [
        d.DepthEnable.0,
        d.DepthWriteMask.0,
        d.DepthFunc.0,
        d.StencilEnable.0,
        i32::from(d.StencilReadMask),
        i32::from(d.StencilWriteMask),
    ];
    fields.into_iter().for_each(|field| w.signed(field));
    for face in [&d.FrontFace, &d.BackFace] {
        let ops = [face.StencilFailOp.0, face.StencilDepthFailOp.0, face.StencilPassOp.0, face.StencilFunc.0];
        ops.into_iter().for_each(|op| w.signed(op));
    }
}

#[cfg(test)]
#[path = "tests/recipe.rs"]
mod tests;
