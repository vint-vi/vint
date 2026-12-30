//! The ray-tracing build pipelines, compiled while the title loads.
//!
//! Two sets of compute pipelines stand behind the title's first build:
//!
//! - ours, the decode pass ([`super::decode`]);
//! - the driver's own builder. D3D12 has no call to create it: the AMD driver
//!   compiles a builder program when a list first records a build that needs
//!   it, on the recording thread, at the barrier that ends the batch (stack
//!   samples of one run: 2.9 s, the first 0.2 s in our
//!   two creates, the rest under `ResourceBarrier` after the builds).
//!
//! [`start`] does both on one thread at device open. The driver's part is
//! asked for the only way there is: the builds the title makes ([`BOTTOM`],
//! [`TOP`]) are recorded, through the same code, on a list that is closed and
//! dropped. **The list is never submitted**: no GPU work, no content, nothing
//! the title or the book sees. Its addresses lie in buffers of this module that
//! live for the call, because recording wants valid ones, one for each kind of
//! use: a list is checked as it is recorded, and a range that is read and one
//! that is written cannot share a buffer.
//!
//! Nothing depends on it: a build recorded before it ends, or of a kind not
//! listed, compiles what it lacks as before. A failure here is logged by name
//! and changes nothing else; the title's own build then meets the same cause
//! and stops with its own refusal.

use std::time::Instant;

use enginehook_contract::accel::{
    ACCEL_FLAG_ALLOW_COMPACTION as COMPACTION, ACCEL_FLAG_ALLOW_UPDATE as UPDATE,
    ACCEL_FLAG_PERFORM_UPDATE, ACCEL_FLAG_PREFER_FAST_BUILD as FAST_BUILD,
    ACCEL_FLAG_PREFER_FAST_TRACE as FAST_TRACE, AccelBuild, AccelDecode, AccelGeometry,
    AccelGeometryFlags, AccelIndex, AccelInputs, AccelPacked, AccelQuantized, AccelTriangles,
};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_COMMAND_LIST_TYPE_DIRECT, D3D12_HEAP_TYPE_DEFAULT, D3D12_RAYTRACING_TIER_1_0,
    D3D12_RESOURCE_BARRIER, D3D12_RESOURCE_BARRIER_TYPE_UAV, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
    D3D12_RESOURCE_STATE_COMMON, D3D12_RESOURCE_STATE_RAYTRACING_ACCELERATION_STRUCTURE,
    D3D12_RESOURCE_STATES, ID3D12CommandAllocator, ID3D12Device, ID3D12Device5,
    ID3D12GraphicsCommandList4, ID3D12PipelineState, ID3D12Resource,
};
use windows::core::Interface;

use super::decode::{self, DecodePlace, Decoder};
use super::{CopyMode, NativeDescs, record_copy};
use crate::device::DeviceInfo;
use crate::error::{Error, Result, Step, hr};

/// `D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_MINIMIZE_MEMORY`.
const MINIMIZE_MEMORY: u32 = 0x10;

/// The bottom-level flags the title's writers produce (contract), the ones
/// seen first: static meshes, the rehydrated world, updatable meshes.
const BOTTOM: [u32; 8] = [
    FAST_TRACE | COMPACTION,
    FAST_TRACE | MINIMIZE_MEMORY,
    FAST_TRACE | UPDATE,
    FAST_BUILD | UPDATE,
    UPDATE,
    FAST_TRACE | UPDATE | COMPACTION,
    FAST_BUILD | UPDATE | COMPACTION,
    FAST_TRACE,
];
const TOP: [u32; 3] = [FAST_TRACE, FAST_BUILD, 0];

/// The recorded mesh: about the title's mean build. Never read.
const VERTICES: u32 = 4096;
const TRIANGLES: u32 = 4096;
/// `DXGI_FORMAT_R32G32B32_FLOAT` and `DXGI_FORMAT_R16_UINT`.
const FLOAT3: u32 = 6;
const R16_UINT: u32 = 0x39;
/// Bytes of each input or output range; every one the recorded commands name
/// fits.
const RANGE: u64 = 256 * 1024;
/// Ranges the decode writes: positions and indices.
const DECODED: u64 = 2;

/// Starts the thread. A device without ray tracing has nothing to compile.
pub fn start(device: &ID3D12Device, info: &DeviceInfo) {
    if info.raytracing_tier.0 < D3D12_RAYTRACING_TIER_1_0.0 {
        return;
    }
    let device = device.clone();
    let spawned = std::thread::Builder::new().name("enginehook-rt-warm".to_owned()).spawn(move || {
        let _ = crate::workers::place_current(crate::workers::Work::Background);
        let begin = Instant::now();
        let done = warm(&device);
        let ms = begin.elapsed().as_millis() as u64;
        match done {
            Ok(decode_ms) => tracing::info!(ms, decode_ms, "ray-tracing build pipelines compiled during loading"),
            Err(error) => tracing::warn!(ms, %error, "ray-tracing build pipelines not all compiled during loading"),
        }
    });
    if let Err(error) = spawned {
        tracing::warn!(%error, "ray-tracing warm-up thread not started");
    }
}

/// A buffer of this module, known to the address check
/// while it lives (a freed booked buffer may have had its address).
struct Buffer(ID3D12Resource);

impl Buffer {
    fn new(device: &ID3D12Device, state: D3D12_RESOURCE_STATES, bytes: u64) -> Result<Self> {
        let flags = D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS;
        let resource = super::resource::create_buffer(device, D3D12_HEAP_TYPE_DEFAULT, state, flags, bytes)?;
        #[cfg(feature = "diagnostics")]
        crate::measure::va_check::block_created(&resource, 0);
        Ok(Self(resource))
    }

    fn va(&self) -> u64 {
        // SAFETY: a live buffer.
        unsafe { self.0.GetGPUVirtualAddress() }
    }
}

#[cfg(feature = "diagnostics")]
impl Drop for Buffer {
    fn drop(&mut self) {
        crate::measure::va_check::block_destroyed(&self.0);
    }
}

/// The decode outputs, one range each.
struct Place<'a> {
    decoded: &'a Buffer,
    next: u64,
}

impl DecodePlace for Place<'_> {
    fn reserve(&mut self, bytes: u64) -> Result<(ID3D12Resource, u64)> {
        debug_assert!(bytes <= RANGE && self.next < DECODED * RANGE);
        let at = self.next;
        self.next += RANGE;
        Ok((self.decoded.0.clone(), self.decoded.va() + at))
    }
}

/// The mesh with both sources still to decode, all at `source`.
fn mesh(source: u64) -> AccelGeometry {
    AccelGeometry::Triangles(AccelTriangles {
        vertex_buffer: source,
        vertex_stride: decode::POSITION_BYTES,
        vertex_count: VERTICES,
        vertex_format: FLOAT3,
        index: Some(AccelIndex { buffer: source, format: R16_UINT, count: 3 * TRIANGLES }),
        transform: None,
        flags: AccelGeometryFlags { opaque: true, no_duplicate_any_hit: false },
        decode: AccelDecode {
            positions: Some(AccelQuantized { vertices: source + 128, stride: 8, header: source }),
            indices: Some(AccelPacked { buffer: source, flip: false }),
        },
    })
}

/// The title's own barrier after a batch: the point at which the driver
/// turns the builds before it into its dispatches.
fn batch_end(list: &ID3D12GraphicsCommandList4) {
    let barrier = D3D12_RESOURCE_BARRIER { Type: D3D12_RESOURCE_BARRIER_TYPE_UAV, ..Default::default() };
    // SAFETY: a UAV barrier that names no resource (all accesses).
    unsafe { list.ResourceBarrier(&[barrier]) };
}

/// Creates the decode pipelines and records every listed build on a list
/// that is dropped unsubmitted. Answers the milliseconds of the first part.
pub(super) fn warm(device: &ID3D12Device) -> Result<u64> {
    let begin = Instant::now();
    decode::prepare(device)?;
    let decode_ms = begin.elapsed().as_millis() as u64;

    let no_dxr = |_| Error::Unsupported { step: Step::AccelerationStructure, shape: "raytracing-device" };
    let device5: ID3D12Device5 = device.cast().map_err(no_dxr)?;
    let mut descs = NativeDescs::new();
    // Sizes come from counts and formats only; any address does.
    let mut shaped = [mesh(RANGE)];
    decode::prebuild_shape(&mut shaped)?;
    let bottom_inputs = AccelInputs::BottomLevel(&shaped);
    let top_inputs = AccelInputs::TopLevel { instance_descs: RANGE, count: 1 };
    let (mut result, mut scratch) = (0, 0);
    let bottom = BOTTOM.iter().map(|&flags| (&bottom_inputs, flags));
    for (inputs, flags) in bottom.chain(TOP.iter().map(|&flags| (&top_inputs, flags))) {
        let sizes = descs.prebuild(&device5, inputs, flags)?;
        result = sizes.result.max(result);
        scratch = sizes.scratch.max(sizes.update_scratch).max(scratch);
    }
    let result = result.next_multiple_of(RANGE);
    // The mesh and the instance, only read; the decode's outputs, written, then
    // read; the scratch and the compacted size after it, only written.
    let source = Buffer::new(device, D3D12_RESOURCE_STATE_COMMON, RANGE)?;
    let decoded = Buffer::new(device, D3D12_RESOURCE_STATE_COMMON, DECODED * RANGE)?;
    let compacted_size_at = scratch.next_multiple_of(RANGE);
    let written = Buffer::new(device, D3D12_RESOURCE_STATE_COMMON, compacted_size_at + RANGE)?;
    let built = Buffer::new(device, D3D12_RESOURCE_STATE_RAYTRACING_ACCELERATION_STRUCTURE, 2 * result)?;
    let (dest, compacted) = (built.va(), built.va() + result);

    // Dropped before the buffers it names.
    let step = Step::AccelerationStructure;
    let _doing = enginehook_telemetry::doing::enter(enginehook_telemetry::doing::Doing::CommandOther);
    // SAFETY: plain creations on a live device.
    let allocator: ID3D12CommandAllocator =
        hr(step, unsafe { device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT) })?;
    crate::machine::memory::shared_ledger::object(crate::machine::memory::shared_ledger::Item::OtherAllocators, &allocator, 0);
    let list: ID3D12GraphicsCommandList4 = hr(step, unsafe {
        device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None::<&ID3D12PipelineState>)
    })?;

    let mut geometries = [mesh(source.va())];
    let mut decoder = Decoder::new();
    decoder.record(device, &list, &mut geometries, &mut Place { decoded: &decoded, next: 0 })?;
    let mut build = |inputs, flags: u32, from: u64| {
        let compacting = flags & COMPACTION != 0 && from == 0;
        let build = AccelBuild {
            dest,
            inputs,
            flags,
            source: from,
            scratch: written.va(),
            compacted_size: compacting.then(|| written.va() + compacted_size_at),
        };
        descs.record_build(&list, &build)
    };
    for flags in BOTTOM {
        build(AccelInputs::BottomLevel(&geometries), flags, 0)?;
        batch_end(&list);
        if flags & UPDATE != 0 {
            // The title refits in place.
            build(AccelInputs::BottomLevel(&geometries), flags | ACCEL_FLAG_PERFORM_UPDATE, dest)?;
            batch_end(&list);
        }
    }
    decoder.finish(&list);
    record_copy(&list, compacted, dest, CopyMode::Compact)?;
    for flags in TOP {
        build(AccelInputs::TopLevel { instance_descs: source.va(), count: 1 }, flags, 0)?;
        batch_end(&list);
    }
    // SAFETY: an open list; closed so the driver finishes it, never executed.
    hr(step, unsafe { list.Close() })?;
    Ok(decode_ms)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// On WARP: every listed build records and the list closes without an
    /// error, twice, and the pipelines the title's first decode asks for
    /// are there.
    #[test]
    fn every_listed_build_records_on_warp() {
        let _pipelines = crate::acceleration::tests::decode_pipelines();
        let device = crate::texture::gpu_detile::tests::warp_device();
        let info = DeviceInfo::from_device(&device).expect("the device reports its facts");
        assert!(info.raytracing_tier.0 >= D3D12_RAYTRACING_TIER_1_0.0, "WARP traces rays");
        warm(&device).expect("the builds record");
        warm(&device).expect("and again");
        decode::prepare(&device).expect("the decode pipelines");
        // SAFETY: a live device.
        assert!(unsafe { device.GetDeviceRemovedReason() }.is_ok());
    }

    /// The debug layer checks a list as it is recorded, so it judges this one
    /// too: every range is read or written in a state its buffer has.
    #[test]
    #[ignore = "makes its own device factory with the debug layer: run alone"]
    fn the_recorded_builds_are_clean_on_the_warp_debug_layer() {
        let _pipelines = crate::acceleration::tests::decode_pipelines();
        let (device, info) = crate::texture::tests_first_use::debug_warp();
        warm(&device).expect("the builds record");
        assert_eq!(crate::texture::tests_first_use::problems(&info), Vec::<String>::new());
    }

    #[test]
    fn the_listed_flags_are_distinct_and_none_asks_for_both_preferences() {
        for (i, flags) in BOTTOM.iter().enumerate() {
            assert!(!BOTTOM[..i].contains(flags));
            assert!(flags & FAST_TRACE == 0 || flags & FAST_BUILD == 0);
        }
        assert!(TOP.iter().all(|flags| flags & (UPDATE | COMPACTION) == 0), "a top level is never refit");
    }
}
