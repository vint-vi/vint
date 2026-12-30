//! Acceleration structures: host planning, allocation and build recording for
//! ray-tracing BVH resources.
//!
//! # Contract
//!
//! - **Result**: the caller can create, record the build of, record the
//!   compact/clone copy of, and bind an acceleration structure, or it receives
//!   a named refusal. Nothing is stood in for a missing shape.
//! - **Decision**: the host calls that know the object:
//!   `GetRaytracingAccelerationStructurePrebuildInfo` (the exact result and
//!   scratch sizes), the allocator's structure range (the book's copy
//!   destination, [`Acceleration::create_destination`]), `CreateCommittedResource`
//!   (a built structure's destination, scratch and, when the plan needs one,
//!   upload resource),
//!   `BuildRaytracingAccelerationStructure` (the recorded build) and
//!   `CopyRaytracingAccelerationStructure` (the recorded structure-to-structure
//!   copy between two committed acceleration structures).
//! - **Object**: a bottom-level plan (triangles with vertex GPU VA, stride,
//!   count and format, optional index buffer GPU VA/format/count, optional 3x4
//!   transform, and geometry flags opaque / no-duplicate-any-hit; or AABBs,
//!   which the old host BVH path proves in title use) or a top-level plan
//!   (instances with 3x4 transform, instance id, instance mask,
//!   contribution-to-hit-group index, triangle-cull-disable / force-opaque
//!   flags and the BLAS GPU VA each instance names). A copy's destination is
//!   a distinct range ([`Acceleration::create_destination`]), never an
//!   alias of the source.
//! - **Allocation**: a copy destination is a range of a large
//!   structure buffer (`resource::alloc`), returned when the value is
//!   dropped: no kernel allocation on the creating thread. Otherwise
//!   [`Acceleration`] is the one owner of its committed
//!   acceleration-structure resource, its committed scratch resource and, when
//!   the plan carries instances or transforms, the committed upload resource
//!   holding their bytes. The acceleration and scratch resources are sized
//!   exactly from the prebuild answer; there is no rounding guess and no grow
//!   fallback. A copy destination is another [`Acceleration`] created at the
//!   capacity the engine names for it (the compacted size of the source it is
//!   copied from), with no scratch, no upload and no allocation of its own
//!   beyond that one range.
//! - **Completion**: the caller's submission and fence prove the build and the
//!   copy. This module only records into the caller's command list; it never
//!   submits, waits, signals, clears a counter or synthesizes completion.
//! - **Retirement**: the resources (and a destination's pool range) are
//!   dropped with the [`Acceleration`], which the book drops only after the
//!   GPU is done; there is no page retire, window close or counter clear.
//! - **Failure**: every refusal is a named [`Error`]:
//!   `raytracing-device` (the device does not expose `ID3D12Device5`),
//!   `raytracing-tier` (the device tier is below `D3D12_RAYTRACING_TIER_1_0`),
//!   `acceleration-prebuild-null` (the prebuild answer has a zero result or
//!   scratch size), `geometry-empty` (a plan with no geometry or instance, or a
//!   geometry with one or two indices/vertices, or indices naming no
//!   vertex; a geometry with zero primitives is a legal empty DXR geometry), `geometry-buffer-null` (a required buffer
//!   GPU VA is zero), `geometry-format` (a vertex or index format outside
//!   the supported pair), `geometry-stride` (a bad vertex or AABB stride),
//!   `geometry-buffer-align` (a buffer GPU VA is misaligned for its format),
//!   `instance-id-range` / `instance-contribution-range` (a 24-bit instance
//!   field overflows), `geometry-size` (a plan has more descriptors than a
//!   `u32` count holds), `acceleration-build-flags` (unknown or conflicting
//!   build flags), `acceleration-update-unported` (`PERFORM_UPDATE` is outside
//!   this increment), `raytracing-command-list` (the command list does not
//!   expose `ID3D12GraphicsCommandList4`), `acceleration-copy-buffer-null` (a
//!   copy source or destination has a zero VA or size),
//!   `acceleration-copy-same-resource` (source and destination name the same
//!   GPU VA), `acceleration-copy-mode` (a copy mode outside CLONE/COMPACT, or
//!   COMPACT on a source not built with `ALLOW_COMPACTION`),
//!   `acceleration-copy-compacted-unknown` (a compact copy out of a source that
//!   never stated its compacted size, with a destination short of the prebuild
//!   max), `acceleration-copy-destination-small` (a destination booked shorter
//!   than the capacity its source names), and the
//!   deliberately unported operations `acceleration-serialization-unported`,
//!   `acceleration-postbuild-info-unported`, `acceleration-update-unported`
//!   (refit/update) and the console-only rehydrate wrapper.
//!
//! # Decode boundary
//!
//! The adapter decodes the engine record into an [`AccelerationPlan`] once.
//! This module never inspects the engine record, its descriptors, flags, bytes
//! or addresses to choose a case: every field it acts on is already a plan
//! field, and a shape outside the plan vocabulary is a named refusal, not a
//! guess.
//!
//! # Resource states
//!
//! The states follow the old host BVH path: the acceleration resource is
//! created directly in
//! `D3D12_RESOURCE_STATE_RAYTRACING_ACCELERATION_STRUCTURE` with
//! `ALLOW_UNORDERED_ACCESS` and is never transitioned; the scratch resource is
//! created in `D3D12_RESOURCE_STATE_COMMON` with `ALLOW_UNORDERED_ACCESS`, takes
//! one `COMMON -> UNORDERED_ACCESS` transition before its first build, and the
//! build is bracketed by UAV barriers. The upload resource is an upload-heap
//! buffer in `GENERIC_READ` and is not transitioned.
//!
//! # Copy modes and destination capacity
//!
//! D3D12 records a structure-to-structure copy with
//! `ID3D12GraphicsCommandList4::CopyRaytracingAccelerationStructure(destination
//! VA, source VA, mode)`; the SDK takes the two VAs and the mode directly (the
//! windows binding exposes that same three-argument call). Only two modes name
//! an acceleration-structure-to-acceleration-structure copy:
//!
//! - `CLONE` (0): copies the source structure; the destination must be at least
//!   the source's prebuild `ResultDataMaxSizeInBytes`.
//! - `COMPACT` (1): compacts a source that was built with `ALLOW_COMPACTION`
//!   into a distinct destination. The engine's own compact destination is the
//!   block at `record+0x20`, allocated at the compacted size
//!   `record+0x38 & 0xFFFFFFFFFFFF` and never at the prebuild max, so the
//!   destination capacity is the source's stated compacted size. That size is
//!   measured by the caller's own `CompactedSize` postbuild `Emit` and carried
//!   on the source ([`Acceleration::stating_compacted`]); this module never
//!   queries postbuild info itself (unported:
//!   `acceleration-postbuild-info-unported`). A source that states no compacted
//!   size is `acceleration-copy-compacted-unknown`, a destination booked
//!   shorter than the stated size is `acceleration-copy-destination-small`, and
//!   a zero capacity is `acceleration-copy-buffer-null`.
//!
//! `SERIALIZE` (3), `DESERIALIZE` (4) and `VISUALIZATION_DECODE_FOR_TOOLS` (2)
//! transfer bytes to or from a buffer, not between two booked acceleration
//! structures; they and console-only mode words are refused as
//! `acceleration-copy-mode` (serialize/deserialize specifically stay
//! `acceleration-serialization-unported` at the adapter). Both source and
//! destination stay in `D3D12_RESOURCE_STATE_RAYTRACING_ACCELERATION_STRUCTURE`
//! for their whole life: the copy records no transition, only UAV barriers
//! around the copy.

/// One D3D12 instance descriptor is 64 bytes: 12 transform floats, two packed
/// bitfield words, then the BLAS GPU VA.
const INSTANCE_DESC_BYTES: usize = 64;
/// One 3x4 transform is 12 floats = 48 bytes, which is also 16-byte aligned.
pub const TRANSFORM_BYTES: usize = 48;
/// The 24-bit instance id and contribution fields.
const INSTANCE_FIELD_MAX: u32 = 0x00FF_FFFF;
/// Every D3D12 ray-tracing build flag bit (`ALLOW_UPDATE` through
/// `PERFORM_UPDATE`).
const BUILD_FLAG_MASK: u32 = 0x3F;

mod build;
mod copy;
pub mod decode;
mod desc;
mod geometry;
pub mod hit_record;
mod instance;
mod native;
mod plan;
mod refusal;
mod resource;
mod structure;
pub mod warm;

pub use self::copy::*;
pub use self::geometry::*;
pub use self::instance::*;
pub use self::native::*;
pub use self::plan::*;
pub use self::refusal::*;
pub use self::structure::*;

#[cfg(test)]
mod tests;
