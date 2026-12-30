use super::geometry::AabbsPlan;
use super::geometry::BottomLevelPlan;
use super::geometry::GeometryFlags;
use super::geometry::GeometryPlan;
use super::geometry::IndexBufferPlan;
use super::geometry::TrianglesPlan;
use super::instance::InstanceFlags;
use super::instance::InstancePlan;
use super::instance::TopLevelPlan;
use super::refusal::refusal;
use crate::error::Result;
use enginehook_contract::accel::{
    AccelBuildFacts, AccelGeometry, AccelInstance, AccelPayload, plan_facts_ok,
};
use windows::Win32::Graphics::Direct3D12::D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAGS;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;

/// The acceleration-structure plan the adapter decoded: bottom or top level.
#[derive(Clone, Debug, PartialEq)]
pub enum AccelerationPlan {
    /// Bottom-level geometry acceleration structure (BLAS).
    BottomLevel(BottomLevelPlan),
    /// Top-level instance acceleration structure (TLAS).
    TopLevel(TopLevelPlan),
}

impl AccelerationPlan {
    /// The plan's stable name, lowercase with hyphens.
    pub const fn name(&self) -> &'static str {
        match self {
            AccelerationPlan::BottomLevel(_) => "bottom-level",
            AccelerationPlan::TopLevel(_) => "top-level",
        }
    }

    /// Checks the plan before the host is asked for anything.
    pub fn check(&self) -> Result<()> {
        match self {
            AccelerationPlan::BottomLevel(plan) => plan.check(),
            AccelerationPlan::TopLevel(plan) => plan.check(),
        }
    }
}

/// Converts the portable acceleration plan and its decoded payload into the
/// host plan this module creates.
///
/// The portable side (`AccelPlan`, `AccelBuildFacts` and `AccelPayload` of the contract) is plain
/// data the adapter filled once: the block's level, bytes, build flags and
/// update scratch, plus its geometries or instances with host GPU VAs and
/// numeric formats. Nothing here reads an engine record, a console address or a
/// byte buffer: the plan vocabulary is complete before the call.
///
/// A payload whose level disagrees with the plan is the named
/// `acceleration-plan-kind` refusal; the plan checks of
/// [`BottomLevelPlan::check`] / [`TopLevelPlan::check`] then run at
/// [`super::structure::Acceleration::create`], so an invalid geometry or instance is refused by
/// its own name before a resource exists.
pub fn plan_for(
    plan: enginehook_contract::plan::AccelPlan,
    facts: AccelBuildFacts,
    payload: &AccelPayload,
) -> Result<AccelerationPlan> {
    if !payload.agrees_with(plan) {
        return Err(refusal("acceleration-plan-kind"));
    }
    // The plan's own host facts: booked bytes, and update scratch only with the
    // update bit. A payload cannot prove these, so they are checked here rather
    // than assumed from the caller.
    if !plan_facts_ok(plan, facts) {
        return Err(refusal("acceleration-plan-facts"));
    }
    let build_flags = D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAGS(facts.flags as i32);
    match payload {
        AccelPayload::BottomLevel(geometries) => {
            Ok(AccelerationPlan::BottomLevel(BottomLevelPlan {
                geometries: geometries.iter().map(geometry_plan).collect(),
                build_flags,
            }))
        }
        AccelPayload::TopLevel(instances) => Ok(AccelerationPlan::TopLevel(TopLevelPlan {
            instances: instances.iter().map(instance_plan).collect(),
            build_flags,
        })),
    }
}

/// One portable geometry as its host plan. The numeric format value is the
/// PC API's own; the plan's checks decide whether the host accepts it.
pub(super) fn geometry_plan(geometry: &AccelGeometry) -> GeometryPlan {
    match geometry {
        AccelGeometry::Triangles(triangles) => GeometryPlan::Triangles(TrianglesPlan {
            vertex_buffer: triangles.vertex_buffer,
            vertex_stride: triangles.vertex_stride,
            vertex_count: triangles.vertex_count,
            vertex_format: DXGI_FORMAT(triangles.vertex_format as i32),
            index: triangles.index.map(|index| IndexBufferPlan {
                buffer: index.buffer,
                format: DXGI_FORMAT(index.format as i32),
                count: index.count,
            }),
            transform: triangles.transform,
            flags: GeometryFlags {
                opaque: triangles.flags.opaque,
                no_duplicate_any_hit: triangles.flags.no_duplicate_any_hit,
            },
        }),
        AccelGeometry::Aabbs(aabbs) => GeometryPlan::Aabbs(AabbsPlan {
            buffer: aabbs.buffer,
            stride: aabbs.stride,
            count: aabbs.count,
            flags: GeometryFlags {
                opaque: aabbs.flags.opaque,
                no_duplicate_any_hit: aabbs.flags.no_duplicate_any_hit,
            },
        }),
    }
}

/// One portable instance as its host plan.
pub(super) fn instance_plan(instance: &AccelInstance) -> InstancePlan {
    InstancePlan {
        transform: instance.transform,
        instance_id: instance.instance_id,
        instance_mask: instance.instance_mask,
        contribution_to_hit_group_index: instance.contribution_to_hit_group_index,
        flags: InstanceFlags {
            triangle_cull_disable: instance.triangle_cull_disable,
            force_opaque: instance.force_opaque,
        },
        blas_gpu_va: instance.blas_gpu_va,
    }
}
