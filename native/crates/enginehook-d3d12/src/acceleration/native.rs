//! Native builds into title-allocated structures.
//!
//! The seam (`enginehook-adapter::xdxr`) decodes the engine's build records
//! once into [`AccelBuild`] / [`AccelInputs`]; this file turns them into the
//! D3D12 descriptors and records `BuildRaytracingAccelerationStructure` /
//! `CopyRaytracingAccelerationStructure` on the title's own list, or asks the
//! device for the prebuild sizes. Destination, source and scratch are the
//! title's own GPU VAs (the `create/bvh-memory` arena and nodes, the title's
//! scratch buffer): nothing is created, owned or looked up here.
//!
//! Geometry descriptors are written into one reusable [`NativeDescs`] buffer
//! the caller keeps per thread, so a build allocates nothing once warm.

use super::{BUILD_FLAG_MASK, TRANSFORM_BYTES};
use super::copy::CopyMode;
use super::geometry::{check_aabbs, check_triangles};
use super::plan::geometry_plan;
use super::refusal::refusal;
use crate::error::Result;
use enginehook_contract::accel::{
    ACCEL_FLAG_ALLOW_COMPACTION, ACCEL_FLAG_ALLOW_UPDATE, ACCEL_FLAG_PERFORM_UPDATE, ACCEL_FLAG_PREFER_FAST_BUILD,
    ACCEL_FLAG_PREFER_FAST_TRACE, AccelBuild, AccelGeometry, AccelInputs, AccelPrebuild,
};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC,
    D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS,
    D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS_0, D3D12_ELEMENTS_LAYOUT_ARRAY,
    D3D12_GPU_VIRTUAL_ADDRESS_AND_STRIDE, D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAGS,
    D3D12_RAYTRACING_ACCELERATION_STRUCTURE_POSTBUILD_INFO_COMPACTED_SIZE,
    D3D12_RAYTRACING_ACCELERATION_STRUCTURE_POSTBUILD_INFO_DESC,
    D3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO,
    D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_BOTTOM_LEVEL,
    D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_TOP_LEVEL, D3D12_RAYTRACING_GEOMETRY_AABBS_DESC,
    D3D12_RAYTRACING_GEOMETRY_DESC, D3D12_RAYTRACING_GEOMETRY_DESC_0,
    D3D12_RAYTRACING_GEOMETRY_TRIANGLES_DESC,
    D3D12_RAYTRACING_GEOMETRY_TYPE_PROCEDURAL_PRIMITIVE_AABBS,
    D3D12_RAYTRACING_GEOMETRY_TYPE_TRIANGLES, ID3D12Device5, ID3D12GraphicsCommandList4,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_FORMAT_UNKNOWN};

/// `D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BYTE_ALIGNMENT`: destination,
/// source and scratch addresses.
pub const AS_ALIGNMENT: u64 = 256;
/// `D3D12_RAYTRACING_INSTANCE_DESCS_BYTE_ALIGNMENT`.
pub const INSTANCE_DESCS_ALIGNMENT: u64 = 16;
/// `D3D12_RAYTRACING_TRANSFORM3X4_BYTE_ALIGNMENT`.
pub const TRANSFORM_ALIGNMENT: u64 = 16;
/// The DXR spec's alignment of a `COMPACTED_SIZE` postbuild destination (the
/// answer is one `u64`).
pub const POSTBUILD_ALIGNMENT: u64 = 8;

/// Where a build's 3x4 geometry transforms go: GPU-readable memory that stays
/// unchanged until the GPU finished the recorded build (the console list's
/// allocator data, `console::allocator_data`). Answers the GPU address.
pub trait TransformPlace {
    /// Places the 48 bytes of `matrix` at a [`TRANSFORM_ALIGNMENT`]-aligned
    /// GPU address.
    fn place(&mut self, matrix: &[u8; TRANSFORM_BYTES]) -> Result<u64>;
}

/// A build with no place for transforms: a geometry that has one is
/// `acceleration-transform-unplaced`.
pub struct NoTransforms;

impl TransformPlace for NoTransforms {
    fn place(&mut self, _matrix: &[u8; TRANSFORM_BYTES]) -> Result<u64> {
        Err(refusal("acceleration-transform-unplaced"))
    }
}

/// A 3x4 transform the host holds, at the D3D12 transform alignment.
#[derive(Clone, Copy)]
#[repr(C, align(16))]
struct HostTransform([f32; 12]);

/// The reusable geometry-descriptor buffer of one recording thread.
#[derive(Default)]
pub struct NativeDescs {
    geometries: Vec<D3D12_RAYTRACING_GEOMETRY_DESC>,
    /// The prebuild's transforms: the matrices whose (never dereferenced)
    /// address marks a geometry as transformed.
    transforms: Vec<HostTransform>,
}

impl NativeDescs {
    /// An empty buffer; it grows to the largest geometry count seen.
    pub const fn new() -> Self {
        Self {
            geometries: Vec::new(),
            transforms: Vec::new(),
        }
    }

    /// The D3D12 inputs for `inputs` and `flags`, with the geometry
    /// descriptors written into this buffer (valid until the next call).
    ///
    /// `place` is `Some` when the inputs feed a build, which reads the
    /// instance array and the transforms; a prebuild answer depends on the
    /// count only (D3D12 raytracing spec, `GetRaytracingAccelerationStructure
    /// PrebuildInfo`: the implementation "may not inspect/dereference any GPU
    /// virtual addresses, other than to check to see if a pointer is NULL or
    /// not, such as the optional Transform in
    /// D3D12_RAYTRACING_GEOMETRY_TRIANGLES_DESC"), so there the instance
    /// address is given as 0 and a transform as the address of the matrix
    /// this buffer holds: non-null, aligned, never read by the device.
    pub(super) fn inputs(
        &mut self,
        inputs: &AccelInputs<'_>,
        flags: u32,
        mut place: Option<&mut dyn TransformPlace>,
    ) -> Result<D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS> {
        let build = place.is_some();
        check_flags(flags)?;
        let flags = D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAGS(crate::gpu_build::build_flags(flags) as i32);
        match *inputs {
            AccelInputs::BottomLevel(geometries) => {
                let count =
                    u32::try_from(geometries.len()).map_err(|_| refusal("geometry-size"))?;
                self.geometries.clear();
                self.transforms.clear();
                if place.is_none() {
                    // Filled before any address is taken: never reallocated
                    // below.
                    for geometry in geometries {
                        if let AccelGeometry::Triangles(t) = geometry
                            && let Some(matrix) = t.transform
                        {
                            self.transforms.push(HostTransform(matrix));
                        }
                    }
                }
                let mut held = 0;
                for geometry in geometries {
                    let transform = match geometry {
                        AccelGeometry::Triangles(t) => match (t.transform, place.as_deref_mut()) {
                            (None, _) => 0,
                            (Some(matrix), Some(place)) => placed_transform(place, &matrix)?,
                            (Some(_), None) => {
                                held += 1;
                                &self.transforms[held - 1] as *const HostTransform as u64
                            }
                        },
                        AccelGeometry::Aabbs(_) => 0,
                    };
                    self.geometries.push(native_geometry(geometry, transform)?);
                }
                Ok(D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS {
                    Type: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_BOTTOM_LEVEL,
                    Flags: flags,
                    NumDescs: count,
                    DescsLayout: D3D12_ELEMENTS_LAYOUT_ARRAY,
                    Anonymous: D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS_0 {
                        pGeometryDescs: self.geometries.as_ptr(),
                    },
                })
            }
            AccelInputs::TopLevel {
                instance_descs,
                count,
            } => {
                if build
                    && count > 0
                    && (instance_descs == 0 || instance_descs % INSTANCE_DESCS_ALIGNMENT != 0)
                {
                    return Err(refusal("acceleration-instances-address"));
                }
                if build {
                    super::geometry::check_not_arena_cpu(instance_descs)?;
                    // Diagnostics build: the bottom-level addresses the
                    // title's CPU wrote into the descriptors.
                    #[cfg(feature = "diagnostics")]
                    if crate::measure::va_check::dead_instance(instance_descs, count).is_some() {
                        return Err(refusal(crate::measure::va_check::OUTSIDE_RESOURCE));
                    }
                }
                let instance_descs = if build { instance_descs } else { 0 };
                Ok(D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS {
                    Type: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_TOP_LEVEL,
                    Flags: flags,
                    NumDescs: count,
                    DescsLayout: D3D12_ELEMENTS_LAYOUT_ARRAY,
                    Anonymous: D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS_0 {
                        InstanceDescs: instance_descs,
                    },
                })
            }
        }
    }

    /// The device's prebuild answer for `inputs` built with `flags`.
    ///
    /// A zero result size is `acceleration-prebuild-null`: the title would
    /// size its structure from it.
    pub fn prebuild(
        &mut self,
        device: &ID3D12Device5,
        inputs: &AccelInputs<'_>,
        flags: u32,
    ) -> Result<AccelPrebuild> {
        let desc = self.inputs(inputs, flags, None)?;
        let mut info = D3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO::default();
        // SAFETY: `desc` points into `self.geometries`, alive for the call.
        unsafe { device.GetRaytracingAccelerationStructurePrebuildInfo(&desc, &mut info) };
        if info.ResultDataMaxSizeInBytes == 0 {
            return Err(refusal("acceleration-prebuild-null"));
        }
        Ok(AccelPrebuild {
            result: info.ResultDataMaxSizeInBytes,
            scratch: info.ScratchDataSizeInBytes,
            update_scratch: info.UpdateScratchDataSizeInBytes,
        })
    }

    /// The D3D12 build descriptor of `build` (checked); its inputs point into
    /// this buffer until the next call. A geometry with a transform is
    /// `acceleration-transform-unplaced` ([`Self::build_desc_placed`]).
    pub fn build_desc(
        &mut self,
        build: &AccelBuild<'_>,
    ) -> Result<D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC> {
        self.build_desc_placed(build, &mut NoTransforms)
    }

    /// [`Self::build_desc`] with every geometry transform copied once to
    /// `place`, whose GPU address the descriptor names.
    pub fn build_desc_placed(
        &mut self,
        build: &AccelBuild<'_>,
        place: &mut dyn TransformPlace,
    ) -> Result<D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC> {
        check_build(build)?;
        Ok(D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC {
            DestAccelerationStructureData: build.dest,
            Inputs: self.inputs(&build.inputs, build.flags, Some(place))?,
            SourceAccelerationStructureData: build.source,
            ScratchAccelerationStructureData: build.scratch,
        })
    }

    /// Records `build` on `list`.
    pub fn record_build(
        &mut self,
        list: &ID3D12GraphicsCommandList4,
        build: &AccelBuild<'_>,
    ) -> Result<()> {
        self.record_build_placed(list, build, &mut NoTransforms)
    }

    /// [`Self::record_build`] with the geometry transforms in `place`.
    pub fn record_build_placed(
        &mut self,
        list: &ID3D12GraphicsCommandList4,
        build: &AccelBuild<'_>,
        place: &mut dyn TransformPlace,
    ) -> Result<()> {
        // Checked before any transform is placed.
        let postbuild = postbuild_desc(build)?;
        let desc = self.build_desc_placed(build, place)?;
        // SAFETY: `desc`, the geometry descriptors it names and `postbuild`
        // live for the call; D3D12 copies them while recording.
        unsafe {
            list.BuildRaytracingAccelerationStructure(&desc, postbuild.as_ref().map(std::slice::from_ref))
        };
        Ok(())
    }
}

/// Records a structure-to-structure copy on `list`. Both addresses are
/// 256-byte aligned, non-zero and distinct.
pub fn record_copy(
    list: &ID3D12GraphicsCommandList4,
    dest: u64,
    source: u64,
    mode: CopyMode,
) -> Result<()> {
    check_copy_addresses(dest, source)?;
    // SAFETY: plain values; D3D12 records the copy.
    unsafe { list.CopyRaytracingAccelerationStructure(dest, source, mode.d3d12()) };
    Ok(())
}

/// The address rules of a copy: `acceleration-copy-buffer-null`,
/// `acceleration-copy-align`, `acceleration-copy-same-resource`,
/// `acceleration-address-arena-cpu`.
pub fn check_copy_addresses(dest: u64, source: u64) -> Result<()> {
    if dest == 0 || source == 0 {
        return Err(refusal("acceleration-copy-buffer-null"));
    }
    if dest % AS_ALIGNMENT != 0 || source % AS_ALIGNMENT != 0 {
        return Err(refusal("acceleration-copy-align"));
    }
    if dest == source {
        return Err(refusal("acceleration-copy-same-resource"));
    }
    for address in [dest, source] {
        super::geometry::check_not_arena_cpu(address)?;
    }
    Ok(())
}

/// The build-level rules: aligned destination and scratch, and
/// `PERFORM_UPDATE` exactly when a source is named, only on a structure built
/// with `ALLOW_UPDATE`.
pub fn check_build(build: &AccelBuild<'_>) -> Result<()> {
    if build.dest == 0 || build.dest % AS_ALIGNMENT != 0 {
        return Err(refusal("acceleration-dest-address"));
    }
    if build.scratch == 0 || build.scratch % AS_ALIGNMENT != 0 {
        return Err(refusal("acceleration-scratch-address"));
    }
    let update = build.flags & ACCEL_FLAG_PERFORM_UPDATE != 0;
    if update != (build.source != 0) {
        return Err(refusal("acceleration-update-source"));
    }
    if update && (build.flags & ACCEL_FLAG_ALLOW_UPDATE == 0 || build.source % AS_ALIGNMENT != 0) {
        return Err(refusal("acceleration-update-source"));
    }
    for address in [build.dest, build.scratch, build.source] {
        super::geometry::check_not_arena_cpu(address)?;
    }
    Ok(())
}

/// The build's one postbuild descriptor: `COMPACTED_SIZE` into
/// `build.compacted_size`, which D3D12 writes as one `u64` after the build.
/// The destination is non-zero and [`POSTBUILD_ALIGNMENT`]-aligned
/// (`acceleration-postbuild-address`), no engine CPU pointer
/// (`acceleration-address-arena-cpu`), and the build allows compaction
/// (`acceleration-postbuild-compaction`: the DXR spec defines the compacted
/// size only for an `ALLOW_COMPACTION` build).
pub fn postbuild_desc(
    build: &AccelBuild<'_>,
) -> Result<Option<D3D12_RAYTRACING_ACCELERATION_STRUCTURE_POSTBUILD_INFO_DESC>> {
    let Some(dest) = build.compacted_size else {
        return Ok(None);
    };
    if dest == 0 || dest % POSTBUILD_ALIGNMENT != 0 {
        return Err(refusal("acceleration-postbuild-address"));
    }
    if build.flags & ACCEL_FLAG_ALLOW_COMPACTION == 0 {
        return Err(refusal("acceleration-postbuild-compaction"));
    }
    super::geometry::check_not_arena_cpu(dest)?;
    Ok(Some(D3D12_RAYTRACING_ACCELERATION_STRUCTURE_POSTBUILD_INFO_DESC {
        DestBuffer: dest,
        InfoType: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_POSTBUILD_INFO_COMPACTED_SIZE,
    }))
}

/// Known PC bits only, and never both trace and build preferences.
fn check_flags(flags: u32) -> Result<()> {
    if flags & !BUILD_FLAG_MASK != 0 {
        return Err(refusal("acceleration-build-flags"));
    }
    if flags & ACCEL_FLAG_PREFER_FAST_TRACE != 0 && flags & ACCEL_FLAG_PREFER_FAST_BUILD != 0 {
        return Err(refusal("acceleration-build-flags"));
    }
    Ok(())
}

/// The GPU address `place` answers for `matrix`: non-null and aligned to
/// [`TRANSFORM_ALIGNMENT`], else `acceleration-transform-address`.
fn placed_transform(place: &mut dyn TransformPlace, matrix: &[f32; 12]) -> Result<u64> {
    let mut bytes = [0u8; TRANSFORM_BYTES];
    for (out, value) in bytes.chunks_exact_mut(4).zip(matrix) {
        out.copy_from_slice(&value.to_le_bytes());
    }
    let address = place.place(&bytes)?;
    if address == 0 || address % TRANSFORM_ALIGNMENT != 0 {
        return Err(refusal("acceleration-transform-address"));
    }
    Ok(address)
}

/// One checked portable geometry as its D3D12 descriptor; `transform` is the
/// address of its 3x4 matrix (0: none).
fn native_geometry(
    geometry: &AccelGeometry,
    transform: u64,
) -> Result<D3D12_RAYTRACING_GEOMETRY_DESC> {
    match geometry {
        AccelGeometry::Triangles(triangles) => {
            // A source still to decode names no native buffer yet: only the
            // decode pass (`super::decode`) clears it, after placing the output.
            if triangles.decode != enginehook_contract::accel::AccelDecode::default() {
                return Err(refusal("acceleration-decode-pending"));
            }
            if let super::geometry::GeometryPlan::Triangles(plan) = geometry_plan(geometry) {
                check_triangles(&plan)?;
            }
            let (index_format, index_count, index_buffer) = match triangles.index {
                Some(index) => (DXGI_FORMAT(index.format as i32), index.count, index.buffer),
                None => (DXGI_FORMAT_UNKNOWN, 0, 0),
            };
            Ok(D3D12_RAYTRACING_GEOMETRY_DESC {
                Type: D3D12_RAYTRACING_GEOMETRY_TYPE_TRIANGLES,
                Flags: triangles_flags(triangles.flags),
                Anonymous: D3D12_RAYTRACING_GEOMETRY_DESC_0 {
                    Triangles: D3D12_RAYTRACING_GEOMETRY_TRIANGLES_DESC {
                        Transform3x4: transform,
                        IndexFormat: index_format,
                        VertexFormat: DXGI_FORMAT(triangles.vertex_format as i32),
                        IndexCount: index_count,
                        VertexCount: triangles.vertex_count,
                        IndexBuffer: index_buffer,
                        VertexBuffer: D3D12_GPU_VIRTUAL_ADDRESS_AND_STRIDE {
                            StartAddress: triangles.vertex_buffer,
                            StrideInBytes: triangles.vertex_stride,
                        },
                    },
                },
            })
        }
        AccelGeometry::Aabbs(aabbs) => {
            if let super::geometry::GeometryPlan::Aabbs(plan) = geometry_plan(geometry) {
                check_aabbs(&plan)?;
            }
            Ok(D3D12_RAYTRACING_GEOMETRY_DESC {
                Type: D3D12_RAYTRACING_GEOMETRY_TYPE_PROCEDURAL_PRIMITIVE_AABBS,
                Flags: triangles_flags(aabbs.flags),
                Anonymous: D3D12_RAYTRACING_GEOMETRY_DESC_0 {
                    AABBs: D3D12_RAYTRACING_GEOMETRY_AABBS_DESC {
                        AABBCount: aabbs.count,
                        AABBs: D3D12_GPU_VIRTUAL_ADDRESS_AND_STRIDE {
                            StartAddress: aabbs.buffer,
                            StrideInBytes: aabbs.stride,
                        },
                    },
                },
            })
        }
    }
}

fn triangles_flags(
    flags: enginehook_contract::accel::AccelGeometryFlags,
) -> windows::Win32::Graphics::Direct3D12::D3D12_RAYTRACING_GEOMETRY_FLAGS {
    super::geometry::GeometryFlags {
        opaque: flags.opaque,
        no_duplicate_any_hit: flags.no_duplicate_any_hit,
    }
    .dxr()
}
