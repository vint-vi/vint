//! The limited variants of a mesh pipeline: the same pipeline with the mesh
//! stage in its limited form (`enginehook_decompiler::engine::MeshForm`), which
//! draws nothing for a group id at or above the group count of its draw's
//! record. The list draws small batch-cull ring records with it
//! (`console/list/mesh_limit.rs`).
//!
//! - **Which pipelines.** Every mesh pipeline whose mesh stage is a console
//!   program and whose root signature carries the record's root SRV
//!   ([`super::mesh_limit_param`]). Whether the ring draws a program is a flag
//!   of the engine's own program record, not of the container, so the create
//!   cannot leave the others out. Decided here, once; a pipeline without the
//!   variant keeps `ExecuteIndirect` for its records.
//! - **Two of them.** The plain one, and the limited form of the quad-masked
//!   variant for a pipeline that takes one ([`super::masked`]).
//! - **When.** When a draw asks, or beside the base on the pool when an earlier
//!   run drew with it ([`super::masked_job`]); a draw never waits for one. Listed by its own create and derived for
//!   the prewarm from every listed base ([`super::super::prepare::precreate`]).

use std::sync::Arc;

use enginehook_telemetry::{count, counters};
use windows::Win32::Graphics::Direct3D12::{ID3D12Device, ID3D12PipelineState};

use super::masked_job::{Failed, Kept, Kind, Pending};
use super::super::{GraphicsPipelinePlan, PixelForm, ShaderContainer, ShaderStage};

counters! {
    // A mesh create whose limited variants were handed off.
    pub LIMITED_PREPARED = "pipeline/mesh-limited-prepared";
    // A mesh create without them: no root parameter, or a host mesh stage.
    pub LIMITED_ABSENT = "pipeline/mesh-limited-absent";
    // A limited variant's build, on the thread that took it (timed).
    pub LIMITED_BUILD = "pipeline/mesh-limited-build";
}

/// A mesh pipeline's limited variants.
pub struct LimitedVariant {
    plain: Arc<Pending>,
    masked: Option<Arc<Pending>>,
}

impl std::fmt::Debug for LimitedVariant {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LimitedVariant")
            .field("plain", &self.plain.answered().is_some())
            .field("masked", &self.masked.as_ref().map(|m| m.answered().is_some()))
            .finish()
    }
}

/// Whether the pipeline `plan` describes, on a root signature that carries the
/// record's address (`param`) or not, has limited variants.
pub(in crate::pipeline) fn takes(plan: &GraphicsPipelinePlan<'_>, param: bool) -> bool {
    param && plan.stages.iter().any(|s| s.stage == ShaderStage::Mesh && s.container == ShaderContainer::Console)
}

impl LimitedVariant {
    /// Decides the variants of the base pipeline `plan` describes and leaves
    /// them for a draw, or for the worker pool now when an earlier run drew with
    /// them; `None` for a pipeline that has none. `param`: its root signature carries the record's address. `base`:
    /// the inputs of the base's create ([`super::super::Pipeline::inputs`]). A build that fails later stops through
    /// `failed`.
    pub fn spawn(device: &ID3D12Device, plan: &GraphicsPipelinePlan<'_>, param: bool, base: Option<u128>, failed: Failed) -> Option<Self> {
        if !plan.stages.iter().any(|s| s.stage == ShaderStage::Mesh) {
            return None;
        }
        if !takes(plan, param) {
            count!(LIMITED_ABSENT);
            return None;
        }
        count!(LIMITED_PREPARED);
        let limited = GraphicsPipelinePlan { pixel: PixelForm { mesh_limit: true, ..plan.pixel }, ..*plan };
        let mut kept = Kept::default();
        let plain = Pending::spawn(device, &limited, base, Kind::Limited, &mut kept, failed);
        let masked = super::masked::sources(plan.stages, plan.sample_desc.Count)
            .is_ok()
            .then(|| Pending::spawn(device, &limited, base, Kind::LimitedMasked, &mut kept, failed));
        Some(Self { plain, masked })
    }

    /// The limited pipeline if it exists now. `None`: it was asked for, and
    /// the draw keeps its `ExecuteIndirect` ([`super::masked_job`]).
    #[inline]
    pub fn plain(&self) -> Option<Result<&ID3D12PipelineState, &'static str>> {
        self.plain.ready()
    }

    /// The limited form of the masked variant, as [`Self::plain`]; asked only
    /// of a pipeline that has a masked variant.
    #[inline]
    pub fn masked(&self) -> Option<Result<&ID3D12PipelineState, &'static str>> {
        match &self.masked {
            Some(masked) => masked.ready(),
            None => Some(Err(super::masked_job::LIMIT_FAILED)),
        }
    }

    /// Variants not there yet, and what makes each appear (tests).
    #[cfg(test)]
    pub(crate) fn late() -> (Self, impl FnOnce(ID3D12PipelineState), impl FnOnce(ID3D12PipelineState)) {
        let ((plain, plain_built), (masked, masked_built)) = (Pending::coming(), Pending::coming());
        (Self { plain, masked: Some(masked) }, plain_built, masked_built)
    }

    /// Variants already built (tests: a list's binds, no console container).
    #[cfg(test)]
    pub(crate) fn built(plain: ID3D12PipelineState, masked: Option<ID3D12PipelineState>) -> Self {
        Self { plain: Pending::built(plain), masked: masked.map(Pending::built) }
    }
}
