//! Seam `rt-native-dxr`: the title's acceleration-structure requests to
//! `XboxBvhBuilder` become native D3D12 DXR calls on the title's own list.
//!
//! - **Result**: prebuild sizes come from the device, builds and compaction
//!   copies are recorded by the driver's builder; none of the DLL's 52
//!   programs exists.
//! - **Decision**: the builder exports the title calls (served by the native host,
//!   `apps/enginehook/src/native_host/modules/xbvh`). The instance flag decision is answered
//!   where the descriptors are written ([`crate::bvh_memory`]).
//! - **Object**: GPU-only structures in the `create/bvh-memory` nodes;
//!   the title's scratch buffer; BLAS geometry in its booked buffers; TLAS
//!   instance descriptors the CPU wrote into a `create/buffer` upload buffer.
//! - **Allocation**: none here: every address is the title's own host GPU VA.
//! - **Completion**: recorded on the title's list; its submission and fence order the build
//!   before the trace; the title's UAV barriers follow each batch.
//! - **Compacted size**: a full build of `ALLOW_COMPACTION` inputs passes one `COMPACTED_SIZE`
//!   postbuild desc to the native build; its destination is the GPU VA `+0x38` of the title's
//!   postbuild record (a default-heap UAV buffer under `create/buffer`, site rows
//!   `rt_postbuild_dest_*`). The title then copies each slot into the structure's own readback
//!   buffer on the same list (`CopyBufferRegion` slot `+0x78`) and reads it two frames later.
//! - **Retirement**: the title's allocator (`create/bvh-memory` free).
//! - **Hit triangles**: what the programs need to read a hit's triangle back
//!   from the title's buffers ([`hit_positions`]).
//! - **Failure**: [`decode`]'s and [`capacity`]'s named refusals and the ones below; each is a
//!   `STRICT STOP` with seam `rt-native-dxr`.

pub mod arena_geometry;
pub mod capacity;
pub mod decode;
pub mod hit_positions;
mod install;
mod rehydrate;
pub mod rehydrate_dest;
pub mod static_indices;
mod stop_detail;
#[cfg(test)]
mod tests;

use std::cell::RefCell;
use std::sync::OnceLock;

use enginehook_contract::accel::{AccelBuild, AccelGeometry, AccelInputs};
use enginehook_contract::refusal::{Refusal, Value, hex, stop_with};
use enginehook_d3d12::acceleration::decode::{pending, DecodePlace, Decoder};
use enginehook_d3d12::acceleration::{CopyMode, NativeDescs, TransformPlace};
use enginehook_d3d12::object::This;
use enginehook_telemetry::count;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_RAYTRACING_ACCELERATION_STRUCTURE_COPY_MODE_COMPACT, D3D12_RAYTRACING_TIER_1_1,
    ID3D12Device5,
};
use windows::core::Interface;

use stop_detail::Refused;

use decode::{BATCHED_DESC2_BYTES, Export, GEOMETRY_BYTES, INPUTS_BYTES, Level, MAX_BATCH};

pub use install::{audit, install, install_table};
pub use rehydrate::{
    REHYDRATE_COUNT, REHYDRATE_LEVEL, REHYDRATE_NULL, REHYDRATE_SCRATCH_RESERVE, REHYDRATE_UPDATE, rehydrate_batched,
    rehydrate_level, scratch_bytes,
};

/// The seam every refusal of this module stops with.
pub const SEAM: &str = "rt-native-dxr";

enginehook_telemetry::counters! {
    pub PREBUILD_REQUESTS = "xdxr/prebuild-requests";
    pub PREBUILD_APPLIED = "xdxr/prebuild-applied";
    pub BUILD_REQUESTS = "xdxr/build-requests";
    pub BUILD_APPLIED = "xdxr/build-applied";
    pub COPY_REQUESTS = "xdxr/copy-requests";
    pub COPY_APPLIED = "xdxr/copy-applied";
    pub DECODED_POSITIONS = "xdxr/decoded-positions";
    pub DECODED_INDICES = "xdxr/decoded-indices";
    pub REHYDRATE_REQUESTS = "xdxr/rehydrate-requests";
    pub REHYDRATE_APPLIED = "xdxr/rehydrate-applied";
    // Per structure recorded by the batched build: full BLAS builds and BLAS
    // updates (units: input vertex + index bytes), TLAS builds (units:
    // instances).
    pub BLAS_BUILDS = "xdxr/blas-builds";
    pub BLAS_UPDATES = "xdxr/blas-updates";
    pub TLAS_BUILDS = "xdxr/tlas-builds";
    // The top-level builds by the preference the title asks for (units:
    // instances): `PREFER_FAST_TRACE`, `PREFER_FAST_BUILD`, neither.
    pub TLAS_FAST_TRACE = "xdxr/tlas-fast-trace";
    pub TLAS_FAST_BUILD = "xdxr/tlas-fast-build";
    pub TLAS_NO_PREFERENCE = "xdxr/tlas-no-preference";
    // Per BLAS the rehydrate export builds (units: prebuild result bytes).
    pub REHYDRATE_BLAS = "xdxr/rehydrate-blas";
    // Of these, the ones whose inputs are not the ones their memory was sized
    // for: the device is asked again.
    pub REHYDRATE_ASKED_AGAIN = "xdxr/rehydrate-asked-again";
    // The whole rehydrate export, on the thread that records the title's list.
    pub REHYDRATE_TIME = "xdxr/rehydrate-time";
    // A scratch or postbuild buffer released while a recording thread kept its
    // range ([`capacity`]).
    pub KEPT_RANGE_GONE = "xdxr/kept-range-gone";
    // The whole batched build export, on the thread that records the list.
    pub BUILD_TIME = "xdxr/build-time";
    // The whole prebuild export and the whole compaction copy export, the
    // device's and the list's call with them.
    pub PREBUILD_TIME = "xdxr/prebuild-time";
    pub COPY_TIME = "xdxr/copy-time";
}

/// The input bytes a BLAS build reads: each geometry's vertices (count x
/// stride) and indices (count x 2 or 4), or its AABBs (count x stride).
pub fn geometry_bytes(geometries: &[AccelGeometry]) -> u64 {
    geometries
        .iter()
        .map(|geometry| match geometry {
            AccelGeometry::Triangles(t) => {
                let index = t.index.map_or(0, |i| {
                    // DXGI_FORMAT_R16_UINT (57) is 2 bytes; R32_UINT 4.
                    u64::from(i.count) * if i.format == 57 { 2 } else { 4 }
                });
                u64::from(t.vertex_count) * t.vertex_stride + index
            }
            AccelGeometry::Aabbs(a) => a.count * a.stride,
        })
        .sum()
}

/// Counts one recorded batched-build entry ([`BLAS_BUILDS`] ...). The
/// arguments go unread when telemetry is compiled out.
#[allow(unused_variables)]
fn count_build(level: Level, geometries: &[AccelGeometry], flags: u32) {
    match level {
        Level::Bottom { .. } if flags & enginehook_contract::accel::ACCEL_FLAG_PERFORM_UPDATE != 0 => {
            count!(BLAS_UPDATES, geometry_bytes(geometries))
        }
        Level::Bottom { .. } => count!(BLAS_BUILDS, geometry_bytes(geometries)),
        Level::Top { count, .. } => {
            count!(TLAS_BUILDS, count);
            if flags & enginehook_contract::accel::ACCEL_FLAG_PREFER_FAST_TRACE != 0 {
                count!(TLAS_FAST_TRACE, count);
            } else if flags & enginehook_contract::accel::ACCEL_FLAG_PREFER_FAST_BUILD != 0 {
                count!(TLAS_FAST_BUILD, count);
            } else {
                count!(TLAS_NO_PREFERENCE, count);
            }
        }
    }
}

pub const DEVICE_MISSING: Refusal = Refusal::new("xdxr-device-missing");
pub const DEVICE_DXR: Refusal = Refusal::new("xdxr-device-no-dxr");
pub const TIER: Refusal = Refusal::new("xdxr-raytracing-tier");
pub const PREBUILD_NULL: Refusal = Refusal::new("xdxr-prebuild-null-argument");
pub const PREBUILD_STREAM: Refusal = Refusal::new("xdxr-prebuild-stream-desc");
pub const BUILD_COUNT: Refusal = Refusal::new("xdxr-build-count");
pub const BUILD_NULL: Refusal = Refusal::new("xdxr-build-null-descs");
pub const LIST: Refusal = Refusal::new("xdxr-list-unusable");
pub const COPY_MODE: Refusal = Refusal::new("xdxr-copy-mode-unported");

/// The native device, as `ID3D12Device5`, checked for tier 1.1 (`RayQuery`)
/// once.
struct Device(ID3D12Device5);
// SAFETY: D3D12 devices are free-threaded.
unsafe impl Send for Device {}
// SAFETY: as above.
unsafe impl Sync for Device {}

static DEVICE: OnceLock<Device> = OnceLock::new();

fn device() -> Result<&'static ID3D12Device5, Refusal> {
    if let Some(device) = DEVICE.get() {
        return Ok(&device.0);
    }
    let owner = crate::device::owner().ok_or(DEVICE_MISSING)?;
    if owner.backend().info().raytracing_tier.0 < D3D12_RAYTRACING_TIER_1_1.0 {
        return Err(TIER);
    }
    let device5 = owner
        .backend()
        .device()
        .cast::<ID3D12Device5>()
        .map_err(|_| DEVICE_DXR)?;
    Ok(&DEVICE.get_or_init(|| Device(device5)).0)
}

/// A backend refusal under its own name; any other backend error is
/// `xdxr-backend-error`.
fn backend(error: enginehook_d3d12::Error) -> Refusal {
    match error {
        enginehook_d3d12::Error::Unsupported { shape, .. } => Refusal::new(shape),
        _ => Refusal::new("xdxr-backend-error"),
    }
}

/// The per-thread decode and descriptor buffers: nothing is allocated per
/// call once they have grown.
#[derive(Default)]
struct Scratch {
    geometries: Vec<AccelGeometry>,
    entries: Vec<Planned>,
    descs: NativeDescs,
    decoder: Decoder,
    /// The kept index targets of the batch's full builds
    /// ([`static_indices`]).
    kept: Vec<static_indices::KeptIndices>,
    /// The booked scratch and postbuild buffers ([`capacity`]).
    buffers: capacity::Buffers,
}

/// One decoded batched entry: the entry, its level and flags, where its
/// geometries start in `Scratch::geometries`, and its compacted-size
/// destination.
#[derive(Clone, Copy)]
struct Planned {
    entry: decode::Entry,
    level: Level,
    flags: u32,
    start: usize,
    compacted_size: Option<u64>,
    /// Most bytes a bottom-level build writes: the result word of its
    /// prebuild record, checked against its destination. 0 elsewhere.
    result: u64,
    /// A rehydrated entry's prebuild question ([`rehydrate_dest::question`]).
    /// 0 elsewhere.
    question: u64,
}

thread_local! {
    static SCRATCH: RefCell<Scratch> = RefCell::new(Scratch::default());
}

/// The writer of a prebuild's records, for the stop detail only (never a
/// decision).
fn writer(export: Export, records: u64, inputs: u64) -> &'static str {
    match export {
        Export::Build => "prebuild",
        Export::Prebuild if records == inputs.wrapping_add(0x18) => "prebuild",
        Export::Prebuild => "prebuild-other-layout",
    }
}

/// Decodes the geometry records of a BLAS into `out`, each transform read
/// once from the record's own transform area ([`decode::transform_slot`]).
/// `inputs` is the inputs record the array came from (stop detail only).
///
/// # Safety
/// `records` is the title's array of `count` 56-byte records, followed by its
/// transform area.
unsafe fn read_geometries(
    records: u64,
    count: u32,
    out: &mut Vec<AccelGeometry>,
    export: Export,
    inputs: u64,
) -> Result<(), Refusal> {
    for i in 0..count as usize {
        // SAFETY: by the caller's contract; the record is read once.
        let record =
            unsafe { &*((records as usize + i * GEOMETRY_BYTES) as *const [u8; GEOMETRY_BYTES]) };
        let decoded = decode::geometry(record, export).inspect_err(|refusal| {
            let field = |at: usize| u32::from_le_bytes(record[at..at + 4].try_into().expect("4"));
            let stride = u64::from_le_bytes(record[0x30..0x38].try_into().expect("8"));
            tracing::error!(
                refusal = refusal.name(),
                ?export,
                writer = writer(export, records, inputs),
                records = %format_args!("{records:#x}"),
                inputs = %format_args!("{inputs:#x}"),
                count,
                geometry = i,
                kind = field(0),
                flags = %format_args!("{:#x}", field(4)),
                index_format = %format_args!("{:#x}", field(0x10)),
                vertex_format = %format_args!("{:#x}", field(0x14)),
                stride = %format_args!("{stride:#x}"),
                index_count = field(0x18),
                vertex_count = field(0x1C),
                index_buffer = %format_args!("{:#x}", u64::from_le_bytes(record[0x20..0x28].try_into().expect("8"))),
                vertex_buffer = %format_args!("{:#x}", u64::from_le_bytes(record[0x28..0x30].try_into().expect("8"))),
                "STRICT STOP detail: geometry record refused"
            );
        });
        let decode::Decoded { mut geometry, transform } = decoded?;
        if let (AccelGeometry::Triangles(triangles), Some(address), Export::Prebuild) =
            (&mut geometry, transform, export)
        {
            // The prebuild only tests the pointer for NULL (DXR spec).
            let _ = address;
            triangles.transform = Some(IDENTITY);
        } else if let (AccelGeometry::Triangles(triangles), Some(address)) = (&mut geometry, transform) {
            if let Err(refusal) = decode::transform_slot(records, count, address) {
                tracing::error!(
                    records = %format_args!("{records:#x}"),
                    count,
                    geometry = i,
                    transform = %format_args!("{address:#x}"),
                    delta = address.wrapping_sub(records) as i64,
                    "STRICT STOP detail: geometry transform outside the record block"
                );
                return Err(refusal);
            }
            // SAFETY: inside the block's transform area, proved just above.
            let bytes = unsafe { &*(address as usize as *const [u8; decode::TRANSFORM_BYTES]) };
            triangles.transform = Some(decode::transform(bytes));
        }
        out.push(geometry);
    }
    Ok(())
}

/// A row-major 3x4 identity: the prebuild's stand-in for a present
/// transform, whose values the prebuild never reads.
const IDENTITY: [f32; 12] = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0];

/// One recording's build memory: the console allocator and the recording's
/// number there. The build's transforms go to the upload data of the allocator
/// the title's list records into: the engine resets that allocator only after its
/// fence passed the list, so the matrices outlive the GPU's read.
struct AllocatorPlace(&'static enginehook_d3d12::console::allocator::ConsoleAllocator, u64);

impl TransformPlace for AllocatorPlace {
    fn place(
        &mut self,
        matrix: &[u8; enginehook_d3d12::acceleration::TRANSFORM_BYTES],
    ) -> enginehook_d3d12::Result<u64> {
        self.0
            .place(matrix, enginehook_d3d12::acceleration::TRANSFORM_ALIGNMENT)
            .map_err(|shape| enginehook_d3d12::Error::Unsupported {
                step: enginehook_d3d12::Step::AccelerationStructure,
                shape,
            })
    }
}

/// The build's decode outputs go to the GPU-only outputs of the same
/// allocator (`console::allocator_data`, "GPU-written outputs"): reset only
/// after the engine's fence passed the list, or written again by the same list
/// behind a barrier (`start_again`), so they outlive the build's read.
impl DecodePlace for AllocatorPlace {
    fn reserve(
        &mut self,
        bytes: u64,
    ) -> enginehook_d3d12::Result<(windows::Win32::Graphics::Direct3D12::ID3D12Resource, u64)> {
        self.0
            .reserve(self.1, bytes, 256)
            .map(|reserved| (reserved.resource, reserved.gpu_va))
            .map_err(|shape| enginehook_d3d12::Error::Unsupported {
                step: enginehook_d3d12::Step::AccelerationStructure,
                shape,
            })
    }
}

/// The batch's decode place: kept index buffers for the geometries of
/// updatable full builds ([`static_indices`]), the allocator for the rest.
struct BuildPlace<'a> {
    allocator: AllocatorPlace,
    kept: &'a [static_indices::KeptIndices],
}

impl DecodePlace for BuildPlace<'_> {
    fn reserve(
        &mut self,
        bytes: u64,
    ) -> enginehook_d3d12::Result<(windows::Win32::Graphics::Direct3D12::ID3D12Resource, u64)> {
        self.allocator.reserve(bytes)
    }

    fn kept_indices(
        &mut self,
        geometry: usize,
        _bytes: u64,
    ) -> enginehook_d3d12::Result<Option<(windows::Win32::Graphics::Direct3D12::ID3D12Resource, u64)>> {
        let Some(kept) = self.kept.iter().find(|kept| kept.geometry == geometry) else {
            return Ok(None);
        };
        let raw = kept.resource as *mut std::ffi::c_void;
        // SAFETY: the book's live buffer (booked by this batch); the clone
        // holds a reference for the decoder's barriers only.
        let resource = unsafe { windows::Win32::Graphics::Direct3D12::ID3D12Resource::from_raw_borrowed(&raw) }
            .cloned()
            .ok_or(enginehook_d3d12::Error::Unsupported {
                step: enginehook_d3d12::Step::AccelerationStructure,
                shape: "acceleration-decode-kept-address",
            })?;
        Ok(Some((resource, kept.at)))
    }
}

/// The plan inputs of a decoded level whose geometries sit at
/// `geometries[start..]`.
fn plan_inputs<'a>(level: Level, geometries: &'a [AccelGeometry], start: usize) -> AccelInputs<'a> {
    match level {
        Level::Bottom { count, .. } => {
            AccelInputs::BottomLevel(&geometries[start..start + count as usize])
        }
        Level::Top {
            instance_descs,
            count,
        } => AccelInputs::TopLevel {
            instance_descs,
            count,
        },
    }
}

/// `GetRaytracingAccelerationStructurePrebuildInfo(inputs, stream, out)`.
///
/// # Safety
/// The title's arguments: `inputs` a 24-byte PC inputs record whose geometry
/// pointer names its records, `out` three writable `u64`.
pub unsafe fn prebuild(inputs: *const u8, stream: *const u8, out: *mut u64) {
    count!(PREBUILD_REQUESTS);
    enginehook_telemetry::timed!(PREBUILD_TIME);
    // SAFETY: forwarded.
    match unsafe { try_prebuild(inputs, stream, out) } {
        Ok(()) => count!(PREBUILD_APPLIED),
        Err(refusal) => stop_with(
            SEAM,
            refusal,
            &[
                ("export", Value::Name("prebuild")),
                ("inputs", hex(inputs as u64)),
            ],
        ),
    }
}

unsafe fn try_prebuild(inputs: *const u8, stream: *const u8, out: *mut u64) -> Result<(), Refusal> {
    if inputs.is_null() || out.is_null() {
        return Err(PREBUILD_NULL);
    }
    if !stream.is_null() {
        return Err(PREBUILD_STREAM);
    }
    // SAFETY: the title's 24-byte inputs.
    let header = unsafe { &*(inputs as *const [u8; INPUTS_BYTES]) };
    let (level, flags) = decode::inputs(header)?;
    let device = device()?;
    SCRATCH.with_borrow_mut(|scratch| {
        scratch.geometries.clear();
        if let Level::Bottom { records, count } = level {
            // SAFETY: the inputs' own records.
            unsafe {
                read_geometries(records, count, &mut scratch.geometries, Export::Prebuild, inputs as u64)?
            };
        }
        let plan = plan_inputs(level, &scratch.geometries, 0);
        let answer = scratch.descs.prebuild(device, &plan, flags).map_err(backend).inspect_err(|refusal| {
            tracing::error!(
                refusal = refusal.name(),
                level = ?level,
                flags,
                geometries = ?scratch.geometries,
                "STRICT STOP detail: prebuild refused"
            );
        })?;
        // SAFETY: the title's PREBUILD_INFO (three u64).
        unsafe {
            out.write(answer.result);
            out.add(1).write(answer.scratch);
            out.add(2).write(answer.update_scratch);
        }
        Ok(())
    })
}

/// `BuildRaytracingAccelerationStructureBatched2X(list, count, descs)`.
///
/// # Safety
/// The title's arguments: `list` its console list, `descs` `count` 80-byte
/// entries.
pub unsafe fn build_batched(list: This, count: u32, descs: *const u8) {
    count!(BUILD_REQUESTS);
    enginehook_telemetry::timed!(BUILD_TIME);
    // SAFETY: forwarded.
    match unsafe { try_build(list, count, descs) } {
        Ok(()) => count!(BUILD_APPLIED),
        // The refused entry's addresses are hex fields of the stop, which
        // the book's report looks up (`stop_detail`).
        Err(refused) => stop_detail::stop("build", count, &refused),
    }
}

unsafe fn try_build(list: This, count: u32, descs: *const u8) -> Result<(), Refused> {
    if count > MAX_BATCH {
        return Err(Refused::plain(BUILD_COUNT));
    }
    if count == 0 {
        return Ok(());
    }
    if descs.is_null() {
        return Err(Refused::plain(BUILD_NULL));
    }
    let (native, allocator, recording) =
        enginehook_d3d12::console::list::raytracing_recording(list).map_err(|name| Refused::named(LIST, name))?;
    let plain = Refused::plain;
    SCRATCH.with_borrow_mut(|scratch| {
        let Scratch {
            geometries,
            entries,
            descs: native_descs,
            decoder,
            kept,
            buffers,
        } = scratch;
        geometries.clear();
        entries.clear();
        kept.clear();
        let owner = crate::device::owner().ok_or(DEVICE_MISSING).map_err(plain)?;
        buffers.renew(owner.book());
        // Decode every entry before anything is recorded.
        for i in 0..count as usize {
            // SAFETY: the title's entry `i`.
            let raw = unsafe {
                &*(descs.add(i * BATCHED_DESC2_BYTES) as *const [u8; BATCHED_DESC2_BYTES])
            };
            let entry = decode::batched_entry(raw).map_err(plain)?;
            let (level, flags) = decode::inputs(&entry.inputs).map_err(plain)?;
            if let Some(first) = entries.first() {
                decode::same_level(first.level, level).map_err(plain)?;
            }
            let compacted_size = match entry.postbuild {
                None => None,
                // SAFETY: the entry's one 16-byte postbuild descriptor on the title's stack,
                // read once.
                Some(array) => Some(
                    decode::postbuild(unsafe {
                        &*(array as usize as *const [u8; decode::POSTBUILD_BYTES])
                    })
                    .map_err(plain)?,
                ),
            };
            let start = geometries.len();
            if let Level::Bottom { records, count } = level {
                // SAFETY: the entry's own records (the prebuild record's).
                unsafe {
                    read_geometries(records, count, geometries, Export::Build, raw.as_ptr() as u64 + 8)
                        .map_err(plain)?
                };
            }
            let mut planned = Planned { entry, level, flags, start, compacted_size, result: 0, question: 0 };
            check_entry(&planned, geometries, i, count, descs).map_err(|refusal| plain(refusal).at(i, &planned))?;
            if matches!(level, Level::Top { .. }) && flags & enginehook_contract::accel::ACCEL_FLAG_PERFORM_UPDATE != 0 {
                return Err(plain(capacity::TOP_UPDATE).at(i, &planned));
            }
            if let Level::Bottom { records, .. } = level {
                // SAFETY: the entry's records are its prebuild record's.
                let needs = unsafe { capacity::bottom_needs(records, flags) }
                    .map_err(|refusal| plain(refusal).at(i, &planned))?;
                capacity::bottom_dest(&planned, needs).map_err(|refused| refused.at(i, &planned))?;
                planned.result = needs.result;
                buffers.check(owner.book(), &planned, needs.scratch).map_err(|refusal| plain(refusal).at(i, &planned))?;
                #[cfg(feature = "telemetry")]
                buffers.count_batch(planned.entry.scratch, needs.scratch);
            }
            entries.push(planned);
        }
        // The console builder's load pass, as native compute on the same list
        // before the builds that read its outputs (`decode` module docs).
        let device = device().map_err(plain)?;
        // Static indices: a refit
        // reads the indices its full build kept; a full build retires the
        // kept buffers its memory covers and, when updatable, keeps its own.
        let children = &*static_indices::CHILDREN;
        for (i, planned) in entries.iter().enumerate() {
            let Level::Bottom { count: n, .. } = planned.level else { continue };
            let range = planned.start..planned.start + n as usize;
            let entry = planned.entry;
            if planned.flags & enginehook_contract::accel::ACCEL_FLAG_PERFORM_UPDATE != 0 {
                children
                    .refit(entry.source, entry.dest, &mut geometries[range])
                    .map_err(|refusal| plain(refusal).at(i, planned))?;
                continue;
            }
            let allow_update = planned.flags & enginehook_contract::accel::ACCEL_FLAG_ALLOW_UPDATE != 0;
            children
                .built(owner.book(), entry.dest, planned.result, allow_update, &geometries[range.clone()], range.start, kept)
                .map_err(|refusal| plain(refusal).at(i, planned))?;
        }
        let mut place = BuildPlace { allocator: AllocatorPlace(allocator, recording), kept };
        allocator.start_again(recording, native);
        // The injected decode, then the builds of the batch's one level, timed
        // on the GPU in the measuring build only (`gpu_time`).
        // Every entry of a batch has the first one's level (`same_level`).
        let kind = match entries[0].level {
            Level::Bottom { .. } if entries.iter().all(|e| e.flags & enginehook_contract::accel::ACCEL_FLAG_PERFORM_UPDATE != 0) => {
                enginehook_d3d12::measure::gpu_time::SpanKind::AccelRefit
            }
            Level::Bottom { .. } => enginehook_d3d12::measure::gpu_time::SpanKind::AccelBlas,
            Level::Top { .. } => enginehook_d3d12::measure::gpu_time::SpanKind::AccelTlas,
        };
        enginehook_d3d12::console::list::time_other(list, native, enginehook_d3d12::console::list::TimeOther::AccelBuild(kind));
        let decoding = (enginehook_telemetry::enabled() && pending(geometries))
            .then(|| enginehook_d3d12::measure::gpu_time::span_begin(native, enginehook_d3d12::measure::gpu_time::SpanKind::AccelDecode));
        let (positions, indices) = decoder
            .record(device, native, geometries, &mut place)
            .map_err(|e| plain(backend(e)))?;
        if positions + indices > 0 {
            // The decode bound its own compute state on the title's list.
            enginehook_d3d12::console::list::own_compute_recorded(list).map_err(|name| Refused::named(LIST, name))?;
            count!(DECODED_POSITIONS, positions);
            count!(DECODED_INDICES, indices);
        }
        if let Some(span) = decoding {
            span.end(native);
        }
        let span = enginehook_d3d12::measure::gpu_time::span_begin(native, kind);
        for (i, decoded) in entries.iter().enumerate() {
            let build = AccelBuild {
                dest: decoded.entry.dest,
                inputs: plan_inputs(decoded.level, geometries, decoded.start),
                flags: decoded.flags,
                source: decoded.entry.source,
                scratch: decoded.entry.scratch,
                compacted_size: decoded.compacted_size,
            };
            // A top-level structure's new content: it fits its node and reads
            // inside its instance buffer, and the freed nodes only its older
            // content could name retire (`bvh_memory::held`). What it needs is
            // the prebuild's answer the title got when it wrote the list.
            if let Level::Top { instance_descs, count } = decoded.level {
                let scratch = crate::bvh_memory::recorded_top_level(decoded.entry.dest, instance_descs, count)
                    .map_err(|refusal| plain(refusal).at(i, decoded))?;
                buffers.check(owner.book(), decoded, scratch).map_err(|refusal| plain(refusal).at(i, decoded))?;
                #[cfg(feature = "diagnostics")]
                crate::bvh_memory::note_built(list, decoded.entry.dest);
            }
            native_descs
                .record_build_placed(native, &build, &mut place.allocator)
                .map_err(|e| plain(backend(e)).at(i, decoded))
                .inspect_err(|refused| {
                    let end = entries.get(i + 1).map_or(geometries.len(), |next| next.start);
                    tracing::error!(
                        refusal = refused.refusal.name(),
                        entry = i,
                        count,
                        level = ?decoded.level,
                        dest = format_args!("{:#x}", decoded.entry.dest),
                        geometries = ?&geometries[decoded.start..end],
                        "STRICT STOP detail: build entry refused at record"
                    );
                })?;
            if enginehook_telemetry::enabled() {
                let end = entries.get(i + 1).map_or(geometries.len(), |next| next.start);
                count_build(decoded.level, &geometries[decoded.start..end], decoded.flags);
            }
        }
        decoder.finish(native);
        span.end(native);
        Ok(())
    })
}

/// The backend's address and update rules for one decoded entry, checked
/// before anything of the batch is recorded. A refusal logs the entry's
/// addresses (`STRICT STOP detail`): `scratch` is the title's base (site row
/// `rt_scratch_base_3261883`) plus the earlier entries'
/// `align256(prebuild scratch)`, so entry 0 shows the base.
fn check_entry(
    planned: &Planned,
    geometries: &[AccelGeometry],
    index: usize,
    count: u32,
    descs: *const u8,
) -> Result<(), Refusal> {
    let build = AccelBuild {
        dest: planned.entry.dest,
        inputs: plan_inputs(planned.level, geometries, planned.start),
        flags: planned.flags,
        source: planned.entry.source,
        scratch: planned.entry.scratch,
        compacted_size: planned.compacted_size,
    };
    enginehook_d3d12::acceleration::check_build(&build).map_err(backend).inspect_err(|refusal| {
        let level = match planned.level {
            Level::Bottom { .. } => "bottom",
            Level::Top { .. } => "top",
        };
        tracing::error!(
            refusal = refusal.name(),
            entry = index,
            count,
            descs = %format_args!("{:#x}", descs as u64),
            level,
            dest = %format_args!("{:#x}", build.dest),
            scratch = %format_args!("{:#x}", build.scratch),
            source = %format_args!("{:#x}", build.source),
            flags = %format_args!("{:#x}", build.flags),
            "STRICT STOP detail: build entry refused"
        );
    })
}

/// `CopyRaytracingAccelerationStructure(list, dst, src, mode)`: the title
/// copies a compacted structure (mode 1).
///
/// # Safety
/// `list` is the title's console list.
pub unsafe fn copy(list: This, dest: u64, source: u64, mode: u32) {
    count!(COPY_REQUESTS);
    enginehook_telemetry::timed!(COPY_TIME);
    match try_copy(list, dest, source, mode) {
        Ok(()) => count!(COPY_APPLIED),
        Err((refusal, detail)) => stop_with(
            SEAM,
            refusal,
            &[
                ("export", Value::Name("copy")),
                ("dest", hex(dest)),
                ("source", hex(source)),
                ("detail", Value::Name(detail)),
            ],
        ),
    }
}

fn try_copy(list: This, dest: u64, source: u64, mode: u32) -> Result<(), (Refusal, &'static str)> {
    if mode != D3D12_RAYTRACING_ACCELERATION_STRUCTURE_COPY_MODE_COMPACT.0 as u32 {
        return Err((COPY_MODE, "-"));
    }
    enginehook_d3d12::acceleration::check_copy_addresses(dest, source)
        .map_err(|e| (backend(e), "-"))?;
    let native =
        enginehook_d3d12::console::list::raytracing_list(list).map_err(|name| (LIST, name))?;
    capacity::copy(dest, source)?;
    // A top-level destination takes its source's content (`bvh_memory::held`).
    crate::bvh_memory::recorded_copy(dest, source).map_err(|refusal| (refusal, "-"))?;
    #[cfg(feature = "diagnostics")]
    crate::bvh_memory::note_built(list, dest);
    // So do the indices a refit of the copy reads (`static_indices`).
    static_indices::copied(dest, source).map_err(|refusal| (refusal, "-"))?;
    enginehook_d3d12::console::list::time_other(list, native, enginehook_d3d12::console::list::TimeOther::AccelCopy);
    enginehook_d3d12::acceleration::record_copy(native, dest, source, CopyMode::Compact)
        .map_err(|e| (backend(e), "-"))
}
