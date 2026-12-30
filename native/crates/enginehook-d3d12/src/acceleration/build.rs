use windows::Win32::Graphics::Direct3D12::{
    D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS,
    D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS_0, D3D12_ELEMENTS_LAYOUT_ARRAY,
    D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAGS,
    D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_BOTTOM_LEVEL,
    D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_TOP_LEVEL, D3D12_RAYTRACING_GEOMETRY_DESC,
};

/// Why this structure cannot record a build, or `None` when it can.
///
/// A copy destination is written by `CopyRaytracingAccelerationStructure` and
/// has no inputs, scratch or prebuild of its own, so a build on it is the named
/// refusal rather than an empty structure.
pub(super) fn build_refusal(kind: &Kind) -> Option<&'static str> {
    match kind {
        Kind::CopyDestination => Some("acceleration-copy-destination-build"),
        Kind::BottomLevel(_) | Kind::TopLevel { .. } => None,
    }
}

/// The D3D12 inputs a built plan names: geometry descriptors for a BLAS,
/// instance descriptors for a TLAS, or nothing for a copy destination.
pub(super) enum Kind {
    BottomLevel(Vec<D3D12_RAYTRACING_GEOMETRY_DESC>),
    TopLevel {
        instances: u32,
        instance_descs: u64,
    },
    /// A committed structure only a copy writes. It is never built: no inputs,
    /// no scratch and no upload exist for it, and `build` refuses it by name.
    CopyDestination,
}

impl Kind {
    pub(super) fn inputs(
        &self,
        flags: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAGS,
    ) -> D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS {
        match self {
            Kind::BottomLevel(geometries) => D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS {
                Type: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_BOTTOM_LEVEL,
                Flags: flags,
                NumDescs: geometries.len() as u32,
                DescsLayout: D3D12_ELEMENTS_LAYOUT_ARRAY,
                Anonymous: D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS_0 {
                    pGeometryDescs: geometries.as_ptr(),
                },
            },
            Kind::CopyDestination => {
                // Unreachable through `build` (it refuses first); a copy
                // destination has no build inputs at all, so this is the empty
                // shape rather than a fabricated one.
                D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS::default()
            }
            Kind::TopLevel {
                instances,
                instance_descs,
            } => D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS {
                Type: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_TOP_LEVEL,
                Flags: flags,
                NumDescs: *instances,
                DescsLayout: D3D12_ELEMENTS_LAYOUT_ARRAY,
                Anonymous: D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS_0 {
                    InstanceDescs: *instance_descs,
                },
            },
        }
    }
}
