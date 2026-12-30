use super::BUILD_FLAG_MASK;
use super::refusal::refusal;
use crate::error::Result;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_NONE,
    D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_PERFORM_UPDATE,
    D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_PREFER_FAST_BUILD,
    D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_PREFER_FAST_TRACE,
    D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAGS,
    D3D12_RAYTRACING_GEOMETRY_FLAG_NO_DUPLICATE_ANYHIT_INVOCATION,
    D3D12_RAYTRACING_GEOMETRY_FLAG_OPAQUE, D3D12_RAYTRACING_GEOMETRY_FLAGS,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_FORMAT_R16_UINT, DXGI_FORMAT_R32_UINT};

/// The engine geometry kind word, decoded once at the adapter.
///
/// `0` is triangles and `1` is AABBs (proven in title use by the old host BVH
/// path). Any other word is the named refusal `geometry-type-unported`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GeometryKind {
    /// Triangle geometry.
    Triangles,
    /// Procedural AABB geometry.
    Aabbs,
}

/// Geometry flags, as the plan names them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GeometryFlags {
    /// The geometry is opaque.
    pub opaque: bool,
    /// Do not invoke the any-hit shader more than once per primitive.
    pub no_duplicate_any_hit: bool,
}

impl GeometryFlags {
    /// The D3D12 geometry flags these booleans name.
    pub const fn dxr(self) -> D3D12_RAYTRACING_GEOMETRY_FLAGS {
        let mut bits = 0i32;
        if self.opaque {
            bits |= D3D12_RAYTRACING_GEOMETRY_FLAG_OPAQUE.0;
        }
        if self.no_duplicate_any_hit {
            bits |= D3D12_RAYTRACING_GEOMETRY_FLAG_NO_DUPLICATE_ANYHIT_INVOCATION.0;
        }
        D3D12_RAYTRACING_GEOMETRY_FLAGS(bits)
    }
}

/// The optional index buffer of a triangle geometry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IndexBufferPlan {
    /// Index buffer GPU VA.
    pub buffer: u64,
    /// `DXGI_FORMAT_R16_UINT` or `DXGI_FORMAT_R32_UINT`.
    pub format: DXGI_FORMAT,
    /// Index count; at least three must name triangles.
    pub count: u32,
}

/// Triangle geometry: vertex buffer facts, optional index buffer, optional
/// transform and geometry flags.
#[derive(Clone, Debug, PartialEq)]
pub struct TrianglesPlan {
    /// Vertex buffer GPU VA.
    pub vertex_buffer: u64,
    /// Vertex stride in bytes.
    pub vertex_stride: u64,
    /// Vertex count.
    pub vertex_count: u32,
    /// One of the D3D12 DXR vertex formats (see `vertex_format_info`).
    pub vertex_format: DXGI_FORMAT,
    /// Optional index buffer; absent for non-indexed triangles.
    pub index: Option<IndexBufferPlan>,
    /// Optional 3x4 row-major transform (12 floats); uploaded to GPU memory by
    /// this module.
    pub transform: Option<[f32; 12]>,
    /// Geometry flags.
    pub flags: GeometryFlags,
}

/// AABB geometry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AabbsPlan {
    /// AABB buffer GPU VA.
    pub buffer: u64,
    /// AABB stride in bytes; at least 24 (six 32-bit floats).
    pub stride: u64,
    /// AABB count.
    pub count: u64,
    /// Geometry flags.
    pub flags: GeometryFlags,
}

/// One bottom-level geometry.
#[derive(Clone, Debug, PartialEq)]
pub enum GeometryPlan {
    /// Triangle geometry.
    Triangles(TrianglesPlan),
    /// Procedural AABB geometry.
    Aabbs(AabbsPlan),
}

/// A bottom-level acceleration-structure plan.
#[derive(Clone, Debug, PartialEq)]
pub struct BottomLevelPlan {
    /// The geometries to build; at least one.
    pub geometries: Vec<GeometryPlan>,
    /// D3D12 build flags (`PREFER_FAST_TRACE` / `PREFER_FAST_BUILD` /
    /// `ALLOW_UPDATE` / `MINIMIZE_MEMORY` / `ALLOW_COMPACTION`); update is
    /// refused, `ALLOW_COMPACTION` is accepted for a source that may be
    /// compacted.
    pub build_flags: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAGS,
}

impl BottomLevelPlan {
    /// A bottom-level plan with the given geometries and no extra build flags.
    pub fn new(geometries: Vec<GeometryPlan>) -> Self {
        Self {
            geometries,
            build_flags: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_NONE,
        }
    }

    /// Checks the plan before the host is asked for anything.
    pub fn check(&self) -> Result<()> {
        if self.geometries.is_empty() {
            return Err(refusal("geometry-empty"));
        }
        if self.geometries.len() > u32::MAX as usize {
            return Err(refusal("geometry-size"));
        }
        check_build_flags(self.build_flags)?;
        for geometry in &self.geometries {
            match geometry {
                GeometryPlan::Triangles(triangles) => check_triangles(triangles)?,
                GeometryPlan::Aabbs(aabbs) => check_aabbs(aabbs)?,
            }
        }
        Ok(())
    }
}

pub(super) fn check_build_flags(
    flags: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAGS,
) -> Result<()> {
    let bits = flags.0 as u32;
    if bits & D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_PERFORM_UPDATE.0 as u32 != 0 {
        return Err(refusal("acceleration-update-unported"));
    }
    if bits & !BUILD_FLAG_MASK != 0 {
        return Err(refusal("acceleration-build-flags"));
    }
    let trace =
        bits & D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_PREFER_FAST_TRACE.0 as u32 != 0;
    let build =
        bits & D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_PREFER_FAST_BUILD.0 as u32 != 0;
    if trace && build {
        return Err(refusal("acceleration-build-flags"));
    }
    Ok(())
}

/// The vertex format's `(element bytes, alignment bytes)`: the D3D12 DXR
/// vertex format list (tier 1.0 and 1.1). Start address and stride must be
/// aligned to the component size; a four-component format's fourth component
/// is ignored, so its minimum stride is three components.
///
/// The title's builder (`XboxBvhBuilder.dll`) accepts exactly these thirteen
/// formats and gives each a code in the spec's own order (R32G32_FLOAT is code
/// 0), so every one of them means the PC format.
pub(super) fn vertex_format_info(format: DXGI_FORMAT) -> Result<(u64, u64)> {
    match format.0 {
        16 => Ok((8, 4)),          // R32G32_FLOAT (z = 0)
        6 => Ok((12, 4)),          // R32G32B32_FLOAT
        34 | 37 | 35 => Ok((4, 2)), // R16G16_FLOAT / _SNORM / _UNORM
        10 | 13 | 11 => Ok((6, 2)), // R16G16B16A16_FLOAT / _SNORM / _UNORM
        24 => Ok((4, 4)),          // R10G10B10A2_UNORM
        28 | 31 => Ok((3, 1)),     // R8G8B8A8_UNORM / _SNORM
        49 | 51 => Ok((2, 1)),     // R8G8_UNORM / _SNORM
        _ => Err(refusal("geometry-format")),
    }
}

/// The index format's `(element bytes, alignment bytes)`.
pub(super) fn index_format_info(format: DXGI_FORMAT) -> Result<(u64, u64)> {
    match format {
        DXGI_FORMAT_R16_UINT => Ok((2, 2)),
        DXGI_FORMAT_R32_UINT => Ok((4, 4)),
        _ => Err(refusal("geometry-format")),
    }
}

/// A build address inside the engine's R3..R5 arena CPU allocation: an engine
/// CPU pointer handed over as a GPU VA (`descriptor::arena::cpu_offset`).
pub(super) fn check_not_arena_cpu(address: u64) -> Result<()> {
    if crate::descriptor::arena::cpu_offset(address).is_some() {
        return Err(refusal("acceleration-address-arena-cpu"));
    }
    // Diagnostics build: a build address in a destroyed resource or in
    // process memory stops; one in no booked range (a host-made decode
    // output or scratch) is only logged.
    #[cfg(feature = "diagnostics")]
    if address != 0
        && !crate::measure::va_check::is_live(address)
        && crate::measure::va_check::outside(address, "acceleration-build", false).is_some()
    {
        return Err(refusal(crate::measure::va_check::OUTSIDE_RESOURCE));
    }
    Ok(())
}

/// A build range that starts in the arena buffer but whose real length
/// (`bytes`, from the plan's count and stride) leaves it. The redirected
/// engine address step (`xdxr/arena_geometry`) can only check the first byte;
/// the length is known here.
pub(super) fn check_in_arena(address: u64, bytes: u64) -> Result<()> {
    if crate::descriptor::arena::gpu_overrun(address, bytes) {
        return Err(refusal("acceleration-geometry-range"));
    }
    Ok(())
}

/// A geometry with no primitive: an indexed geometry with zero indices, or a
/// non-indexed one with zero vertices. The DXR spec sets no minimum count
/// (`D3D12_RAYTRACING_GEOMETRY_TRIANGLES_DESC`: `IndexCount` "must be 0 if
/// IndexBuffer is NULL", no other bound; `AABBCount` none), so the device
/// builds it as a geometry that contributes nothing and keeps its index for
/// `GeometryIndex()`. The title passes its counts unfiltered from the mesh (no
/// zero test before them).
pub(super) fn triangles_are_empty(plan: &TrianglesPlan) -> bool {
    match &plan.index {
        Some(index) => index.count == 0,
        None => plan.vertex_count == 0,
    }
}

pub(super) fn check_triangles(plan: &TrianglesPlan) -> Result<()> {
    let (format_bytes, alignment) = vertex_format_info(plan.vertex_format)?;
    check_not_arena_cpu(plan.vertex_buffer)?;
    if plan.vertex_buffer == 0 {
        return Err(refusal("geometry-buffer-null"));
    }
    if plan.vertex_stride < format_bytes || plan.vertex_stride % alignment != 0 {
        return Err(refusal("geometry-stride"));
    }
    if plan.vertex_buffer % alignment != 0 {
        return Err(refusal("geometry-buffer-align"));
    }
    let empty = triangles_are_empty(plan);
    match &plan.index {
        Some(index) => {
            let (index_bytes, index_alignment) = index_format_info(index.format)?;
            if index.buffer == 0 {
                return Err(refusal("geometry-buffer-null"));
            }
            if index.buffer % index_alignment != 0 {
                return Err(refusal("geometry-buffer-align"));
            }
            check_not_arena_cpu(index.buffer)?;
            if !empty {
                // Fewer than one triangle, or indices naming no vertex.
                if index.count < 3 || plan.vertex_count == 0 {
                    return Err(refusal("geometry-empty"));
                }
                check_in_arena(index.buffer, u64::from(index.count) * index_bytes)?;
            }
        }
        None => {
            if !empty && plan.vertex_count < 3 {
                return Err(refusal("geometry-empty"));
            }
        }
    }
    // A geometry with no primitive reads no vertex: no range to check.
    if plan.vertex_count > 0 && !empty {
        let vertex_bytes = plan
            .vertex_stride
            .saturating_mul(u64::from(plan.vertex_count) - 1)
            .saturating_add(format_bytes);
        check_in_arena(plan.vertex_buffer, vertex_bytes)?;
    }
    Ok(())
}

pub(super) fn check_aabbs(plan: &AabbsPlan) -> Result<()> {
    if plan.buffer == 0 {
        return Err(refusal("geometry-buffer-null"));
    }
    // D3D12 requires the stride to be a multiple of
    // D3D12_RAYTRACING_AABB_BYTE_ALIGNMENT (8) and to hold one 24-byte box,
    // and an 8-byte aligned start address.
    if plan.stride < 24 || plan.stride % 8 != 0 {
        return Err(refusal("geometry-stride"));
    }
    if plan.buffer % 8 != 0 {
        return Err(refusal("geometry-buffer-align"));
    }
    check_not_arena_cpu(plan.buffer)?;
    // Zero boxes: an empty geometry (see `triangles_are_empty`), no range.
    if plan.count == 0 {
        return Ok(());
    }
    check_in_arena(plan.buffer, plan.stride.saturating_mul(plan.count - 1).saturating_add(24))
}
