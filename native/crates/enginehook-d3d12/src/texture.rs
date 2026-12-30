//! Texture create and the asynchronous upload.
//!
//! Create: one DEFAULT-heap texture placed by the book's
//! [`Allocator`](crate::resource::alloc::Allocator) from a
//! [`TexturePlan`](enginehook_contract::plan::TexturePlan) (render/depth
//! targets and MSAA in their allocator categories). Upload: the bytes
//! are copied once into the uploader's staging ring and the copy is recorded
//! into the uploader's open batch; the call returns the batch's fence value
//! and never waits. The plan's [`Decode`] picks the recorded work:
//!
//! - `Decode::None`: bytes are tightly packed subresource rows; each row is
//!   repacked into the 256-aligned footprint rows (a memcpy of rows, not a
//!   texel transform) and `CopyTextureRegion` lands them.
//! - `Decode::Detile`: the whole console image (every mip, array slice, cube
//!   face and 3D slice) is decoded once by the uploading thread (a large
//!   image split with the [`detile_pool`]), straight into the staging slice
//!   at the copy engine's footprints ([`detile`]), then `CopyTextureRegion` lands each subresource. No
//!   intermediate image, scratch buffer or GPU pass.
//! - `Decode::DepthStencilSplit`: refused by name until its seam is proven.
//!
//! The staging slices live until the batch's fence passes. A texture is
//! created in the layout the engine's barriers start it from and has no legacy
//! state ([`layout`]); an upload moves the subresources it writes into
//! `COPY_DEST` and back to that layout with enhanced barriers (whether it
//! already has content is read and set in the texture's upload order
//! section, `resource::upload_order`); every engine
//! queue GPU-waits on the uploader's fence before its lists run
//! (`console::queue::clocks`), so its first use sees the copy.

pub mod clear;
pub mod companion;
pub mod common_rest;
pub mod cpu;
pub mod cpu_copy;
pub mod detile;
pub mod detile_pool;
pub mod gpu_detile;
pub mod discard;
pub mod layout;
pub mod plane;
pub(crate) mod ptr_table;
pub mod readback;
pub mod residency;
mod resident;
pub mod stored;

#[cfg(test)]
mod tests;
#[cfg(test)]
pub(crate) mod tests_cpu;
#[cfg(test)]
mod tests_cpu_content;
#[cfg(test)]
mod tests_cpu_copy;
#[cfg(test)]
mod tests_detile;
#[cfg(test)]
mod tests_detile_pool;
#[cfg(test)]
mod tests_layout;
#[cfg(test)]
mod tests_companion;
#[cfg(test)]
mod tests_discard;
#[cfg(test)]
mod tests_readback;
#[cfg(test)]
mod tests_plane;
#[cfg(test)]
mod tests_placed;
#[cfg(test)]
mod tests_overwrite;
#[cfg(test)]
mod tests_residency;
#[cfg(test)]
mod tests_clear;
#[cfg(test)]
mod tests_common_rest;
#[cfg(test)]
pub(crate) mod tests_first_use;
#[cfg(all(test, feature = "diagnostics"))]
mod tests_debug_name;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use enginehook_contract::plan::{Decode, Dimension, TextureFlags, TexturePlan, Purpose};
use enginehook_contract::refusal::Refusal;
use enginehook_contract::texture::{self as console, Desc, Layout};
use enginehook_telemetry::{count, counters, timed};
use tracing::error;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_PLACED_SUBRESOURCE_FOOTPRINT, D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION,
    D3D12_RESOURCE_DIMENSION_TEXTURE1D, D3D12_RESOURCE_DIMENSION_TEXTURE2D,
    D3D12_RESOURCE_DIMENSION_TEXTURE3D, D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL,
    D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
    D3D12_RESOURCE_FLAG_DENY_SHADER_RESOURCE, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_FLAGS,
    D3D12_BARRIER_LAYOUT, D3D12_BARRIER_LAYOUT_COMMON, D3D12_BARRIER_LAYOUT_COPY_DEST, D3D12_TEXTURE_BARRIER,
    ID3D12GraphicsCommandList7,
    D3D12_TEXTURE_COPY_LOCATION, D3D12_TEXTURE_COPY_LOCATION_0,
    D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT, D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
    D3D12_TEXTURE_LAYOUT_UNKNOWN, ID3D12Device, ID3D12Resource, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS as UAV,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_SAMPLE_DESC};

pub use resident::Resident;

use crate::resource::alloc::{Allocator, PlacedResource};
use windows::core::Interface;
use crate::resource::stage::PLACEMENT_ALIGNMENT;
use crate::resource::stage::Slice;
use crate::resource::upload::Uploader;

counters! {
    pub TEXTURE_DETILE = "texture/detile";
    pub TEXTURE_DETILE_BYTES = "texture/detile-bytes";
    // Decodes split on the worker pool (count and the caller's wall time),
    // and the jobs other threads ran (the rest ran on the callers).
    pub TEXTURE_DETILE_PARALLEL = "texture/detile-parallel";
    pub TEXTURE_DETILE_HELPED = "texture/detile-helped";
    // Overwrites of a live texture that move its layout (not resting in
    // COMMON): unordered with engine lists already submitted.
    pub TEXTURE_OVERWRITE_RELAYOUT = "texture/overwrite-relayout";
}

/// Why a texture create or upload was refused. Every arm is named; nothing is
/// clamped, defaulted or zero-filled.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextureRefusal {
    /// `Purpose::CpuOnly` has no texture; a CPU-access texture with a shape
    /// its CPU side does not take (MSAA, render/depth/UAV, display, or an
    /// upload into a readback texture).
    Purpose,
    /// A zero extent, a mip count outside 1..=16, a zero array/depth, or a
    /// sample count D3D12 does not define.
    Shape,
    /// The host format is `DXGI_FORMAT_UNKNOWN`.
    Format,
    /// `D3D12_HEAP_FLAG_ALLOW_DISPLAY` is a heap flag: a placed texture in a
    /// shared heap cannot carry it. Display targets are ordinary render
    /// targets; a plan that still asks
    /// for the flag is refused, never silently dropped.
    DisplayHeap,
    /// A multisampled texture has no single-sample footprint to upload.
    MsaaUpload,
    /// `Decode::DepthStencilSplit` is not ported.
    DepthStencilSplit,
    /// A console-image load that does not cover the whole resource: the
    /// image is decoded once, every subresource together.
    DetileShape,
    /// The upload's subresource range is outside the texture.
    Subresources,
    /// The byte count is not the one the decode needs.
    SourceSize,
    /// `Layout::new` refused the description, or the format has no row.
    LayoutInvalid,
    /// `GetCopyableFootprints` answered an unusable footprint/row/span.
    Footprint,
    /// An XOR (`*_X`/`*_T`) console mode with content: its address depends
    /// on the authoring console's pipe configuration, which the title never
    /// states.
    DetileXor,
    /// The upload-heap staging buffer could not be created or mapped.
    Staging,
    /// Allocator/list/barrier/copy recording failed.
    CopyRecord,
    /// An upload into a render-target, depth or UAV-capable texture: the GPU
    /// writes it on the engine queues, whose barriers are not tracked here,
    /// so the layout a copy would start from is unknown.
    GpuWritten,
    /// The engine's initial layout needs a resource flag the plan does not
    /// set (`layout::layout_unsupported`).
    InitialLayoutFlags,
    /// The upload list has no `ID3D12GraphicsCommandList7` (no enhanced
    /// barriers): a title texture takes no legacy barrier.
    EnhancedBarriers,
}

impl TextureRefusal {
    pub const fn name(self) -> &'static str {
        match self {
            TextureRefusal::Purpose => "texture-purpose-unported",
            TextureRefusal::Shape => "texture-shape",
            TextureRefusal::Format => "texture-format-unknown",
            TextureRefusal::DisplayHeap => "texture-display-heap-unported",
            TextureRefusal::MsaaUpload => "texture-msaa-upload",
            TextureRefusal::DepthStencilSplit => "texture-depth-stencil-split-unported",
            TextureRefusal::DetileShape => "texture-detile-shape",
            TextureRefusal::Subresources => "texture-subresources",
            TextureRefusal::SourceSize => "texture-source-size",
            TextureRefusal::LayoutInvalid => "texture-layout-invalid",
            TextureRefusal::Footprint => "texture-footprint",
            TextureRefusal::DetileXor => "texture-detile-xor-content",
            TextureRefusal::Staging => "texture-staging",
            TextureRefusal::CopyRecord => "texture-copy-record",
            TextureRefusal::GpuWritten => "texture-upload-gpu-written",
            TextureRefusal::InitialLayoutFlags => "texture-initial-layout-flags",
            TextureRefusal::EnhancedBarriers => "texture-upload-no-enhanced-barriers",
        }
    }

    pub const fn refusal(self) -> Refusal {
        Refusal::new(self.name())
    }

    fn log(self, operation: &'static str) -> Self {
        error!(seam = "enginehook-d3d12/texture", operation, why = self.name(), "refused by name");
        self
    }
}

impl From<TextureRefusal> for Refusal {
    fn from(why: TextureRefusal) -> Self {
        why.refusal()
    }
}

/// One native texture: the DEFAULT-heap resource placed by the allocator, the
/// description it was created with, the layout it was created in and whether
/// an upload gave it content. Released and its range returned on drop; the book drops it
/// only after the fence that retires it.
pub struct HostTexture {
    placed: Option<PlacedResource>,
    allocator: Arc<Allocator>,
    desc: D3D12_RESOURCE_DESC,
    /// The layout the texture was created in, the engine's own starting
    /// layout ([`layout::host_layout`]). A texture the engine never writes is
    /// moved only by the uploader, which returns it here after every copy, so
    /// this is the layout the next upload starts from.
    rest: D3D12_BARRIER_LAYOUT,
    /// An upload gave the texture content (set while recording, in the
    /// texture's upload order section).
    content: AtomicBool,
    /// The mips whose content a producer wrote, with their proofs ([`Resident`]).
    resident: Resident,
    /// The CPU-written staging or the readback buffer (`cpu::CpuSide`).
    cpu: cpu::CpuSide,
    /// The UAV companions of a depth target the engine writes through UAVs
    /// ([`companion`]): depth plane, then stencil plane; freed with the
    /// texture.
    companion: Option<Box<PlacedResource>>,
    stencil_companion: Option<Box<PlacedResource>>,
    /// The pair (or the copied kind) is published in [`companion`].
    paired: bool,
}

impl HostTexture {
    /// The CPU-access side: `None` for a GPU-only texture.
    pub fn cpu(&self) -> &cpu::CpuSide {
        &self.cpu
    }

    /// The published resource: the texture, or for a readback texture the
    /// READBACK buffer the engine copies into and reads.
    pub fn resource(&self) -> &ID3D12Resource {
        match &self.cpu {
            cpu::CpuSide::Readback(r) => r.resource(),
            cpu::CpuSide::Source(s) => s.resource(),
            _ => &self.placed.as_ref().expect("a live texture holds its resource").resource,
        }
    }

    /// The allocation the texture is placed in (`None` for a texture that
    /// is only a CPU-side readback or copy source, or once released).
    pub fn allocation(&self) -> Option<&crate::resource::alloc::Allocation> {
        self.placed.as_ref().map(|p| &p.allocation)
    }

    /// Bytes behind the CPU pointer the create published (staging or
    /// readback), 0 for a GPU-only texture.
    pub fn mapped_len(&self) -> u64 {
        match &self.cpu {
            cpu::CpuSide::Write(w) => w.mapped_len(),
            cpu::CpuSide::Plane(p) => p.mapped_len(),
            cpu::CpuSide::Readback(r) => r.mapped_len(),
            cpu::CpuSide::Source(s) => s.mapped_len(),
            cpu::CpuSide::None => 0,
        }
    }

    /// Bytes the texture holds: its placed allocation plus its CPU side.
    /// Read by failure reports only.
    pub fn bytes(&self) -> u64 {
        self.placed.as_ref().map_or(0, |p| p.allocation.size()) + self.mapped_len()
    }

    /// The layout the texture was created in and every upload leaves it in.
    pub fn layout(&self) -> D3D12_BARRIER_LAYOUT {
        self.rest
    }

    fn set_content(&self) {
        self.content.store(true, Ordering::Release);
    }

    /// Whether an earlier upload gave the texture content: the next upload
    /// overwrites what engine lists may read.
    pub fn has_content(&self) -> bool {
        self.content.load(Ordering::Acquire)
    }

    /// The mips whose content this texture holds ([`Resident`]).
    pub fn resident(&self) -> &Resident {
        &self.resident
    }

    /// Whether the GPU may write the texture on the engine queues
    /// (render target, depth or UAV): its state there is not this record's.
    pub fn gpu_written(&self) -> bool {
        let writes = D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET | D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL | UAV;
        self.desc.Flags.0 & writes.0 != 0
    }

    /// Whether an engine queue may write the texture. A GPU-write flag says
    /// so, except on a CPU-written texture (`cpu::CpuWrite`), whose content
    /// comes only from the CPU: the light grid's cell volume keeps the
    /// engine's UAV bind, but no GPU work writes it, and a barrier into a
    /// layout the GPU writes stops by name (`console::list::barrier_common`).
    pub(crate) fn engine_written(&self) -> bool {
        self.gpu_written() && !matches!(self.cpu, cpu::CpuSide::Write(_))
    }

    /// The layout an upload starts from: `None` before the first content
    /// (the copy starts from `UNDEFINED`), else the created layout.
    ///
    /// A UAV or render target's initial content lands once, at its create,
    /// before the engine holds it: no engine barrier has moved it yet, so the
    /// copy starts from `UNDEFINED` and ends in the created layout like any
    /// other texture (a whole-texture copy also initialises a placed RT; the
    /// adapter records no discard for it). Refused
    /// (`texture-upload-gpu-written`): any later upload into a GPU-written
    /// texture (the engine's own barriers move it, so its layout at the copy
    /// is not this record's), and any upload into a depth target.
    fn upload_start(&self) -> Result<Option<D3D12_BARRIER_LAYOUT>, TextureRefusal> {
        let depth = D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL;
        if self.desc.Flags.0 & depth.0 != 0 || (self.gpu_written() && self.has_content()) {
            return Err(TextureRefusal::GpuWritten);
        }
        Ok(self.has_content().then_some(self.rest))
    }

    /// The layout a CPU write's copy starts from (`cpu::CpuWrite::commit`);
    /// it ends in the created one, `COMMON` for every CPU-written texture
    /// ([`layout::host_layout`]).
    ///
    /// Without a GPU-write flag: [`Self::upload_start`]. A one-subresource
    /// texture that keeps a UAV bind (the light grid's cell volume): the
    /// created layout at every fill, never `UNDEFINED` (no discard under a
    /// list that reads it). No engine barrier moves it ([`common_rest`]).
    /// Refused (`texture-upload-gpu-written`): any other GPU-written one.
    pub(crate) fn cpu_write_start(&self) -> Result<Option<D3D12_BARRIER_LAYOUT>, TextureRefusal> {
        if !self.gpu_written() {
            return self.upload_start();
        }
        let targets = D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET | D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL;
        if self.desc.Flags.0 & targets.0 != 0 || self.subresources() != 1 || self.rest != D3D12_BARRIER_LAYOUT_COMMON {
            return Err(TextureRefusal::GpuWritten);
        }
        Ok(Some(self.rest))
    }

    pub fn desc(&self) -> &D3D12_RESOURCE_DESC {
        &self.desc
    }

    /// Subresources the texture has (mips times array size; 3D has one slice).
    pub fn subresources(&self) -> u32 {
        let slices = if self.desc.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE3D {
            1
        } else {
            u32::from(self.desc.DepthOrArraySize)
        };
        u32::from(self.desc.MipLevels) * slices
    }

    /// Subresources `first..first + count` as an upload record touches them.
    pub(crate) fn region(&self, first: u32, count: u32) -> crate::resource::upload::Region {
        crate::resource::upload::Region::subresources(u32::from(self.desc.MipLevels), first, count)
    }
}

impl Drop for HostTexture {
    fn drop(&mut self) {
        // The CPU side is unmapped and returned first; then the texture.
        let side = match &mut self.cpu {
            cpu::CpuSide::Write(w) => w.take_staging(),
            cpu::CpuSide::Readback(r) => r.take_buffer(),
            cpu::CpuSide::Source(s) => s.take_buffer(),
            // A committed buffer: unmapped and released with the side.
            cpu::CpuSide::Plane(_) | cpu::CpuSide::None => None,
        };
        if let (cpu::CpuSide::Write(_) | cpu::CpuSide::Plane(_), Some(placed)) = (&self.cpu, &self.placed) {
            common_rest::unregister(placed.resource.as_raw() as usize);
        }
        if let (true, Some(placed)) = (self.paired, &self.placed) {
            companion::unregister(placed.resource.as_raw() as usize);
        }
        let companions = self.companion.take().into_iter().chain(self.stencil_companion.take()).map(|placed| *placed);
        for placed in side.into_iter().chain(companions).chain(self.placed.take()) {
            if let Err(refusal) = self.allocator.free_placed(placed) {
                // The range came from this allocator and is freed once: a
                // refusal here is a bookkeeping defect, never a GPU hazard.
                error!(why = refusal.name(), "enginehook texture: range not returned");
            }
        }
    }
}

impl std::fmt::Debug for HostTexture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HostTexture").field("desc", &self.desc).finish()
    }
}

fn dimension(d: Dimension) -> D3D12_RESOURCE_DIMENSION {
    match d {
        Dimension::Texture1D => D3D12_RESOURCE_DIMENSION_TEXTURE1D,
        Dimension::Texture2D => D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Dimension::Texture3D => D3D12_RESOURCE_DIMENSION_TEXTURE3D,
    }
}

fn resource_flags(flags: TextureFlags) -> D3D12_RESOURCE_FLAGS {
    let mut out = D3D12_RESOURCE_FLAG_NONE;
    for (on, flag) in [
        (flags.render_target, D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET),
        (flags.depth_stencil, D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL),
        (flags.unordered_access, UAV),
        (flags.deny_shader_resource, D3D12_RESOURCE_FLAG_DENY_SHADER_RESOURCE),
    ] {
        if on {
            out |= flag;
        }
    }
    out
}

/// The `D3D12_RESOURCE_DESC` a plan names, after the shape admission. Pure.
pub fn texture_desc(plan: &TexturePlan) -> Result<D3D12_RESOURCE_DESC, TextureRefusal> {
    let s = plan.shape;
    let cpu_access = matches!(plan.purpose, Purpose::Upload { .. } | Purpose::Readback);
    // A CPU-written texture (`Upload`, lock -> staging -> copy) is an
    // ordinary DEFAULT texture: it may keep the engine's UAV bind (the light
    // grid's cell volume, bind 0x188). The other CPU sides are their own
    // resources (readback buffer, persistent plane): no target there.
    let uav_ok = plan.purpose == (Purpose::Upload { persistent_map: false });
    let target = plan.flags.render_target
        || plan.flags.depth_stencil
        || (plan.flags.unordered_access && !uav_ok);
    if plan.purpose == Purpose::CpuOnly
        || (cpu_access && (s.samples != 1 || target || plan.flags.display || plan.decode != Decode::None))
    {
        return Err(TextureRefusal::Purpose);
    }
    if s.width == 0
        || s.height == 0
        || s.depth_or_array == 0
        || s.mips == 0
        || s.mips > 16
        || !matches!(s.samples, 1 | 2 | 4 | 8 | 16)
    {
        return Err(TextureRefusal::Shape);
    }
    if plan.format == 0 {
        return Err(TextureRefusal::Format);
    }
    Ok(D3D12_RESOURCE_DESC {
        Dimension: dimension(s.dimension),
        Alignment: 0,
        Width: u64::from(s.width),
        Height: s.height,
        DepthOrArraySize: s.depth_or_array,
        MipLevels: s.mips,
        Format: DXGI_FORMAT(plan.format as i32),
        SampleDesc: DXGI_SAMPLE_DESC { Count: s.samples, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
        Flags: resource_flags(plan.flags),
    })
}

/// Creates the one DEFAULT-heap texture for `plan`, placed by `allocator`
/// (the plan's optimized clear value for a target, never zero-filled: a GPU-produced target
/// gets its content from the engine's own clears and draws). An `Upload`
/// texture also gets its GPU-upload staging ([`cpu::CpuWrite`]); a
/// `Readback` texture is only its READBACK buffer in the host footprint
/// ([`cpu::Readback`]): no GPU texture exists for it.
pub fn create_texture(allocator: &Arc<Allocator>, plan: &TexturePlan) -> Result<HostTexture, Refusal> {
    let desc = texture_desc(plan).map_err(|e| e.log("create"))?;
    if plan.flags.display {
        return Err(TextureRefusal::DisplayHeap.log("create").refusal());
    }
    let subresources = {
        let slices = if desc.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE3D { 1 } else { u32::from(desc.DepthOrArraySize) };
        u32::from(desc.MipLevels) * slices
    };
    // The engine's linear upload source: the buffer is the whole object.
    if plan.flags.copy_source {
        if plan.purpose != (Purpose::Upload { persistent_map: false }) {
            return Err(TextureRefusal::Purpose.log("create").refusal());
        }
        let source = cpu::CopySource::new(allocator, &desc, subresources)?;
        return Ok(HostTexture {
            placed: None,
            allocator: Arc::clone(allocator),
            desc,
            rest: D3D12_BARRIER_LAYOUT_COMMON,
            content: AtomicBool::new(false),
            resident: Resident::default(),
            cpu: cpu::CpuSide::Source(Box::new(source)),
            companion: None,
            stencil_companion: None,
            paired: false,
        });
    }
    if plan.purpose == Purpose::Readback {
        let targets = if plan.flags.latest_readback { readback::TARGETS as u32 } else { 1 };
        let readback = cpu::Readback::new(allocator, &desc, subresources, targets)?;
        return Ok(HostTexture {
            placed: None,
            allocator: Arc::clone(allocator),
            desc,
            rest: D3D12_BARRIER_LAYOUT_COMMON,
            content: AtomicBool::new(false),
            resident: Resident::default(),
            cpu: cpu::CpuSide::Readback(Box::new(readback)),
            companion: None,
            stencil_companion: None,
            paired: false,
        });
    }
    let cpu = match plan.purpose {
        Purpose::Upload { persistent_map: false } => {
            cpu::CpuSide::Write(Box::new(cpu::CpuWrite::new(allocator, &desc, subresources)?))
        }
        Purpose::Upload { persistent_map: true } => {
            cpu::CpuSide::Plane(Box::new(plane::CpuPlane::new(allocator.device(), &desc, subresources)?))
        }
        _ => cpu::CpuSide::None,
    };
    // Created in the engine's starting layout ([`layout`]); a declared view
    // format makes the resource castable to it.
    let rest = layout::host_layout(plan);
    if layout::layout_unsupported(plan, rest) {
        error!(seam = "enginehook-d3d12/texture", layout = ?plan.layout, flags = ?plan.flags, "initial layout");
        return Err(TextureRefusal::InitialLayoutFlags.refusal());
    }
    let cast = (plan.cast != 0).then_some(DXGI_FORMAT(plan.cast as i32));
    // The engine's optimized clear value for a render/depth target
    // ([`clear`]): the title's clears of it take the fast-clear path.
    let clear_value = clear::clear_value(plan, &desc);
    let placed = allocator.create_placed_texture(&desc, rest, cast, clear_value.as_ref());
    let placed = placed
        .inspect_err(|r| error!(seam = "enginehook-d3d12/texture", why = r.name(), "placed texture refused"))?;
    if let Some(row) = clear::census(plan, clear_value.is_some()) {
        if clear_value.is_some() {
            count!(clear::TARGET_CLEAR_GIVEN);
        } else {
            count!(clear::TARGET_CLEAR_NONE);
        }
        clear::note_target(placed.resource.as_raw() as usize, clear_value.and(plan.clear), row);
    }
    let mut host = HostTexture {
        placed: Some(placed),
        allocator: Arc::clone(allocator),
        desc,
        rest,
        content: AtomicBool::new(false),
        resident: Resident::default(),
        cpu,
        companion: None,
        stencil_companion: None,
        paired: false,
    };
    if plan.flags.uav_companion.any() {
        // Dropping `host` on a refusal frees what was placed (and unregisters
        // nothing: the pair is published last).
        create_companion(allocator, plan, &mut host)?;
    }
    if matches!(host.cpu, cpu::CpuSide::Write(_) | cpu::CpuSide::Plane(_)) {
        // The engine's barriers name its own layouts: they are translated.
        common_rest::register(host.resource().as_raw() as usize, layout::named(plan.layout))
            .inspect_err(|r| error!(seam = "enginehook-d3d12/texture", why = r.name(), "common rest refused"))?;
    }
    Ok(host)
}

/// Places the UAV companions of a depth target the engine writes through
/// UAVs (the kind's depth companion format, R8_UINT for the stencil plane
/// when the plan names one; same size and slices) and publishes them ([`companion`]). Refuses any shape
/// but the proven one (`texture-uav-companion-shape`).
fn create_companion(allocator: &Arc<Allocator>, plan: &TexturePlan, host: &mut HostTexture) -> Result<(), Refusal> {
    count!(companion::COMPANION_REQUESTS);
    let s = plan.shape;
    let kind = plan.flags.uav_companion;
    let proven = plan.flags.depth_stencil
        && !plan.flags.unordered_access
        && Some(plan.format) == kind.target_format()
        && plan.cast == 0
        && plan.purpose == Purpose::GpuOnly
        && s.dimension == Dimension::Texture2D
        && s.mips == 1
        && (s.depth_or_array == 1 || kind.arrays())
        && s.samples == 1;
    let base = host.desc;
    let place = |format: u32| {
        let desc = D3D12_RESOURCE_DESC { Format: DXGI_FORMAT(format as i32), Flags: UAV, ..base };
        allocator
            .create_placed_texture(&desc, layout::companion_layout(plan), None, None)
            .inspect_err(|r| error!(seam = "enginehook-d3d12/texture", why = r.name(), format, "uav companion refused"))
    };
    let result = (|| {
        if !proven {
            error!(seam = "enginehook-d3d12/texture", format = plan.format, ?s, ?kind, "uav companion shape");
            return Err(companion::SHAPE);
        }
        if !kind.copied() {
            let depth_format = kind.companion_format().ok_or(companion::SHAPE)?;
            host.companion = Some(Box::new(place(depth_format)?));
        }
        if kind.stencil() {
            host.stencil_companion = Some(Box::new(place(companion::STENCIL_FORMAT)?));
        }
        let raw = |p: &Option<Box<PlacedResource>>| p.as_ref().map_or(0, |p| p.resource.as_raw() as usize);
        let slices = u32::from(s.depth_or_array);
        companion::register(host.resource().as_raw() as usize, raw(&host.companion), raw(&host.stencil_companion), kind, slices)
            .inspect_err(|r| error!(seam = "enginehook-d3d12/texture", why = r.name(), "uav companion pair refused"))
    })();
    match result {
        Ok(()) => {
            host.paired = true;
            count!(companion::COMPANION_APPLIED);
        }
        Err(_) => {
            count!(companion::COMPANION_REFUSED);
            // Not published: the drop must not unregister another pair.
            for placed in host.companion.take().into_iter().chain(host.stencil_companion.take()) {
                if let Err(refusal) = host.allocator.free_placed(*placed) {
                    error!(why = refusal.name(), "enginehook texture: companion range not returned");
                }
            }
        }
    }
    result
}

/// The console layout a `Decode::Detile` plan names. An XOR mode is refused:
/// it has no address without the authoring console's pipe configuration.
pub fn console_layout(plan: &TexturePlan) -> Result<Layout, TextureRefusal> {
    let Decode::Detile { swizzle } = plan.decode else {
        return Err(TextureRefusal::LayoutInvalid);
    };
    if swizzle.xor() {
        return Err(TextureRefusal::DetileXor);
    }
    let format = console::format(plan.format).ok_or(TextureRefusal::LayoutInvalid)?;
    let dimension = match plan.shape.dimension {
        Dimension::Texture1D => console::Dimension::Tex1d,
        Dimension::Texture2D => console::Dimension::Tex2d,
        Dimension::Texture3D => console::Dimension::Tex3d,
    };
    let desc = Desc {
        dimension,
        width: plan.shape.width,
        height: plan.shape.height,
        depth: u32::from(plan.shape.depth_or_array),
        mips: u32::from(plan.shape.mips),
        element_bytes: format.bytes,
        block: format.block,
        samples: plan.shape.samples,
        swizzle,
    };
    Layout::new(&desc).map_err(|_| TextureRefusal::LayoutInvalid)
}

/// The console layout of the plan's chain from mip `top` on: the 2D (array)
/// descriptor with its extent shifted by `top` and `mips - top` mips, the
/// shape the engine's cube arm gives a streamed cube's block (mips `-= mip`).
/// `top` 0 is [`console_layout`]. A shift that drops texels (an extent not a
/// multiple of `1 << top`) or a 1D/3D chain is `texture-detile-shape`.
pub fn console_chain_layout(plan: &TexturePlan, top: u32) -> Result<Layout, TextureRefusal> {
    let layout = console_layout(plan)?;
    if top == 0 {
        return Ok(layout);
    }
    let desc = layout.desc.chain(top).ok_or(TextureRefusal::DetileShape)?;
    Layout::new(&desc).map_err(|_| TextureRefusal::LayoutInvalid)
}

fn copyable(
    device: &ID3D12Device,
    desc: &D3D12_RESOURCE_DESC,
    first: u32,
    count: u32,
) -> Result<(Vec<D3D12_PLACED_SUBRESOURCE_FOOTPRINT>, Vec<u32>, Vec<u64>, u64), TextureRefusal> {
    let mut footprints = vec![D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default(); count as usize];
    let mut rows = vec![0u32; count as usize];
    let mut row_bytes = vec![0u64; count as usize];
    let mut total = 0u64;
    // SAFETY: the output arrays have `count` entries.
    unsafe {
        device.GetCopyableFootprints(
            desc,
            first,
            count,
            0,
            Some(footprints.as_mut_ptr()),
            Some(rows.as_mut_ptr()),
            Some(row_bytes.as_mut_ptr()),
            Some(&mut total),
        );
    }
    if total == 0 || total == u64::MAX || rows.contains(&0) {
        return Err(TextureRefusal::Footprint);
    }
    Ok((footprints, rows, row_bytes, total))
}

fn copy_location(
    resource: &ID3D12Resource,
    placed: Option<D3D12_PLACED_SUBRESOURCE_FOOTPRINT>,
    subresource: u32,
) -> D3D12_TEXTURE_COPY_LOCATION {
    // The location borrows the resource without taking a COM reference; the
    // caller keeps `resource` alive across the recording call.
    // SAFETY: bit-copy of the interface pointer, never dropped.
    let held = unsafe { std::mem::transmute_copy::<ID3D12Resource, std::mem::ManuallyDrop<Option<ID3D12Resource>>>(resource) };
    match placed {
        Some(f) => D3D12_TEXTURE_COPY_LOCATION {
            pResource: held,
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: f },
        },
        None => D3D12_TEXTURE_COPY_LOCATION {
            pResource: held,
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: subresource },
        },
    }
}

/// Uploads `bytes` into `host` according to the plan's decode and returns the
/// fence value that proves the copy complete. Never waits.
pub fn upload_texture(
    uploader: &Uploader,
    host: &HostTexture,
    plan: &TexturePlan,
    bytes: &[u8],
    first: u32,
    count: u32,
) -> Result<u64, Refusal> {
    upload_texture_chain(uploader, host, plan, bytes, 0, first, count)
}

/// [`upload_texture`] from the console image of the chain from mip `top` on
/// ([`console_chain_layout`]): subresources `first..first + count` are mips
/// `top..` of one array slice, read from that image's mips `0..`.
pub fn upload_texture_chain(
    uploader: &Uploader,
    host: &HostTexture,
    plan: &TexturePlan,
    bytes: &[u8],
    top: u32,
    first: u32,
    count: u32,
) -> Result<u64, Refusal> {
    upload_inner(uploader, host, plan, bytes, top, first, count).inspect_err(|e| {
        error!(seam = "enginehook-d3d12/texture", why = e.name(), "upload refused by name");
    })
}

fn upload_inner(
    uploader: &Uploader,
    host: &HostTexture,
    plan: &TexturePlan,
    bytes: &[u8],
    top: u32,
    first: u32,
    count: u32,
) -> Result<u64, Refusal> {
    if plan.shape.samples != 1 {
        return Err(TextureRefusal::MsaaUpload.refusal());
    }
    if plan.purpose == Purpose::Readback {
        // The GPU writes a readback texture; the CPU never uploads into it.
        return Err(TextureRefusal::Purpose.refusal());
    }
    // A copy source has no GPU texture (its resource is the upload buffer):
    // the engine fills it through its lock only. Every creator of one
    // (bind 0x100, class 1) passes no request, so
    // a create source for it is an unported shape, never a copy into a buffer.
    if matches!(host.cpu(), cpu::CpuSide::Source(_)) {
        return Err(TextureRefusal::Purpose.refusal());
    }
    // A UAV or render target's initial content is admitted (see
    // `upload_start`); depth targets never take an upload.
    if plan.flags.depth_stencil {
        return Err(TextureRefusal::GpuWritten.refusal());
    }
    let total_subs = host.subresources();
    if count == 0 || first.checked_add(count).is_none_or(|end| end > total_subs) {
        return Err(TextureRefusal::Subresources.refusal());
    }
    let device = uploader.device();
    let console = match plan.decode {
        Decode::DepthStencilSplit => return Err(TextureRefusal::DepthStencilSplit.refusal()),
        Decode::None if top == 0 => false,
        Decode::None => return Err(TextureRefusal::DetileShape.refusal()),
        // The whole image, or (streamed upgrades)
        // a mip range of one array slice (subresource `mip + slice * mips`);
        // from a reduced chain, mips `top..` only.
        Decode::Detile { .. } => {
            let whole = top == 0 && first == 0 && count == total_subs;
            let mips = u32::from(plan.shape.mips);
            if !whole && (mips == 0 || first % mips < top || first % mips + count > mips) {
                return Err(TextureRefusal::DetileShape.refusal());
            }
            true
        }
    };
    let (footprints, rows, row_bytes, span) = copyable(device, host.desc(), first, count)?;
    let mut lease = uploader.lease_for(host.resource(), host.region(first, count), crate::resource::upload::Class::Visible).on(upload_route(host));
    let mut stage = lease.alloc(span, PLACEMENT_ALIGNMENT).map_err(|_| TextureRefusal::Staging.refusal())?;
    if console {
        detile_into_stage(plan, bytes, &mut stage, top, first, &footprints, &rows, &row_bytes)?;
    } else {
        pack_rows(bytes, &mut stage, &footprints, &rows, &row_bytes)?;
    }
    let record = |list: &crate::resource::upload::UploadList<'_>| record_copies(list, host, &stage, first, &footprints);
    // Whether the texture already holds content is read in the texture's
    // upload order section, where `record_copies` gives it content: two
    // concurrent first uploads never both record as first content.
    uploader.record_live(lease, || host.has_content(), record)
}

/// The barriers that move the subresources `first..first + count` of
/// `destination` into the copy layout and back to `rest` (the layout the
/// copy must leave). Before the first content (`start` is `None`) and for a
/// write of every subresource, one barrier covers the whole resource (from
/// `UNDEFINED` before the first content: the copy is the content). A later
/// partial write (a streamed mip upgrade) names only the subresources it
/// writes.
///
/// An overwrite (`start` is `Some`) of a texture resting in `COMMON` (every
/// streamed slot texture) copies in `COMMON` ([`layout::copy_layout`]): the
/// barriers order the copy inside the upload list only and change no
/// layout, so engine lists that still read the texture on any queue never
/// see a layout move. An
/// overwrite that must move a live layout (`start` is not `COMMON`, or a
/// different end layout) is counted `texture/overwrite-relayout`.
pub(crate) fn upload_barriers(
    destination: &ID3D12Resource,
    whole: bool,
    first: u32,
    count: u32,
    start: Option<D3D12_BARRIER_LAYOUT>,
    rest: D3D12_BARRIER_LAYOUT,
) -> (Vec<D3D12_TEXTURE_BARRIER>, Vec<D3D12_TEXTURE_BARRIER>) {
    let copy = layout::copy_layout(rest, D3D12_BARRIER_LAYOUT_COPY_DEST);
    if start.is_some_and(|s| s != copy || s != rest) {
        count!(TEXTURE_OVERWRITE_RELAYOUT);
        #[cfg(feature = "telemetry")]
        crate::measure::relayout::overwritten(destination, start.unwrap_or_default(), rest);
    }
    let all = whole || start.is_none();
    let ranges = || (first..first + if all { 1 } else { count }).map(|n| if all { layout::ALL } else { layout::one(n) });
    let to_copy = ranges().map(|r| layout::to_copy(destination, start, copy, r)).collect();
    let back = ranges().map(|r| layout::from_copy(destination, copy, rest, r)).collect();
    (to_copy, back)
}

/// A texture barrier on a copy-queue record: texture records stay on the
/// direct queue (enhanced texture barriers on a copy list failed
/// `Close` on hardware). A routing
/// fault, never a fallback.
pub const COPY_LIST_BARRIER: Refusal = Refusal::new("upload-copy-list-barrier");

/// Refuses, before any list call, any texture barrier when `list` executes
/// on the copy queue ([`COPY_LIST_BARRIER`]).
pub(crate) fn check_upload_barriers(
    list: &crate::resource::upload::UploadList<'_>,
    barriers: &[D3D12_TEXTURE_BARRIER],
) -> Result<(), Refusal> {
    if list.engine() == crate::resource::upload::Engine::Copy && !barriers.is_empty() {
        return Err(COPY_LIST_BARRIER);
    }
    Ok(())
}

/// The upload queue for records that write or read `host`
/// ([`layout::copy_queue_texture`]).
pub(crate) fn upload_route(host: &HostTexture) -> crate::resource::upload::Engine {
    layout::copy_queue_texture(host.layout(), host.engine_written())
}

/// Whether `list` is a copy-queue record: the caller then records its copies
/// and no barrier of any kind. What must follow an earlier copy of the same
/// value runs in an execute call of its own (`resource::upload_order`).
pub(crate) fn copy_queue_record(list: &crate::resource::upload::UploadList<'_>) -> bool {
    list.engine() == crate::resource::upload::Engine::Copy
}

/// Records texture barriers on the upload list's enhanced-barrier interface
/// (`texture-upload-no-enhanced-barriers` without one; a barrier a copy
/// list cannot hold is [`COPY_LIST_BARRIER`]).
pub(crate) fn record_texture_barriers(
    list: &crate::resource::upload::UploadList<'_>,
    barriers: &[D3D12_TEXTURE_BARRIER],
) -> Result<(), Refusal> {
    check_upload_barriers(list, barriers)?;
    let list7: ID3D12GraphicsCommandList7 =
        list.raw().cast().map_err(|_| TextureRefusal::EnhancedBarriers.refusal())?;
    layout::record(&list7, barriers);
    Ok(())
}

/// `Decode::None`: tightly packed subresource rows repacked into the
/// footprint rows (a memcpy of rows).
fn pack_rows(
    bytes: &[u8],
    stage: &mut Slice,
    footprints: &[D3D12_PLACED_SUBRESOURCE_FOOTPRINT],
    rows: &[u32],
    row_bytes: &[u64],
) -> Result<(), Refusal> {
    // Tight source size: row bytes times rows times depth, per subresource.
    let mut need = 0u64;
    for ((f, &r), &rb) in footprints.iter().zip(rows).zip(row_bytes) {
        need += rb * u64::from(r) * u64::from(f.Footprint.Depth.max(1));
    }
    if need != bytes.len() as u64 {
        return Err(TextureRefusal::SourceSize.refusal());
    }
    let mut tight = Vec::with_capacity(footprints.len());
    let mut placements = Vec::with_capacity(footprints.len());
    let mut src = 0usize;
    for ((f, &r), &rb) in footprints.iter().zip(rows).zip(row_bytes) {
        let (rb, depth, pitch) = (rb as usize, f.Footprint.Depth.max(1), f.Footprint.RowPitch as usize);
        let s = console::Subresource { mip: 0, slice: 0, offset: src, width: 0, height: r, depth, row_pitch: rb, depth_pitch: rb * r as usize };
        src += s.bytes();
        tight.push(s);
        placements.push(console::Placement { offset: f.Offset as usize, row_pitch: pitch, depth_pitch: pitch * r as usize });
    }
    detile_pool::pack_placed(bytes, &tight, stage.bytes_mut(), &placements)
}

/// `Decode::Detile`: the console image decoded once, straight into the
/// staging at the copy engine's footprints. `bytes` is exactly the layout's
/// console image; for a mip range only those mips' bytes are read.
#[allow(clippy::too_many_arguments)]
fn detile_into_stage(
    plan: &TexturePlan,
    bytes: &[u8],
    stage: &mut Slice,
    top: u32,
    first: u32,
    footprints: &[D3D12_PLACED_SUBRESOURCE_FOOTPRINT],
    rows: &[u32],
    row_bytes: &[u64],
) -> Result<(), Refusal> {
    let layout = console_chain_layout(plan, top)?;
    if layout.size != bytes.len() as u64 {
        return Err(TextureRefusal::SourceSize.refusal());
    }
    let first = chain_subresource(plan, top, first);
    let placements = detile::placements(&layout, first, footprints, rows, row_bytes)?;
    timed!(TEXTURE_DETILE);
    count!(TEXTURE_DETILE_BYTES, bytes.len());
    detile_pool::detile_placed(&layout, bytes, first, footprints.len() as u32, stage.bytes_mut(), &placements)
}

/// Host subresource `first` (`mip + slice * mips`, `mip >= top`) as the
/// subresource of the chain from `top` (`mip - top + slice * (mips - top)`).
pub fn chain_subresource(plan: &TexturePlan, top: u32, first: u32) -> u32 {
    let mips = u32::from(plan.shape.mips);
    if top == 0 || mips == 0 {
        return first;
    }
    first / mips * (mips - top) + first % mips - top
}

/// Records the copies of one load: the texture into `COPY_DEST`, one
/// `CopyTextureRegion` per subresource from the staging footprints, then the
/// read state its first consumer binds it in.
fn record_copies(
    list: &crate::resource::upload::UploadList<'_>,
    host: &HostTexture,
    stage: &Slice,
    first: u32,
    footprints: &[D3D12_PLACED_SUBRESOURCE_FOOTPRINT],
) -> Result<Option<crate::resource::upload::Scratch>, Refusal> {
    let destination = host.resource();
    let base = stage.offset();
    // Read and set in the texture's upload order section: uploads to one
    // texture execute in record order, so each starts from the state the
    // last left. Every check
    // runs before the first list call (a refusal after it is a STRICT STOP).
    let start = host.upload_start()?;
    let count = footprints.len() as u32;
    let whole = first == 0 && count == host.subresources();
    let (to_copy, to_read) = upload_barriers(destination, whole, first, count, start, host.layout());
    // A copy-queue record (COMMON rest, never GPU-written) takes no texture
    // barrier: copy access in COMMON needs no layout transition.
    let copy_queue = copy_queue_record(list);
    if !copy_queue {
        // Both brackets before the first list call.
        check_upload_barriers(list, &to_read)?;
        record_texture_barriers(list, &to_copy)?;
    }
    for (i, f) in footprints.iter().enumerate() {
        let to = copy_location(destination, None, first + i as u32);
        let mut placed = *f;
        placed.Offset += base;
        let from = copy_location(stage.resource(), Some(placed), 0);
        // SAFETY: both resources outlive the recording; the footprint was
        // produced for this destination's description. The locations borrow
        // the COM pointers and are never dropped.
        unsafe { list.raw().CopyTextureRegion(&to, 0, 0, 0, &from, None) };
    }
    if !copy_queue {
        record_texture_barriers(list, &to_read)?;
    }
    host.set_content();
    Ok(None)
}
