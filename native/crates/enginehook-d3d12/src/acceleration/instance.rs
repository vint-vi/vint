use super::INSTANCE_FIELD_MAX;
use super::geometry::check_build_flags;
use super::refusal::refusal;
use crate::error::Result;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_NONE,
    D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAGS,
    D3D12_RAYTRACING_INSTANCE_FLAG_FORCE_OPAQUE,
    D3D12_RAYTRACING_INSTANCE_FLAG_TRIANGLE_CULL_DISABLE,
};

/// Instance flags, as the plan names them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct InstanceFlags {
    /// Disable triangle face culling for this instance.
    pub triangle_cull_disable: bool,
    /// Treat this instance's geometry as opaque.
    pub force_opaque: bool,
}

impl InstanceFlags {
    /// The D3D12 instance flag bits these booleans name.
    pub const fn bits(self) -> u32 {
        let mut bits = 0u32;
        if self.triangle_cull_disable {
            bits |= D3D12_RAYTRACING_INSTANCE_FLAG_TRIANGLE_CULL_DISABLE.0 as u32;
        }
        if self.force_opaque {
            bits |= D3D12_RAYTRACING_INSTANCE_FLAG_FORCE_OPAQUE.0 as u32;
        }
        bits
    }
}

/// One top-level instance.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct InstancePlan {
    /// The 3x4 row-major instance transform (12 floats).
    pub transform: [f32; 12],
    /// 24-bit instance id.
    pub instance_id: u32,
    /// 8-bit instance visibility mask.
    pub instance_mask: u8,
    /// 24-bit contribution-to-hit-group index.
    pub contribution_to_hit_group_index: u32,
    /// Per-instance flags.
    pub flags: InstanceFlags,
    /// GPU VA of the bottom-level structure this instance names.
    pub blas_gpu_va: u64,
}

/// A top-level acceleration-structure plan.
#[derive(Clone, Debug, PartialEq)]
pub struct TopLevelPlan {
    /// The instances to build. An empty list is
    /// `acceleration-instances-empty`: the port has no prebook shell, so a
    /// top-level block with nothing to build is a shape nothing can fill.
    pub instances: Vec<InstancePlan>,
    /// D3D12 build flags; update is refused, `ALLOW_COMPACTION` is accepted for
    /// a source that may be compacted.
    pub build_flags: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAGS,
}

impl TopLevelPlan {
    /// A top-level plan with the given instances and no extra build flags.
    pub fn new(instances: Vec<InstancePlan>) -> Self {
        Self {
            instances,
            build_flags: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_NONE,
        }
    }

    /// Checks the plan before the host is asked for anything.
    pub fn check(&self) -> Result<()> {
        // There is no shell and no `build_with`: a top-level block with no
        // instances is a structure no producer can fill, so the
        // backend refuses the shape by name before a resource exists.
        if self.instances.is_empty() {
            return Err(refusal("acceleration-instances-empty"));
        }
        if self.instances.len() > u32::MAX as usize {
            return Err(refusal("geometry-size"));
        }
        check_build_flags(self.build_flags)?;
        for instance in &self.instances {
            if instance.blas_gpu_va == 0 {
                return Err(refusal("geometry-buffer-null"));
            }
            if instance.instance_id > INSTANCE_FIELD_MAX {
                return Err(refusal("instance-id-range"));
            }
            if instance.contribution_to_hit_group_index > INSTANCE_FIELD_MAX {
                return Err(refusal("instance-contribution-range"));
            }
        }
        Ok(())
    }
}
