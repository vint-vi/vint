//! The pixel stage's translation inputs, and the masked pixel variant of a
//! graphics pipeline (`OMSetSampleMaskX`, list slot `0x470`).
//!
//! # The force flag
//!
//! The pixel shader object's stage-record byte `0x0D` bit 6 (`obj+0x55 & 0x40`)
//! is a translator input: with an early `Z_ORDER` the pixel program keeps
//! `[earlydepthstencil]` even when it kills or writes UAVs. It is read at the
//! engine's PSO decision (adapter seam `create/pipeline-ps-order`), which runs
//! the device's `0x2B0` create on the same thread inside [`with_pixel_shader`].
//! The create refuses by name when it runs outside that scope: no other caller
//! of the slot is known, and a create without the fact would guess it.
//!
//! # The masked variant
//!
//! The engine fades object LODs with a 2x2-quad dither: a 64-bit quad sample
//! mask, 16 sample bits per quad pixel (`PA_SC_AA_MASK_X0Y0_X1Y0` /
//! `_X0Y1_X1Y1`). D3D12 has no per-quad-position sample mask, so a masked draw
//! binds a variant of its pipeline whose pixel program discards by its position
//! in the quad against a 4-bit root constant (`mask_param`).
//!
//! # Its depth test
//!
//! The console's mask is raster state: a masked-out or hidden pixel never runs.
//! With the early test a masked-out pixel would still write depth and stencil,
//! so the variant of a pipeline that writes either is tested late, and its
//! hidden pixels run. One that writes neither ([`writes_depth_or_stencil`])
//! keeps the program's own `[earlydepthstencil]` ([`PixelForm::mask_early`]):
//! early test and discard together are the console's result, UAV writes
//! included. The two are different programs under different keys, and the plan
//! check refuses the early one beside a depth or stencil write
//! ([`EARLY_WRITES`]). One difference is left: D3D12 counts an occlusion
//! query at the early test, so it counts masked-out pixels too
//! (`console/list-masked-in-occlusion` tells whether that happens).
//!
//! # Decided with its base, built before it is answered
//!
//! No create-time fact says which pipeline will draw masked. The mask is
//! draw-context state (`ctx+0x12360`), written by the scene code per entity
//! (called by about 25 scene and entity draw functions) and reset to `-1` at
//! pass ends; the draw flush sends it whatever pipeline is bound. Any 1x
//! graphics pipeline an entity draws with can therefore meet a partial mask. So
//! the base create ([`MaskedVariant::spawn`], console slot `0x2B0`, which runs
//! on the title's asynchronous PSO job before the title marks the pipeline
//! created) decides the variant and builds it ([`super::masked_job`]):
//! translation, link and PSO ([`super::super::make::create`]), recorded in the
//! pre-create list with the masked flag so the next run's walk compiles it
//! beside its base. The title draws with the base only after both exist; the
//! two compiles overlap. The boot precompile also derives the variant record of
//! every listed base (`precreate::derive`, same [`takes_variant`] test), so a
//! variant a code change adds or changes is compiled by the walk, not on the
//! title's creates. A masked draw reads the variant through
//! [`MaskedVariant::ready`]: one load once it is there. One a finished walk
//! made is not made again at the create: the driver's cache holds it, and it is
//! made at the base's first bind ([`MaskedVariant::prepare`],
//! [`super::variants`]); a draw that needs it sooner is left out. A variant
//! that fails to build stops under the base create's refusal; a shape the
//! variant cannot take (multisampled targets, a host-DXIL pixel) is kept as its
//! refusal name and answered at a masked draw.
//!
//! - The stages: each console stage other than the pixel by the stage-store
//!   key the base create just stored it under, the console pixel emitted in
//!   masked form.
//! - A pass without a pixel stage (depth-only: shadow and depth pre-passes
//!   draw the same dithered LOD fade) gains the host's masked depth pixel
//!   ([`depth_pixel`], `translator::masked_nothing`): `SV_Position` in, no
//!   output, the same quad test and root constant. Its discard drops the
//!   pixel's depth and stencil writes, which is the engine's coverage. The
//!   pixel input must sit at the row the last pre-raster stage writes the
//!   position at (the PSO create refuses another row), so the program is
//!   built per row, once per process. A mesh pass links by semantic
//!   (measured), so its depth pixel reads row 0 and the pair is built by the
//!   mesh create like any masked mesh pair. A non-mesh depth pixel variant
//!   is listed with the masked flag and no pixel key; the walk rebuilds the
//!   depth pixel from the listed vertex (or geometry) stage.
//! - The masked console pixel obeys the same rule: when it does not read the
//!   position itself it adds the input at the vertex (or title geometry)
//!   stage's position row ([`PixelForm::mask_row`], part of the
//!   translation key), not at its own next free row.
//! - Why not the PSO `SampleMask`: it is one mask for every pixel, applied per
//!   sample. On the 1x targets the variant serves, a pixel has one sample, so
//!   it can only draw all or nothing; the engine's fade masks (32 levels x 4
//!   patterns) fold to one, two or three pixels of each quad (`1 2 4 8`, `6 9`,
//!   `7 B D E`), a per-position pattern the field cannot express. The discard
//!   is the exact form for both the pixel and the depth-only case.
//! - A mesh pipeline builds the masked pair through the same mesh create as
//!   its base ([`Pipeline::create_graphics_keyed`] -> `create_mesh`), with
//!   the masked pixel form: the console pixel is emitted masked (linked form
//!   when the mesh links) and a mesh that links is re-emitted against the
//!   masked pixel's input signature (`link_mesh`). The masked pixel only adds
//!   `SV_Position` to its inputs, and a mesh output signature always carries
//!   `SV_Position` (the D3D12 mesh shader spec makes it mandatory);
//!   mesh-to-pixel linkage is by semantic name and index, not packed row, so
//!   the added input never breaks the pair.
//! - Cost: one more PSO per 1x graphics pipeline a draw binds (compiled by the
//!   walk, or by the create of one never listed),
//!   one masked pixel emit (stage store from the second run on), and for a
//!   linking mesh one re-emit of the mesh stage. All of it on the title's PSO
//!   job, the worker pool or the walk, never on a thread that records.

use std::cell::Cell;
use std::sync::{Arc, OnceLock};

use enginehook_telemetry::{count, counters};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_DEPTH_STENCIL_DESC, D3D12_DEPTH_STENCILOP_DESC, D3D12_DEPTH_WRITE_MASK_ZERO, D3D12_STENCIL_OP_KEEP, ID3D12Device,
    ID3D12PipelineState,
};

use super::super::make::book::Name;
use super::super::{Error, GraphicsPipelinePlan, Pipeline, ShaderBytecode, ShaderContainer, ShaderStage};

counters! {
    // A 1x graphics create whose variant was built.
    pub MASKED_PREPARED = "pipeline/masked-prepared";
    // A variant PSO created with its base.
    pub MASKED_CREATED = "pipeline/masked-created";
    // The variant's build (translate, link, PSO), on
    // the thread that took it (`masked_job`).
    pub MASKED_BUILD = "pipeline/masked-build";
}

/// The pixel stage's translation inputs a create carries.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PixelForm {
    /// The pixel shader object's force flag (stage record `0x0D` bit 6).
    pub force_z_order: bool,
    /// The masked variant: discard by quad position.
    pub quad_mask: bool,
    /// The masked variant of a pipeline that writes neither depth nor stencil:
    /// it keeps the program's own early test. Without it the variant is
    /// tested late.
    pub mask_early: bool,
    /// The limited variant of a mesh pipeline ([`super::limited`]): the mesh
    /// stage's input, not the pixel's, carried with the form so every name
    /// and key that tells two forms apart tells this one too.
    pub mesh_limit: bool,
    /// The row the stage in front writes the position at, for a masked pixel
    /// that does not read it itself. `None` behind a mesh, which links by
    /// semantic.
    pub mask_row: Option<u32>,
}

impl PixelForm {
    /// What of this form the program of `stage` depends on: the pixel stage on
    /// all but the mesh limit, the mesh stage on that alone.
    pub(in crate::pipeline) const fn of(self, stage: ShaderStage) -> Self {
        match stage {
            ShaderStage::Pixel => Self { mesh_limit: false, ..self },
            ShaderStage::Mesh => Self { mesh_limit: self.mesh_limit, ..Self::PLAIN },
            _ => Self::PLAIN,
        }
    }

    /// The program's own form.
    pub const PLAIN: Self = Self { force_z_order: false, quad_mask: false, mask_early: false, mesh_limit: false, mask_row: None };
}

/// The early masked form in a plan that writes depth or stencil, or that is
/// not masked.
pub(in crate::pipeline) const EARLY_WRITES: &str = "sample-mask-early-writes-depth";

/// Whether a draw with the state `d` can change the depth or the stencil of a
/// pixel. A stencil operation other than keep counts whatever its face's test.
pub(in crate::pipeline) fn writes_depth_or_stencil(d: &D3D12_DEPTH_STENCIL_DESC) -> bool {
    let changes = |face: &D3D12_DEPTH_STENCILOP_DESC| {
        [face.StencilFailOp, face.StencilDepthFailOp, face.StencilPassOp].iter().any(|op| *op != D3D12_STENCIL_OP_KEEP)
    };
    (d.DepthEnable.as_bool() && d.DepthWriteMask != D3D12_DEPTH_WRITE_MASK_ZERO)
        || (d.StencilEnable.as_bool() && d.StencilWriteMask != 0 && (changes(&d.FrontFace) || changes(&d.BackFace)))
}

/// Whether the masked variant of a base with the depth state `d` keeps its
/// pixel program's early test; `pixel`: the base has a pixel program (the host
/// depth pixel of a pass without one has a single form).
pub(in crate::pipeline) fn mask_early(pixel: bool, d: &D3D12_DEPTH_STENCIL_DESC) -> bool {
    pixel && !writes_depth_or_stencil(d)
}

/// The pixel form of the masked variant of `base`.
pub(in crate::pipeline) fn masked_form(base: &GraphicsPipelinePlan<'_>) -> PixelForm {
    let pixel = base.stages.iter().any(|s| s.stage == ShaderStage::Pixel);
    let mask_early = mask_early(pixel, &base.depth_stencil_state);
    PixelForm { force_z_order: false, quad_mask: true, mask_early, mesh_limit: base.pixel.mesh_limit, mask_row: None }
}

thread_local! {
    static PIXEL_SHADER: Cell<Option<bool>> = const { Cell::new(None) };
}

/// Runs `f` (the engine's own PSO decision, which calls the device's `0x2B0`
/// create on this thread) with the pixel shader object's force flag read at
/// that decision.
pub fn with_pixel_shader<R>(force_z_order: bool, f: impl FnOnce() -> R) -> R {
    let before = PIXEL_SHADER.replace(Some(force_z_order));
    let out = f();
    PIXEL_SHADER.set(before);
    out
}

/// The force flag of the PSO decision running on this thread, or `None`
/// outside [`with_pixel_shader`].
pub fn pixel_shader_force() -> Option<bool> {
    PIXEL_SHADER.get()
}

/// Where a variant stage's program comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::pipeline) enum Source<'a> {
    /// Host DXIL as is, or (mesh pipeline) the plan's own source.
    Bytes(&'a [u8]),
    /// A console stage the base create translated: its stage-store key.
    Stored(super::super::prepare::precreate::StageKey),
    /// The console pixel container, emitted in masked form.
    MaskedPixel(&'a [u8]),
    /// No pixel stage (a depth-only pass): the host's masked depth pixel
    /// ([`depth_pixel`]), built at the position row of the last stage before
    /// the rasteriser.
    DepthPixel,
}

/// The variant's stages, decoded from the base plan: each stage, its source
/// and the container the variant create sees.
#[derive(Debug, PartialEq, Eq)]
pub(in crate::pipeline) struct Sources<'a> {
    pub(in crate::pipeline) stages: Vec<(ShaderStage, Source<'a>, ShaderContainer)>,
    /// A mesh pipeline: the mesh create builds the pair from the plan's
    /// sources with the masked pixel form.
    pub(in crate::pipeline) mesh: bool,
}

/// What the base pipeline holds for a masked draw.
enum Built {
    /// Not a graphics pipeline: the mask does not apply to it.
    NotApplicable,
    /// A shape the variant cannot take: a masked draw answers this name.
    Refused(&'static str),
    /// The variant PSO, built with its base.
    #[cfg(test)]
    Pso(ID3D12PipelineState),
    /// The variant's build, handed off by the base create.
    Pending(Arc<super::masked_job::Pending>),
}

/// A pipeline's masked variant: built with its base, or the refusal a
/// masked draw on it answers.
pub struct MaskedVariant {
    built: Built,
    /// The base pipeline's sample count: a mask whose pixel bits are all set
    /// is the full mask only on a 1x target.
    samples: u32,
}

impl std::fmt::Debug for MaskedVariant {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let state = match &self.built {
            Built::NotApplicable => "none",
            Built::Refused(shape) => *shape,
            #[cfg(test)]
            Built::Pso(_) => "built",
            Built::Pending(pending) => match pending.answered() {
                None => "pending",
                Some(Ok(_)) => "built",
                Some(Err(shape)) => *shape,
            },
        };
        f.debug_struct("MaskedVariant").field("state", &state).field("samples", &self.samples).finish()
    }
}

impl MaskedVariant {
    /// A pipeline the mask does not apply to (compute, host-built passes).
    pub fn none() -> Self {
        Self { built: Built::NotApplicable, samples: 1 }
    }

    /// Decides the variant of the base pipeline `plan` describes, created as
    /// `base` ([`Pipeline::inputs`]), and builds it or leaves it for its first
    /// bind ([`super::masked_job`]). A shape the
    /// variant cannot take is kept as its refusal name; a build that fails
    /// later stops through `failed` (the base create's refusal).
    pub fn spawn(device: &ID3D12Device, plan: &GraphicsPipelinePlan<'_>, base: Option<u128>, failed: super::masked_job::Failed) -> Self {
        let samples = plan.sample_desc.Count;
        if let Err(shape) = sources(plan.stages, samples) {
            return Self { built: Built::Refused(shape), samples };
        }
        count!(MASKED_PREPARED);
        let pending = super::masked_job::Pending::spawn(device, plan, base, super::masked_job::Kind::Masked, &mut Default::default(), failed);
        Self { built: Built::Pending(pending), samples }
    }

    /// Builds the variant of the base pipeline `plan` describes on this
    /// thread (tests: the build [`Self::spawn`] hands off, awaited). A
    /// shape the variant cannot take is kept as its refusal name; a variant
    /// that fails to build is the error.
    #[cfg(test)]
    pub(crate) fn build(device: &ID3D12Device, plan: &GraphicsPipelinePlan<'_>) -> Result<Self, Error> {
        let samples = plan.sample_desc.Count;
        let sources = match sources(plan.stages, samples) {
            Ok(sources) => sources,
            Err(shape) => return Ok(Self { built: Built::Refused(shape), samples }),
        };
        count!(MASKED_PREPARED);
        let pso = enginehook_telemetry::timed!(MASKED_BUILD, create(device, plan, &sources, None))?.pso;
        Ok(Self { built: Built::Pso(pso), samples })
    }

    /// The variant PSO; `Some(Ok(None))` for a pipeline the mask does not apply
    /// to. A refused variant answers its name every time. `None`: it is not
    /// there yet and was put before the other loads; the draw is left out
    /// ([`super::masked_job`]). Never waits.
    #[inline]
    pub fn ready(&self) -> Option<Result<Option<&ID3D12PipelineState>, &'static str>> {
        match &self.built {
            #[cfg(test)]
            Built::Pso(pso) => Some(Ok(Some(pso))),
            Built::Pending(pending) => pending.ready().map(|pso| pso.map(Some)),
            Built::NotApplicable => Some(Ok(None)),
            Built::Refused(shape) => Some(Err(shape)),
        }
    }

    /// Whether a masked draw takes a variant, or the refusal it answers; asks
    /// for no build.
    pub fn applies(&self) -> Result<bool, &'static str> {
        match &self.built {
            #[cfg(test)]
            Built::Pso(_) => Ok(true),
            Built::Pending(_) => Ok(true),
            Built::NotApplicable => Ok(false),
            Built::Refused(shape) => Err(shape),
        }
    }

    /// The base was bound for the first time: a variant left unmade is made
    /// on the pool, ahead of a masked draw.
    pub fn prepare(&self) {
        if let Built::Pending(pending) = &self.built {
            pending.ask();
        }
    }

    /// The base pipeline's sample count.
    pub fn samples(&self) -> u32 {
        self.samples
    }

    /// A variant whose `plan` stages are already host DXIL, the pixel stage
    /// in masked form (tests: no console container is needed to prove the
    /// variant's binding).
    #[cfg(test)]
    pub(crate) fn from_host_stages(device: &ID3D12Device, plan: &GraphicsPipelinePlan<'_>) -> Self {
        let variant = GraphicsPipelinePlan { pixel: masked_form(plan), ..*plan };
        let pso = Pipeline::create_graphics(device, &variant).expect("the masked variant").pso;
        Self { built: Built::Pso(pso), samples: plan.sample_desc.Count }
    }

    /// A variant not there yet, and what makes it appear (tests).
    #[cfg(test)]
    pub(crate) fn late() -> (Self, impl FnOnce(ID3D12PipelineState)) {
        let (pending, built) = super::masked_job::Pending::coming();
        (Self { built: Built::Pending(pending), samples: 1 }, built)
    }

    /// True once the variant PSO exists (tests and diagnostics; never waits).
    pub fn created(&self) -> bool {
        match &self.built {
            #[cfg(test)]
            Built::Pso(_) => true,
            Built::Pending(pending) => matches!(pending.answered(), Some(Ok(_))),
            _ => false,
        }
    }
}

/// The variant's stages for a base plan with `stages` and `samples`, or the
/// name of the shape the variant cannot take. Pure: no device, no emit.
pub(in crate::pipeline) fn sources<'a>(stages: &[ShaderBytecode<'a>], samples: u32) -> Result<Sources<'a>, &'static str> {
    takes_variant(samples)?;
    let mesh = stages.iter().any(|s| s.stage == ShaderStage::Mesh);
    let depth_only = !stages.iter().any(|s| s.stage == ShaderStage::Pixel);
    let mut out = Vec::with_capacity(stages.len() + 1);
    for shader in stages {
        let source = match shader.container {
            // A host pixel program has no masked form to emit.
            ShaderContainer::HostDxil if shader.stage == ShaderStage::Pixel => {
                return Err("sample-mask-host-pixel");
            }
            ShaderContainer::Unknown => return Err("shader-container-unknown"),
            // A mesh pair is built by the mesh create from the plan's sources.
            _ if mesh => Source::Bytes(shader.bytes),
            ShaderContainer::Console if shader.stage == ShaderStage::Pixel => Source::MaskedPixel(shader.bytes),
            // Outside any pixel scope: the key the base create's
            // translation of this (non-pixel) stage stored under.
            ShaderContainer::Console => Source::Stored(crate::pipeline::stage::stage_key::stage_key(shader.bytes, PixelForm::PLAIN)),
            ShaderContainer::HostDxil => Source::Bytes(shader.bytes),
        };
        // The variant create sees host DXIL except a mesh pair's own sources.
        let container = if mesh { shader.container } else { ShaderContainer::HostDxil };
        out.push((shader.stage, source, container));
    }
    if depth_only {
        // The pass gains the host pixel that discards by quad position: its
        // depth and stencil writes are the ones the mask leaves.
        out.push((ShaderStage::Pixel, Source::DepthPixel, ShaderContainer::HostDxil));
    }
    Ok(Sources { stages: out, mesh })
}

/// Whether a base pipeline drawing `samples` per pixel takes a masked
/// variant: the base create's own test ([`sources`]), and the pre-create
/// derivation's for a listed base record (`precreate::derive`), whose stages
/// are console containers by construction (a record names a stage-store key
/// for each). The engine's mask carries 16 sample bits per quad pixel; only
/// a 1x target reduces it to one bit per pixel. A per-sample form is
/// unported.
pub(in crate::pipeline) fn takes_variant(samples: u32) -> Result<(), &'static str> {
    if samples != 1 {
        return Err("sample-mask-multisampled");
    }
    Ok(())
}

/// Whether `bytes` are the masked depth pixel a mesh pair reads the
/// position by semantic with (row 0, [`pixel_row`]): the host pixel stage of
/// a depth-only mesh pass's variant. The pre-create list names it by the
/// variant's form, not by a stage key (`precreate::derive::depth_pixel`).
pub(in crate::pipeline) fn is_mesh_depth_pixel(bytes: &[u8]) -> bool {
    depth_pixel(0).is_ok_and(|pixel| *pixel == *bytes)
}

/// A non-pixel console stage the base create translated is in neither the
/// stage memory nor the disk store.
const STAGE_MISSING: &str = "sample-mask-stage-missing";

/// One stage's host program and its stage-store key.
fn resolve(stage: ShaderStage, source: &Source<'_>, form: PixelForm, row: Option<u32>) -> Result<Resolved, Error> {
    match source {
        Source::Bytes(bytes) => Ok((Arc::from(*bytes), None)),
        Source::Stored(key) => super::super::stage::stages::stored_stage(super::super::prepare::disk::shaders(), key)
            .map(|host| (host.dxil, Some(*key)))
            .ok_or(super::super::refusal(STAGE_MISSING)),
        // The masked console pixel adds its position input at the row the
        // previous stage writes it (a vertex-to-pixel link needs the same
        // row); the row is part of the translation key.
        Source::MaskedPixel(container) => {
            let row = row.ok_or(super::super::refusal(POSITION_ROW))?;
            let form = PixelForm { mask_row: Some(row), ..form };
            let (host, key) = super::super::translate_stage_keyed(stage, container, form)?;
            Ok((host.dxil, Some(key)))
        }
        // A host program with no stage-store key: listed with the masked
        // flag and no pixel key, rebuilt by the walk from the same row.
        Source::DepthPixel => {
            let row = row.ok_or(super::super::refusal(POSITION_ROW))?;
            Ok((depth_pixel(row).map_err(super::super::refusal)?, None))
        }
    }
}

/// One resolved stage: its host program and its stage-store key.
type Resolved = (Arc<[u8]>, Option<super::super::prepare::precreate::StageKey>);

/// The last pre-raster stage writes no `SV_Position` row the masked pixel can
/// read it at.
pub(in crate::pipeline) const POSITION_ROW: &str = "sample-mask-position-row";

/// Rows a pre-raster stage can write `SV_Position` at (32 output registers).
const POSITION_ROWS: usize = 32;

/// The masked depth pixel reading `SV_Position` at `row`, built once per row
/// for the process and shared by every depth-only variant.
pub(crate) fn depth_pixel(row: u32) -> Result<Arc<[u8]>, &'static str> {
    static BUILT: [OnceLock<Result<Arc<[u8]>, &'static str>>; POSITION_ROWS] = [const { OnceLock::new() }; POSITION_ROWS];
    let slot = BUILT.get(row as usize).ok_or(POSITION_ROW)?;
    let made = || super::super::stage::translator::masked_nothing(row as u8).map(Arc::from).map_err(|stopped| stopped.name);
    slot.get_or_init(made).clone()
}

/// The masked depth pixel for a pipeline whose last pre-raster stage is the
/// host program `last` (the walk's rebuild of a listed depth-only variant).
pub(in crate::pipeline) fn depth_pixel_after(last: &[u8]) -> Result<Arc<[u8]>, &'static str> {
    depth_pixel(crate::dxbc::output_position_row(last).ok_or(POSITION_ROW)?)
}

/// The index of the last stage before the rasteriser among `stages`: a title
/// geometry stage, else the vertex stage (a rectangle list's host geometry
/// stage copies the vertex outputs).
pub(in crate::pipeline) fn last_pre_raster(stages: impl Iterator<Item = ShaderStage> + Clone, rect_list: bool) -> Option<usize> {
    let find = |wanted| stages.clone().position(|stage| stage == wanted);
    find(ShaderStage::Geometry).filter(|_| !rect_list).or_else(|| find(ShaderStage::Vertex))
}

/// The row a pixel stage of the variant reads `SV_Position` at. A mesh pair
/// links by semantic, not row (measured: a pixel reading the position at any
/// row creates behind a mesh writing it at row 1), and
/// its stages are built inside the mesh create: row 0.
fn pixel_row(sources: &Sources<'_>, resolved: &[Option<Resolved>], rect_list: bool) -> Result<u32, Error> {
    if sources.mesh {
        return Ok(0);
    }
    let last = last_pre_raster(sources.stages.iter().map(|(stage, _, _)| *stage), rect_list);
    let bytes = last.and_then(|index| resolved.get(index)?.as_ref()).ok_or(super::super::refusal(POSITION_ROW))?;
    crate::dxbc::output_position_row(&bytes.0).ok_or(super::super::refusal(POSITION_ROW))
}

/// A pixel stage resolved after the stages before the rasteriser.
fn is_pixel(source: &Source<'_>) -> bool {
    matches!(source, Source::MaskedPixel(_) | Source::DepthPixel)
}

/// The masked pixel's stage key in the record of the variant of the base `plan`,
/// whose stage at an index is the host program `host` answers: what [`create`]
/// makes for the same base. `Some(None)`: a depth-only pass, listed without a
/// pixel key. `None`: no record can say it.
pub(in crate::pipeline) fn listed_pixel<'a>(plan: &GraphicsPipelinePlan<'_>, host: impl FnOnce(usize) -> &'a [u8]) -> Option<Option<super::super::prepare::precreate::StageKey>> {
    let Some(pixel) = plan.stages.iter().find(|s| s.stage == ShaderStage::Pixel) else { return Some(None) };
    if pixel.container != ShaderContainer::Console {
        return None;
    }
    let last = last_pre_raster(plan.stages.iter().map(|s| s.stage), plan.rect_list)?;
    let row = crate::dxbc::output_position_row(host(last))?;
    let form = PixelForm { mask_row: Some(row), ..masked_form(plan) };
    Some(Some(super::super::stage::stage_key::stage_key(pixel.bytes, form.of(ShaderStage::Pixel))))
}

/// The variant of `base` made of `sources`; `name`: its name as a variant of
/// that base, when the base has one.
pub(in crate::pipeline) fn create(device: &ID3D12Device, base: &GraphicsPipelinePlan<'_>, sources: &Sources<'_>, name: Option<Name>) -> Result<Pipeline, Error> {
    count!(MASKED_CREATED);
    let form = masked_form(base);
    // The stages before the rasteriser first: the pixel reads their row.
    let mut resolved: Vec<Option<Resolved>> = Vec::with_capacity(sources.stages.len());
    for (stage, source, _) in &sources.stages {
        resolved.push(if is_pixel(source) { None } else { Some(resolve(*stage, source, form, None)?) });
    }
    if sources.stages.iter().any(|(_, source, _)| is_pixel(source)) {
        let row = pixel_row(sources, &resolved, base.rect_list)?;
        for (index, (stage, source, _)) in sources.stages.iter().enumerate() {
            if is_pixel(source) {
                resolved[index] = Some(resolve(*stage, source, form, Some(row))?);
            }
        }
    }
    let resolved: Vec<Resolved> =
        resolved.into_iter().map(|r| r.ok_or(super::super::refusal(POSITION_ROW))).collect::<Result<_, _>>()?;
    let stages: Vec<ShaderBytecode<'_>> = sources
        .stages
        .iter()
        .zip(&resolved)
        .map(|((stage, _, container), (bytes, _))| ShaderBytecode { stage: *stage, bytes, container: *container })
        .collect();
    let keys: Vec<_> = resolved.iter().map(|(_, key)| *key).collect();
    let plan = GraphicsPipelinePlan {
        stages: &stages,
        stream_output: None,
        cached_pso: None,
        pixel: form,
        ..*base
    };
    // The keys ride along so the variant is listed with the masked flag and
    // pre-created with its base on the next run. A mesh create builds its
    // stages with the masked form here and records their keys itself.
    Pipeline::create_graphics_as(device, &plan, Some(&keys), name).inspect_err(|e| {
        tracing::error!(error = ?e, keys = ?keys, "STRICT STOP detail: masked pipeline variant create");
    })
}
