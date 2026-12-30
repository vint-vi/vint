//! The portable acceleration build inputs: the geometry or instance facts a host
//! needs to create a TLAS/BLAS block, carried as plain data.
//!
//! `AccelPlan` (`plan.rs`) is the block's storage (kind and size). It is
//! `Copy`, so it cannot carry a variable number of geometries or instances.
//! The payload below is that variable part, together with [`AccelBuildFacts`]:
//! the adapter decodes the engine record once into them and the backend turns
//! them into its own host build plan. The core never learns a D3D12 or engine type: formats and strides are
//! numbers the adapter already decoded, and the backend decides what they mean.
//!
//! Every address here is a host D3D12 GPU virtual address the adapter resolved
//! through the book. A console address, a title page or an engine record never
//! crosses into this type.

use crate::plan::{AccelKind, AccelPlan};

/// One triangle geometry of a bottom-level structure.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AccelTriangles {
    /// Vertex buffer GPU VA.
    pub vertex_buffer: u64,
    /// Vertex stride in bytes.
    pub vertex_stride: u64,
    /// Vertex count.
    pub vertex_count: u32,
    /// The vertex format, as the PC API's own numeric value.
    pub vertex_format: u32,
    /// Optional index buffer; absent for a non-indexed geometry.
    pub index: Option<AccelIndex>,
    /// Optional 3x4 row-major transform (12 floats).
    pub transform: Option<[f32; 12]>,
    /// Geometry flags.
    pub flags: AccelGeometryFlags,
    /// The sources the build decodes on the GPU first; when one is present
    /// the matching buffer address above is 0 until the decode pass places
    /// its output (the backend refuses a build whose decode is pending).
    pub decode: AccelDecode,
}

/// A geometry source the PC build cannot read as is, decoded on the GPU
/// right before the build exactly as the console builder's own load pass
/// (`XboxBvhBuilder.dll` `LoadTriangles`) reads it. The decoded geometry is
/// the plan's own shape: `R32G32B32_FLOAT` positions (stride 12,
/// `vertex_count` of them) and `R16_UINT` indices (`index.count` of them).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AccelDecode {
    /// Quantized 24/24/16-bit positions.
    pub positions: Option<AccelQuantized>,
    /// Meshlet-packed triangle indices.
    pub indices: Option<AccelPacked>,
}

/// Quantized positions: two dwords per vertex at `vertices + i * stride`,
/// their bias, axis order and scale in the 128-byte block at `header`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AccelQuantized {
    /// GPU VA of vertex 0 (4-byte aligned).
    pub vertices: u64,
    /// The source stride in bytes (a multiple of 4, at least 8).
    pub stride: u32,
    /// GPU VA of the header block (`vertices - 128`).
    pub header: u64,
}

/// Meshlet-packed indices: the packed buffer at `buffer` (4-byte aligned)
/// holds `index.count / 3` triangles.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AccelPacked {
    /// GPU VA of the packed buffer's 12-byte header.
    pub buffer: u64,
    /// Swap each triangle's first and third index (the title's winding flag).
    pub flip: bool,
}

/// The optional index buffer of a triangle geometry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AccelIndex {
    /// Index buffer GPU VA.
    pub buffer: u64,
    /// The index format, as the PC API's own numeric value.
    pub format: u32,
    /// Index count.
    pub count: u32,
}

/// One procedural AABB geometry of a bottom-level structure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AccelAabbs {
    /// AABB buffer GPU VA.
    pub buffer: u64,
    /// AABB stride in bytes.
    pub stride: u64,
    /// AABB count.
    pub count: u64,
    /// Geometry flags.
    pub flags: AccelGeometryFlags,
}

/// The geometry flags a decoded geometry carries.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AccelGeometryFlags {
    /// The geometry is opaque.
    pub opaque: bool,
    /// Invoke the any-hit shader at most once per primitive.
    pub no_duplicate_any_hit: bool,
}

/// One bottom-level geometry.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum AccelGeometry {
    /// Triangle geometry.
    Triangles(AccelTriangles),
    /// Procedural AABB geometry.
    Aabbs(AccelAabbs),
}

/// One top-level instance.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AccelInstance {
    /// The 3x4 row-major instance transform (12 floats).
    pub transform: [f32; 12],
    /// The instance id.
    pub instance_id: u32,
    /// The instance visibility mask.
    pub instance_mask: u8,
    /// The contribution-to-hit-group index.
    pub contribution_to_hit_group_index: u32,
    /// Disable triangle face culling for this instance.
    pub triangle_cull_disable: bool,
    /// Treat this instance's geometry as opaque.
    pub force_opaque: bool,
    /// GPU VA of the bottom-level structure this instance names.
    pub blas_gpu_va: u64,
}

/// The decoded payload of one acceleration block: its geometries or its
/// instances. It must agree with the entry's `AccelPlan` level; the book
/// refuses a payload and a plan that disagree by name.
#[derive(Clone, Debug, PartialEq)]
pub enum AccelPayload {
    /// A bottom-level structure's geometries.
    BottomLevel(Vec<AccelGeometry>),
    /// A top-level structure's instances.
    TopLevel(Vec<AccelInstance>),
}

impl AccelPayload {
    /// The level this payload builds.
    pub const fn kind(&self) -> AccelKind {
        match self {
            AccelPayload::BottomLevel(_) => AccelKind::BottomLevel,
            AccelPayload::TopLevel(_) => AccelKind::TopLevel,
        }
    }

    /// How many geometries or instances the payload carries.
    pub fn len(&self) -> usize {
        match self {
            AccelPayload::BottomLevel(geometries) => geometries.len(),
            AccelPayload::TopLevel(instances) => instances.len(),
        }
    }

    /// Whether the payload carries no geometry and no instance. An empty
    /// payload is a real request (an empty structure has an empty plan); the
    /// book does not decide what the host does with it.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Whether this payload is the level `plan` names. A payload for the other
    /// level is the named `acceleration-plan`, never a converted or guessed
    /// shape.
    pub const fn agrees_with(&self, plan: AccelPlan) -> bool {
        matches!(
            (self, plan.kind),
            (AccelPayload::BottomLevel(_), AccelKind::BottomLevel)
                | (AccelPayload::TopLevel(_), AccelKind::TopLevel)
        )
    }
}

/// The block's build facts the storage plan does not carry.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AccelBuildFacts {
    /// The exact compacted size the device's `CompactedSize` postbuild answer
    /// stated for this block; `0` means the engine never asked for it.
    pub compacted: u64,
    /// Whether the block was built with `ALLOW_UPDATE`.
    pub allow_update: bool,
    /// The D3D12 build flags the block was made with.
    pub flags: u32,
    /// The update scratch the build reported (`UpdateScratchDataSizeInBytes`).
    pub update_scratch: u64,
}

/// The build facts' own coherence: a block books non-zero bytes, an update
/// scratch is only meaningful when the block was built with `ALLOW_UPDATE`,
/// and a stated compacted size never exceeds the bytes the block booked. The
/// payload cannot confirm or contradict them, and they are not guessed here.
pub const fn plan_facts_ok(plan: AccelPlan, facts: AccelBuildFacts) -> bool {
    plan.size != 0
        && (facts.update_scratch == 0 || facts.allow_update)
        && (facts.compacted == 0 || facts.compacted <= plan.size)
}

impl AccelGeometry {
    /// The geometry's flags.
    pub const fn flags(&self) -> AccelGeometryFlags {
        match self {
            AccelGeometry::Triangles(triangles) => triangles.flags,
            AccelGeometry::Aabbs(aabbs) => aabbs.flags,
        }
    }
}

/// The inputs of one native build or prebuild, decoded once at the seam from
/// the engine's `D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS`.
///
/// Bottom-level geometries are borrowed from the seam's decode buffer; a
/// top-level structure names the GPU VA of the instance descriptors the title
/// already wrote (64-byte PC `D3D12_RAYTRACING_INSTANCE_DESC`s) and their
/// count. The backend never reads an engine record or a CPU instance.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum AccelInputs<'a> {
    /// A bottom-level structure's geometries.
    BottomLevel(&'a [AccelGeometry]),
    /// A top-level structure: `count` instance descriptors at `instance_descs`.
    TopLevel {
        /// GPU VA of the first descriptor (16-byte aligned when `count > 0`).
        instance_descs: u64,
        /// Number of instances.
        count: u32,
    },
}

/// The PC build flags the plan may carry: `ALLOW_UPDATE` (1),
/// `ALLOW_COMPACTION` (2), `PREFER_FAST_TRACE` (4), `PREFER_FAST_BUILD` (8),
/// `MINIMIZE_MEMORY` (0x10) and `PERFORM_UPDATE` (0x20).
pub const ACCEL_BUILD_FLAGS: u32 = 0x3F;
/// `D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_ALLOW_UPDATE`.
pub const ACCEL_FLAG_ALLOW_UPDATE: u32 = 0x1;
/// `D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_ALLOW_COMPACTION`.
pub const ACCEL_FLAG_ALLOW_COMPACTION: u32 = 0x2;
/// `D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_PREFER_FAST_TRACE`.
pub const ACCEL_FLAG_PREFER_FAST_TRACE: u32 = 0x4;
/// `D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_PREFER_FAST_BUILD`.
pub const ACCEL_FLAG_PREFER_FAST_BUILD: u32 = 0x8;
/// `D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_PERFORM_UPDATE`.
pub const ACCEL_FLAG_PERFORM_UPDATE: u32 = 0x20;

/// One native build: what `BuildRaytracingAccelerationStructure` records on
/// the title's own list. Every address is a host GPU VA the title already
/// holds (arena/node ranges of `create/bvh-memory`, its own scratch buffer).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AccelBuild<'a> {
    /// Destination structure (256-byte aligned).
    pub dest: u64,
    /// The decoded inputs.
    pub inputs: AccelInputs<'a>,
    /// PC build flags (inside [`ACCEL_BUILD_FLAGS`]; `PERFORM_UPDATE` set
    /// exactly when `source` is non-zero).
    pub flags: u32,
    /// The structure an update refits (the title refits in place, so it equals
    /// `dest`); 0 for a full build.
    pub source: u64,
    /// Build scratch (256-byte aligned), sized by the title from our prebuild.
    pub scratch: u64,
    /// Where the device writes the structure's `COMPACTED_SIZE` postbuild
    /// answer (a `u64`, 8-byte aligned GPU VA of a UAV buffer), or `None`.
    /// Only a build with `ALLOW_COMPACTION` asks for it.
    pub compacted_size: Option<u64>,
}

/// The device's prebuild answer the seam hands back to the title.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AccelPrebuild {
    /// `ResultDataMaxSizeInBytes`.
    pub result: u64,
    /// `ScratchDataSizeInBytes`.
    pub scratch: u64,
    /// `UpdateScratchDataSizeInBytes`.
    pub update_scratch: u64,
}
