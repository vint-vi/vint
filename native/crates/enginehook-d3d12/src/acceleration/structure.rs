use super::INSTANCE_DESC_BYTES;
use super::TRANSFORM_BYTES;
use super::build::{Kind, build_refusal};
use super::copy::CopyMode;
use super::copy::check_copy;
use super::desc::encode_instance;
use super::desc::geometry_desc;
use super::geometry::GeometryPlan;
use super::geometry::check_build_flags;
use super::plan::AccelerationPlan;
use super::refusal::refusal;
use super::resource::{StructureMemory, create_buffer};
use crate::resource::alloc::Allocator;
use std::sync::Arc;
use super::resource::transition;
use super::resource::upload_bytes;
use crate::device::DeviceInfo;
use crate::error::Result;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC, D3D12_HEAP_TYPE_DEFAULT,
    D3D12_HEAP_TYPE_UPLOAD, D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAGS,
    D3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO, D3D12_RAYTRACING_TIER_1_0,
    D3D12_RESOURCE_BARRIER, D3D12_RESOURCE_BARRIER_TYPE_UAV,
    D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, D3D12_RESOURCE_FLAG_NONE,
    D3D12_RESOURCE_STATE_COMMON, D3D12_RESOURCE_STATE_GENERIC_READ,
    D3D12_RESOURCE_STATE_RAYTRACING_ACCELERATION_STRUCTURE, D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
    ID3D12Device, ID3D12Device5, ID3D12GraphicsCommandList, ID3D12GraphicsCommandList4,
    ID3D12Resource,
};
use windows::core::Interface;

/// One created acceleration structure and its one set of committed resources.
///
/// The structure is created and built here; submission, the fence and the wait
/// belong to the caller. The resource is dropped with this value, which
/// releases every committed resource it owns exactly once.
pub struct Acceleration {
    /// The buffer the structure lies in: its own, or for a copy destination
    /// the block's, shared with other structures.
    pub(super) resource: ID3D12Resource,
    /// A copy destination's pool range ([`Acceleration::create_destination`]);
    /// `None` for a committed structure. Declared after `resource`: fields
    /// drop in order, so the range is returned after this reference is gone.
    pub(super) _memory: Option<StructureMemory>,
    /// The build scratch, absent for a copy destination (never built).
    pub(super) scratch: Option<ID3D12Resource>,
    pub(super) scratch_va: u64,
    /// The committed upload resource holding instance descriptors and/or 3x4
    /// transforms, when the plan needed one. Its bytes stay valid for the
    /// build's lifetime because the value keeps the resource alive.
    pub(super) upload: Option<ID3D12Resource>,
    pub(super) kind: Kind,
    pub(super) flags: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAGS,
    pub(super) gpu_va: u64,
    pub(super) size: u64,
    /// The exact compacted size the device's own `CompactedSize` postbuild
    /// answer stated for this block, learned at the build's landing. `0` means
    /// no answer was read, so a compact copy out of this block cannot size its
    /// destination and is `acceleration-copy-compacted-unknown`. The value is
    /// an atomic because the landing that learns it runs after the block is
    /// published, on the submission's own thread.
    pub(super) compacted: AtomicU64,
    /// The one build that must record the scratch resource's `COMMON ->
    /// UNORDERED_ACCESS` transition.
    pub(super) scratch_first_use: AtomicBool,
}

// SAFETY: an `Acceleration` uniquely owns its committed resources (no other
// owner aliases them), holds no live CPU mapping, and its only mutable state is
// the atomic first-use flag and the atomic compacted answer. D3D12 command
// recording is thread-agnostic once the caller submits the recorded list
// through the owning queue.
unsafe impl Send for Acceleration {}
unsafe impl Sync for Acceleration {}

impl Acceleration {
    /// Creates the committed acceleration and scratch resources for `plan`.
    ///
    /// The plan is checked first. The device must expose `ID3D12Device5` and
    /// the `DeviceInfo` read at device open must report at least
    /// `D3D12_RAYTRACING_TIER_1_0`; the device is never queried again here.
    /// The prebuild answer sizes both committed resources exactly, and a zero
    /// result or scratch size is `acceleration-prebuild-null`.
    ///
    /// A top-level plan, or a bottom-level plan with a 3x4 transform, also
    /// creates one committed upload-heap buffer holding the encoded instance
    /// descriptors and/or transforms. No build is recorded here.
    pub fn create(
        device: &ID3D12Device,
        info: &DeviceInfo,
        plan: &AccelerationPlan,
    ) -> Result<Self> {
        plan.check()?;
        let device5: ID3D12Device5 = device.cast().map_err(|_| refusal("raytracing-device"))?;
        if info.raytracing_tier.0 < D3D12_RAYTRACING_TIER_1_0.0 {
            return Err(refusal("raytracing-tier"));
        }

        let (kind, flags, upload) = match plan {
            AccelerationPlan::BottomLevel(blas) => {
                let mut bytes: Vec<u8> = Vec::new();
                let mut transforms = Vec::with_capacity(blas.geometries.len());
                for geometry in &blas.geometries {
                    match geometry {
                        GeometryPlan::Triangles(triangles) => match triangles.transform {
                            Some(transform) => {
                                let offset = bytes.len() as u64;
                                for value in transform {
                                    bytes.extend_from_slice(&value.to_le_bytes());
                                }
                                debug_assert_eq!(
                                    bytes.len() as u64 - offset,
                                    TRANSFORM_BYTES as u64
                                );
                                transforms.push(Some(offset));
                            }
                            None => transforms.push(None),
                        },
                        GeometryPlan::Aabbs(_) => transforms.push(None),
                    }
                }
                let (upload, upload_va) = if bytes.is_empty() {
                    (None, 0)
                } else {
                    let resource = create_buffer(
                        device,
                        D3D12_HEAP_TYPE_UPLOAD,
                        D3D12_RESOURCE_STATE_GENERIC_READ,
                        D3D12_RESOURCE_FLAG_NONE,
                        bytes.len() as u64,
                    )?;
                    upload_bytes(&resource, &bytes)?;
                    let va = unsafe { resource.GetGPUVirtualAddress() };
                    (Some(resource), va)
                };
                let geometries = blas
                    .geometries
                    .iter()
                    .zip(transforms)
                    .map(|(geometry, transform)| geometry_desc(geometry, upload_va, transform))
                    .collect();
                (Kind::BottomLevel(geometries), blas.build_flags, upload)
            }
            AccelerationPlan::TopLevel(tlas) => {
                let mut bytes: Vec<u8> =
                    Vec::with_capacity(tlas.instances.len() * INSTANCE_DESC_BYTES);
                for instance in &tlas.instances {
                    bytes.extend_from_slice(&encode_instance(instance));
                }
                let upload = create_buffer(
                    device,
                    D3D12_HEAP_TYPE_UPLOAD,
                    D3D12_RESOURCE_STATE_GENERIC_READ,
                    D3D12_RESOURCE_FLAG_NONE,
                    bytes.len() as u64,
                )?;
                upload_bytes(&upload, &bytes)?;
                let instance_descs = unsafe { upload.GetGPUVirtualAddress() };
                (
                    Kind::TopLevel {
                        instances: tlas.instances.len() as u32,
                        instance_descs,
                    },
                    tlas.build_flags,
                    Some(upload),
                )
            }
        };

        let inputs = kind.inputs(flags);
        let mut prebuild = D3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO::default();
        unsafe {
            device5.GetRaytracingAccelerationStructurePrebuildInfo(&inputs, &mut prebuild);
        }
        if prebuild.ResultDataMaxSizeInBytes == 0 || prebuild.ScratchDataSizeInBytes == 0 {
            return Err(refusal("acceleration-prebuild-null"));
        }

        let resource = create_buffer(
            device,
            D3D12_HEAP_TYPE_DEFAULT,
            D3D12_RESOURCE_STATE_RAYTRACING_ACCELERATION_STRUCTURE,
            D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
            prebuild.ResultDataMaxSizeInBytes,
        )?;
        let scratch = create_buffer(
            device,
            D3D12_HEAP_TYPE_DEFAULT,
            D3D12_RESOURCE_STATE_COMMON,
            D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
            prebuild.ScratchDataSizeInBytes,
        )?;
        let gpu_va = unsafe { resource.GetGPUVirtualAddress() };
        let scratch_va = unsafe { scratch.GetGPUVirtualAddress() };
        Ok(Acceleration {
            resource,
            _memory: None,
            scratch: Some(scratch),
            scratch_va,
            upload,
            kind,
            flags,
            gpu_va,
            size: prebuild.ResultDataMaxSizeInBytes,
            // The compacted answer is a measurement of the built structure,
            // learned after it exists; `stating_compacted` carries it.
            compacted: AtomicU64::new(0),
            scratch_first_use: AtomicBool::new(false),
        })
    }

    /// States the exact compacted size the device's own `CompactedSize`
    /// postbuild answer produced for this block.
    ///
    /// The value is learned at the build's landing, after the resource exists,
    /// and is set once before the block is published; it is the capacity a
    /// `COMPACT` copy out of this block writes and the size the engine's own
    /// compact destination is allocated at. `0` leaves it unstated, which makes
    /// a compact copy out of it a named refusal rather than a guessed capacity.
    pub fn stating_compacted(self, compacted: u64) -> Self {
        self.compacted.store(compacted, Ordering::Release);
        self
    }

    /// States the compacted size the build's own landing measured on this
    /// **live** block.
    ///
    /// The create cannot carry it (nothing had measured the block then), so the
    /// landing states it after the submission that built the block. A later
    /// build into the same block states its own measurement: the value always
    /// describes the contents the last landed build left, never the first one.
    /// `0` states nothing.
    pub fn state_compacted(&self, compacted: u64) {
        if compacted == 0 {
            return;
        }
        self.compacted.store(compacted, Ordering::Release);
    }

    /// Creates a **copy destination**: an acceleration-structure buffer of
    /// `bytes` for a structure only a copy or the title's own build writes: a
    /// range of one of `allocator`'s structure blocks (D3D12 names a structure
    /// by address, so it needs no resource of its own). The book creates
    /// every structure through here.
    ///
    /// The destination is never built, so it owns no scratch and no upload, and
    /// no prebuild runs for it: `bytes` and `flags` are the source block's own
    /// facts, carried by the caller's plan. The block's buffer is in
    /// `D3D12_RESOURCE_STATE_RAYTRACING_ACCELERATION_STRUCTURE` with
    /// `ALLOW_UNORDERED_ACCESS`, the state every structure copy requires. A
    /// zero size or a device without DXR tier 1.0 is refused by name.
    pub fn create_destination(
        allocator: &Arc<Allocator>,
        info: &DeviceInfo,
        bytes: u64,
        flags: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAGS,
    ) -> Result<Self> {
        if bytes == 0 {
            return Err(refusal("acceleration-copy-buffer-null"));
        }
        let _device5: ID3D12Device5 = allocator.device().cast().map_err(|_| refusal("raytracing-device"))?;
        if info.raytracing_tier.0 < D3D12_RAYTRACING_TIER_1_0.0 {
            return Err(refusal("raytracing-tier"));
        }
        check_build_flags(flags)?;
        // The range holds what an earlier structure left: a build or a copy
        // writes the structure before any reader.
        let range = allocator.create_structure(bytes).map_err(|r| refusal(r.name()))?;
        let (resource, gpu_va) = (range.resource().clone(), range.gpu_va());
        Ok(Acceleration {
            resource,
            _memory: Some(StructureMemory::new(range, allocator)),
            scratch: None,
            scratch_va: 0,
            upload: None,
            kind: Kind::CopyDestination,
            flags,
            gpu_va,
            size: bytes,
            // A destination is never built, so it never measured a compacted
            // size of its own; compacting it later is refused by name rather
            // than sized from the bytes a copy happened to write.
            compacted: AtomicU64::new(0),
            scratch_first_use: AtomicBool::new(false),
        })
    }

    /// The build flags this structure was made with.
    pub const fn build_flags(&self) -> D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAGS {
        self.flags
    }

    /// Whether this structure is a copy destination (never built).
    pub fn is_copy_destination(&self) -> bool {
        matches!(self.kind, Kind::CopyDestination)
    }

    /// The buffer the structure lies in, shared with other structures when
    /// it is a block's ([`Acceleration::create_destination`]): never a key.
    /// The structure is [`Acceleration::gpu_va`], which never changes.
    pub fn resource(&self) -> &ID3D12Resource {
        &self.resource
    }

    /// The acceleration structure's GPU VA, for binding and for TLAS instance
    /// descriptors.
    pub const fn gpu_va(&self) -> u64 {
        self.gpu_va
    }

    /// The acceleration structure's exact size in bytes, as the prebuild
    /// answer reported it.
    pub const fn size(&self) -> u64 {
        self.size
    }

    /// The exact compacted size the device stated for this block, or `0` when
    /// no compacted answer was read. A compact copy out of this block needs the
    /// stated size; it is never replaced by the prebuild max.
    pub fn compacted(&self) -> u64 {
        self.compacted.load(Ordering::Acquire)
    }

    /// The committed upload resource holding instance descriptors and/or
    /// transforms, when the plan needed one.
    pub fn upload_resource(&self) -> Option<&ID3D12Resource> {
        self.upload.as_ref()
    }

    /// The committed build scratch, absent for a copy destination.
    pub fn scratch_resource(&self) -> Option<&ID3D12Resource> {
        self.scratch.as_ref()
    }

    /// Records the build of this structure into the caller's command list.
    ///
    /// The list must expose `ID3D12GraphicsCommandList4`; otherwise the answer
    /// is `raytracing-command-list`. The scratch resource's one `COMMON ->
    /// UNORDERED_ACCESS` transition is recorded before its first build, and the
    /// build is bracketed by UAV barriers, as the old host path proves. The
    /// acceleration resource is created in its buildable state and is not
    /// transitioned.
    ///
    /// Only the build is recorded: submission, the fence and the wait stay
    /// with the caller, which is the completion proof. This method never
    /// submits, waits, clears a counter or synthesizes completion.
    pub fn build(&self, list: &ID3D12GraphicsCommandList) -> Result<()> {
        // A copy destination has no scratch and no inputs: it is written by
        // `copy` only, never by a build.
        if let Some(shape) = build_refusal(&self.kind) {
            return Err(refusal(shape));
        }
        let list4: ID3D12GraphicsCommandList4 = list
            .cast()
            .map_err(|_| refusal("raytracing-command-list"))?;
        let Some(scratch) = &self.scratch else {
            return Err(refusal("acceleration-scratch-missing"));
        };
        if !self.scratch_first_use.swap(true, Ordering::AcqRel) {
            let barrier = transition(
                scratch,
                D3D12_RESOURCE_STATE_COMMON,
                D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
            );
            // SAFETY: `list4` is the caller's open command list and the
            // barrier's resource is owned by this value for the whole call.
            unsafe { list4.ResourceBarrier(&[barrier]) };
        }
        let uav = D3D12_RESOURCE_BARRIER {
            Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
            ..Default::default()
        };
        let desc = D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC {
            DestAccelerationStructureData: self.gpu_va,
            Inputs: self.kind.inputs(self.flags),
            SourceAccelerationStructureData: 0,
            ScratchAccelerationStructureData: self.scratch_va,
        };
        // SAFETY: `list4` is the caller's open command list; `desc` points at
        // this value's geometry descriptors or uploaded instance descriptors,
        // both alive for the duration of the recording call, and at its own
        // committed scratch and acceleration resources. D3D12 consumes the
        // descriptors during this call.
        unsafe {
            list4.ResourceBarrier(std::slice::from_ref(&uav));
            list4.BuildRaytracingAccelerationStructure(&desc, None);
            list4.ResourceBarrier(std::slice::from_ref(&uav));
        }
        Ok(())
    }

    /// Records a copy of this structure into `destination` on the caller's
    /// command list.
    ///
    /// `destination` is a distinct [`Acceleration`] created by
    /// [`Acceleration::create`]: a committed acceleration-structure resource
    /// in `D3D12_RESOURCE_STATE_RAYTRACING_ACCELERATION_STRUCTURE` with
    /// `ALLOW_UNORDERED_ACCESS`. Neither source nor destination is transitioned
    /// by the copy; the copy is bracketed by UAV barriers. `COMPACT` requires a
    /// source built with `ALLOW_COMPACTION`, otherwise the answer is
    /// `acceleration-copy-mode` before anything is recorded.
    ///
    /// The D3D12 call is
    /// `CopyRaytracingAccelerationStructure(destination VA, source VA, mode)`.
    /// A zero source or destination VA/size is `acceleration-copy-buffer-null`;
    /// the same GPU VA for source and destination is
    /// `acceleration-copy-same-resource`. A list without
    /// `ID3D12GraphicsCommandList4` is `raytracing-command-list`.
    ///
    /// The destination must hold at least the source's prebuild
    /// `ResultDataMaxSizeInBytes`: for `CLONE` D3D12 requires the whole source,
    /// and for `COMPACT` the exact compacted size needs postbuild info, which
    /// stays unported, so the prebuild answer is the safe bound. A smaller
    /// destination is refused `acceleration-copy-destination-small`.
    ///
    /// Only the copy is recorded: submission, the fence and the wait stay with
    /// the caller, which is the completion proof. This method never submits,
    /// waits, signals, clears a counter or synthesizes completion.
    pub fn copy(
        &self,
        destination: &Acceleration,
        list: &ID3D12GraphicsCommandList,
        mode: CopyMode,
    ) -> Result<()> {
        let list4: ID3D12GraphicsCommandList4 = list
            .cast()
            .map_err(|_| refusal("raytracing-command-list"))?;
        check_copy(
            self.gpu_va,
            self.size,
            self.flags,
            self.compacted(),
            destination.gpu_va,
            destination.size,
            mode,
        )?;
        let uav = D3D12_RESOURCE_BARRIER {
            Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
            ..Default::default()
        };
        // SAFETY: `list4` is the caller's open command list. Both committed
        // acceleration-structure resources are alive for the whole call (the
        // caller borrows them through `&self` and `destination`) and stay in
        // `RAYTRACING_ACCELERATION_STRUCTURE` state; the copy takes the two
        // GPU VAs and the copy mode directly. The caller's submission and
        // fence prove completion.
        unsafe {
            list4.ResourceBarrier(std::slice::from_ref(&uav));
            list4.CopyRaytracingAccelerationStructure(
                destination.gpu_va,
                self.gpu_va,
                mode.d3d12(),
            );
            list4.ResourceBarrier(std::slice::from_ref(&uav));
        }
        Ok(())
    }

    /// [`Acceleration::copy`] with `COMPACT`: a compacted copy into the
    /// destination's own committed bytes.
    pub fn copy_compacted(
        &self,
        destination: &Acceleration,
        list: &ID3D12GraphicsCommandList,
    ) -> Result<()> {
        self.copy(destination, list, CopyMode::Compact)
    }

    /// [`Acceleration::copy`] with `CLONE`: a whole copy into the destination's
    /// own committed bytes. A later refit of the source cannot change it.
    pub fn copy_clone(
        &self,
        destination: &Acceleration,
        list: &ID3D12GraphicsCommandList,
    ) -> Result<()> {
        self.copy(destination, list, CopyMode::Clone)
    }
}
