//! A kept recipe, read back: what the title asked for, without the title.
//!
//! The stages are named, not held: whoever builds the pipeline finds the host
//! program of each by its [`StageId`] and gives them, with the root signature,
//! to [`Graphics::plan`] or [`Compute::plan`]. The plan is then the title's
//! own ([`Form::Base`]); the variants are made from it as beside a create
//! (`super::masked::masked_form`, `super::limited`).
//!
//! [`Form::Base`]: enginehook_core::pipelines::Form

use enginehook_core::pipelines::{Recipe, RecipeReader};
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_SAMPLE_DESC};
use windows::core::BOOL;

use crate::pipeline::{InputElement, PixelForm, RootSignature, ShaderBytecode};
use super::{COMPUTE, ComputePipelinePlan, GRAPHICS, GraphicsPipelinePlan, ShaderStage, StageId};

/// The stages by the number a recipe has for them.
const STAGES: [ShaderStage; 7] = [
    ShaderStage::Vertex,
    ShaderStage::Pixel,
    ShaderStage::Geometry,
    ShaderStage::Hull,
    ShaderStage::Domain,
    ShaderStage::Compute,
    ShaderStage::Mesh,
];
const _: () = {
    let mut n = 0;
    while n < STAGES.len() {
        assert!(STAGES[n] as usize == n);
        n += 1;
    }
};

/// Most input elements a create may name.
const MAX_ELEMENTS: u32 = D3D12_IA_VERTEX_INPUT_STRUCTURE_ELEMENT_COUNT;

/// The description of a recipe.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::pipeline) enum Asked {
    Graphics(Box<Graphics>),
    Compute(Compute),
}

/// A graphics or mesh pipeline.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::pipeline) struct Graphics {
    /// The key of the root signature's blob.
    pub(in crate::pipeline) root: u128,
    pub(in crate::pipeline) stages: Vec<(ShaderStage, StageId)>,
    elements: Vec<Element>,
    pixel: PixelForm,
    rect_list: bool,
    depth_bounds: bool,
    blend: D3D12_BLEND_DESC,
    sample_mask: u32,
    rasterizer: D3D12_RASTERIZER_DESC,
    depth: D3D12_DEPTH_STENCIL_DESC,
    strip_cut: D3D12_INDEX_BUFFER_STRIP_CUT_VALUE,
    topology: D3D12_PRIMITIVE_TOPOLOGY_TYPE,
    targets: u32,
    formats: [DXGI_FORMAT; 8],
    dsv: DXGI_FORMAT,
    sample: DXGI_SAMPLE_DESC,
    node_mask: u32,
    flags: D3D12_PIPELINE_STATE_FLAGS,
}

/// A compute pipeline.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::pipeline) struct Compute {
    /// The key of the root signature's blob.
    pub(in crate::pipeline) root: u128,
    pub(in crate::pipeline) stage: StageId,
    node_mask: u32,
    flags: D3D12_PIPELINE_STATE_FLAGS,
}

#[derive(Clone, Debug, PartialEq)]
struct Element {
    name: String,
    index: u32,
    format: DXGI_FORMAT,
    slot: u32,
    offset: u32,
    class: D3D12_INPUT_CLASSIFICATION,
    step: u32,
}

/// What `recipe` names. `None`: it is not one this version writes, whole.
pub(in crate::pipeline) fn read(recipe: &Recipe) -> Option<Asked> {
    let (kind, root, mut r) = recipe.read()?;
    let asked = match kind {
        GRAPHICS => Asked::Graphics(Box::new(graphics(root, &mut r)?)),
        COMPUTE => {
            let (ShaderStage::Compute, stage) = stage(&mut r)? else { return None };
            Asked::Compute(Compute { root, stage, node_mask: r.number()?, flags: D3D12_PIPELINE_STATE_FLAGS(r.signed()?) })
        }
        _ => return None,
    };
    r.at_end().then_some(asked)
}

impl Graphics {
    /// The input elements, for [`Graphics::plan`].
    pub(in crate::pipeline) fn elements(&self) -> Vec<InputElement<'_>> {
        self.elements
            .iter()
            .map(|e| InputElement {
                semantic_name: &e.name,
                semantic_index: e.index,
                format: e.format,
                input_slot: e.slot,
                aligned_byte_offset: e.offset,
                input_slot_class: e.class,
                instance_data_step_rate: e.step,
            })
            .collect()
    }

    /// The create's plan, of the programs `stages` found for
    /// [`Graphics::stages`] in that order.
    pub(in crate::pipeline) fn plan<'a>(
        &self,
        root_signature: &'a RootSignature,
        stages: &'a [ShaderBytecode<'a>],
        input_layout: &'a [InputElement<'a>],
    ) -> GraphicsPipelinePlan<'a> {
        GraphicsPipelinePlan {
            root_signature,
            stages,
            input_layout,
            blend_state: self.blend,
            sample_mask: self.sample_mask,
            rasterizer_state: self.rasterizer,
            depth_stencil_state: self.depth,
            strip_cut_value: self.strip_cut,
            topology: self.topology,
            num_render_targets: self.targets,
            render_target_formats: self.formats,
            dsv_format: self.dsv,
            sample_desc: self.sample,
            node_mask: self.node_mask,
            flags: self.flags,
            stream_output: None,
            cached_pso: None,
            pixel: self.pixel,
            rect_list: self.rect_list,
            depth_bounds: self.depth_bounds,
        }
    }
}

impl Compute {
    /// The create's plan, of the program `stage`.
    pub(in crate::pipeline) fn plan<'a>(&self, root_signature: &'a RootSignature, stage: ShaderBytecode<'a>) -> ComputePipelinePlan<'a> {
        ComputePipelinePlan { root_signature, stage, node_mask: self.node_mask, flags: self.flags, cached_pso: None }
    }
}

fn graphics(root: u128, r: &mut RecipeReader<'_>) -> Option<Graphics> {
    let count = r.number()?;
    if count as usize > STAGES.len() {
        return None;
    }
    let stages = (0..count).map(|_| stage(r)).collect::<Option<_>>()?;
    let bits = r.number()?;
    if bits >= 1 << 5 {
        return None;
    }
    let bit = |n: u32| bits >> n & 1 != 0;
    let mask_row = if bit(2) { Some(r.number()?) } else { None };
    let pixel = PixelForm { force_z_order: bit(0), mask_early: bit(1), mask_row, ..PixelForm::default() };
    let count = r.number()?;
    if count > MAX_ELEMENTS {
        return None;
    }
    let elements = (0..count).map(|_| element(r)).collect::<Option<_>>()?;
    Some(Graphics {
        root,
        stages,
        elements,
        pixel,
        rect_list: bit(3),
        depth_bounds: bit(4),
        blend: blend(r)?,
        sample_mask: r.number()?,
        rasterizer: rasterizer(r)?,
        depth: depth(r)?,
        strip_cut: D3D12_INDEX_BUFFER_STRIP_CUT_VALUE(r.signed()?),
        topology: D3D12_PRIMITIVE_TOPOLOGY_TYPE(r.signed()?),
        targets: r.number()?,
        formats: {
            let mut formats = [DXGI_FORMAT::default(); 8];
            for format in &mut formats {
                *format = DXGI_FORMAT(r.signed()?);
            }
            formats
        },
        dsv: DXGI_FORMAT(r.signed()?),
        sample: DXGI_SAMPLE_DESC { Count: r.number()?, Quality: r.number()? },
        node_mask: r.number()?,
        flags: D3D12_PIPELINE_STATE_FLAGS(r.signed()?),
    })
}

fn stage(r: &mut RecipeReader<'_>) -> Option<(ShaderStage, StageId)> {
    let (slot, source, id) = r.stage()?;
    let id = match source {
        1 => StageId::Console(id),
        2 => StageId::Host(id),
        _ => return None,
    };
    Some((*STAGES.get(usize::from(slot))?, id))
}

fn element(r: &mut RecipeReader<'_>) -> Option<Element> {
    Some(Element {
        name: std::str::from_utf8(r.text()?).ok()?.to_owned(),
        index: r.number()?,
        format: DXGI_FORMAT(r.signed()?),
        slot: r.number()?,
        offset: r.number()?,
        class: D3D12_INPUT_CLASSIFICATION(r.signed()?),
        step: r.number()?,
    })
}

fn flag(r: &mut RecipeReader<'_>) -> Option<BOOL> {
    r.signed().map(BOOL)
}

fn byte(r: &mut RecipeReader<'_>) -> Option<u8> {
    u8::try_from(r.signed()?).ok()
}

fn blend(r: &mut RecipeReader<'_>) -> Option<D3D12_BLEND_DESC> {
    let mut blend = D3D12_BLEND_DESC { AlphaToCoverageEnable: flag(r)?, IndependentBlendEnable: flag(r)?, ..Default::default() };
    for target in &mut blend.RenderTarget {
        *target = D3D12_RENDER_TARGET_BLEND_DESC {
            BlendEnable: flag(r)?,
            LogicOpEnable: flag(r)?,
            SrcBlend: D3D12_BLEND(r.signed()?),
            DestBlend: D3D12_BLEND(r.signed()?),
            BlendOp: D3D12_BLEND_OP(r.signed()?),
            SrcBlendAlpha: D3D12_BLEND(r.signed()?),
            DestBlendAlpha: D3D12_BLEND(r.signed()?),
            BlendOpAlpha: D3D12_BLEND_OP(r.signed()?),
            LogicOp: D3D12_LOGIC_OP(r.signed()?),
            RenderTargetWriteMask: byte(r)?,
        };
    }
    Some(blend)
}

fn rasterizer(r: &mut RecipeReader<'_>) -> Option<D3D12_RASTERIZER_DESC> {
    let mut state = D3D12_RASTERIZER_DESC {
        FillMode: D3D12_FILL_MODE(r.signed()?),
        CullMode: D3D12_CULL_MODE(r.signed()?),
        FrontCounterClockwise: flag(r)?,
        DepthBias: r.signed()?,
        DepthClipEnable: flag(r)?,
        MultisampleEnable: flag(r)?,
        AntialiasedLineEnable: flag(r)?,
        ConservativeRaster: D3D12_CONSERVATIVE_RASTERIZATION_MODE(r.signed()?),
        ..Default::default()
    };
    state.DepthBiasClamp = f32::from_bits(r.number()?);
    state.SlopeScaledDepthBias = f32::from_bits(r.number()?);
    state.ForcedSampleCount = r.number()?;
    Some(state)
}

fn depth(r: &mut RecipeReader<'_>) -> Option<D3D12_DEPTH_STENCIL_DESC> {
    Some(D3D12_DEPTH_STENCIL_DESC {
        DepthEnable: flag(r)?,
        DepthWriteMask: D3D12_DEPTH_WRITE_MASK(r.signed()?),
        DepthFunc: D3D12_COMPARISON_FUNC(r.signed()?),
        StencilEnable: flag(r)?,
        StencilReadMask: byte(r)?,
        StencilWriteMask: byte(r)?,
        FrontFace: face(r)?,
        BackFace: face(r)?,
    })
}

fn face(r: &mut RecipeReader<'_>) -> Option<D3D12_DEPTH_STENCILOP_DESC> {
    Some(D3D12_DEPTH_STENCILOP_DESC {
        StencilFailOp: D3D12_STENCIL_OP(r.signed()?),
        StencilDepthFailOp: D3D12_STENCIL_OP(r.signed()?),
        StencilPassOp: D3D12_STENCIL_OP(r.signed()?),
        StencilFunc: D3D12_COMPARISON_FUNC(r.signed()?),
    })
}

#[cfg(test)]
#[path = "asked_tests.rs"]
mod tests;
