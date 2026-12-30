//! Seams `create/texture` and `release/texture`.
//!
//! The create seam decodes the engine's texture record and request once into a
//! [`TexturePlan`](enginehook_contract::plan::TexturePlan) ([`decode`]); the
//! native half books it, uploads a linear source once and publishes `+0x20`
//! ([`native`]). The render-target init's console allocation tracker is
//! removed at its decision.
//!
//! The SRV route ([`views`], seam `create/texture-view`): the engine's SRV
//! builders always take their resource arm (device slot `0x90`), never the
//! GPU-address arm (`0x230`) a native texture cannot answer.
//!
//! The arms: D/F (GPU-only, linear source or no content) and E (display
//! targets: ordinary DEFAULT render targets) in [`native`];
//! the textures the CPU writes in [`cpu_written`], [`whole_write`] and
//! [`lock`]; the ones it reads back in [`readback`], [`slot_readback`],
//! [`latest`], [`staged`] and [`photo`]; the video planes in [`plane`]. Each
//! module's header names its decision. Every other arm and shape is a named
//! refusal; there is no default arm.

#[cfg(windows)]
pub mod backing;
pub mod clear;
#[cfg(test)]
mod tests_clear;
pub mod decode;
#[cfg(windows)]
mod call_sites;
pub mod cpu_descriptor;
pub mod cpu_source;
#[cfg(windows)]
pub mod cpu_written;
#[cfg(test)]
mod tests_cpu_source;
#[cfg(test)]
mod tests_live_shapes;
#[cfg(all(test, windows))]
mod tests_call_sites;
#[cfg(windows)]
mod direct;
#[cfg(all(test, windows))]
mod tests_direct;
#[cfg(windows)]
mod hooks;
#[cfg(windows)]
mod install;
#[cfg(windows)]
pub mod latest;
#[cfg(all(test, windows))]
mod tests_latest;
#[cfg(windows)]
pub mod linear_image;
#[cfg(all(test, windows))]
mod tests_linear_image;
#[cfg(windows)]
pub mod lock;
#[cfg(windows)]
mod lock_install;
#[cfg(all(test, windows))]
mod tests_lock;
#[cfg(windows)]
pub mod native;
pub mod photo;
#[cfg(test)]
mod tests_photo;
pub mod producer;
#[cfg(windows)]
pub mod plane;
#[cfg(windows)]
pub mod plane_gate;
#[cfg(all(test, windows))]
mod tests_plane;
#[cfg(windows)]
pub mod readback;
#[cfg(windows)]
pub mod query_records;
#[cfg(windows)]
pub mod slot_clear;
pub mod slot_readback;
#[cfg(all(test, windows))]
mod tests_slot_readback;
#[cfg(all(test, windows))]
mod tests_query_records;
#[cfg(windows)]
pub mod staged;
#[cfg(all(test, windows))]
mod tests_staged;
pub mod record;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_window;
#[cfg(all(test, windows))]
mod tests_install;
#[cfg(all(test, windows))]
pub(crate) mod tests_native;
#[cfg(windows)]
pub mod views;
#[cfg(windows)]
pub mod whole_write;
#[cfg(all(test, windows))]
mod tests_whole_write;
#[cfg(all(test, windows))]
mod tests_views;

#[cfg(windows)]
pub use install::{install, install_table};
pub use install::audit;
/// The unlock row's offline audit (`sites/texture-lock.toml`).
#[cfg(windows)]
pub use lock_install::audit as lock_audit;

use enginehook_contract::refusal::Refusal;

/// Seam of the texture create.
pub const SEAM_CREATE: &str = "create/texture";
/// Seam of the final texture release.
pub const SEAM_RELEASE: &str = "release/texture";

enginehook_telemetry::counters! {
    pub DECODE_REQUESTS = "create/texture/decode-requests";
    pub DECODE_APPLIED = "create/texture/decode-applied";
    pub DECODE_REFUSED = "create/texture/decode-refused";
    pub CREATE_REQUESTS = "create/texture/requests";
    pub CREATE_APPLIED = "create/texture/applied";
    pub CREATE_REFUSED = "create/texture/refused";
    // Creates that carried a linear source uploaded once (bytes).
    pub CREATE_UPLOADED = "create/texture/uploaded-bytes";
    pub RELEASE_REQUESTS = "release/texture/requests";
    pub RELEASE_APPLIED = "release/texture/applied";
    // A release record with no resource: nothing of ours to retire.
    pub RELEASE_SKIPPED = "release/texture/skipped";
    pub RELEASE_REFUSED = "release/texture/refused";
    pub LAZY_CREATE = "create/texture/lazy-create-reached";
    // Calls of the light-depth slot create whose window the caller states is
    // backing only.
    pub BACKING_CALLS = "create/texture/backing-calls";
    // Creates that took the caller's statement (one per call).
    pub BACKING_APPLIED = "create/texture/backing-applied";
    // Calls of the Bink plane creators.
    pub PLANE_CALLS = "create/texture/plane-calls";
    // Creates that took the plane statement (one per call).
    pub PLANE_APPLIED = "create/texture/plane-applied";
    // Calls of the light grid's cell volume create.
    pub CPU_WRITTEN_CALLS = "create/texture/cpu-written-calls";
    // Creates that took the CPU-written statement (one per call).
    pub CPU_WRITTEN_APPLIED = "create/texture/cpu-written-applied";
    // Calls of the creates of the tiled lighting's depth and class target and of
    // the output-size depth.
    pub WHOLE_WRITE_CALLS = "create/texture/whole-write-calls";
    // Creates that took the whole-write statement (one per call).
    pub WHOLE_WRITE_APPLIED = "create/texture/whole-write-applied";
    // Readback children booked at the engine's CPU-address request.
    pub READBACK_CHILDREN = "create/texture/readback-children";
    // Copies the slot promotion gate waited for.
    pub READBACK_WAITS = "create/texture/readback-waits";
    // Promotions of a slot texture no write reached since its last taken
    // copy (the child already holds its content).
    pub READBACK_UNWRITTEN = "create/texture/readback-unwritten";
    // A CPU texel reader asked a texture's CPU address (stopped).
    pub CPU_TEXEL_READER_REACHED = "create/texture/cpu-texel-reader-reached";
    // The DirectStorage page-out asked a texture's CPU address (stopped).
    pub PAGE_OUT_CPU_ADDRESS_REACHED = "create/texture/page-out-cpu-address-reached";
    // Static textures copied once for an engine CPU texel source.
    pub CPU_SOURCE_COPIES = "create/texture/cpu-source-copies";
    pub DIRECT_REQUESTS = "create/texture/queued-arm-requests";
    pub DIRECT_APPLIED = "create/texture/queued-arm-applied";
    pub DIRECT_REFUSED = "create/texture/queued-arm-refused";
    // Render/depth targets created with the engine's optimized clear value,
    // and those with none known at the create decision ([`clear`]).
    pub TARGET_CLEAR_KNOWN = "create/texture/target-clear-known";
    pub TARGET_CLEAR_MISSING = "create/texture/target-clear-missing";
}

/// The record or request slice is shorter than the fields read from it.
pub const RECORD_TRUNCATED: Refusal = Refusal::new("texture-record-truncated");
/// A null record or release record pointer.
pub const RECORD_NULL: Refusal = Refusal::new("texture-record-null");
/// The record does not carry the texture tag 19 (`+0x10 & 0x1F80 == 0x980`).
pub const RECORD_TAG: Refusal = Refusal::new("texture-record-tag");
/// Arm A: the request aliases an existing address (`request+0x20 != 0`).
pub const ALIAS_UNPORTED: Refusal = Refusal::new("texture-alias-unported");
/// A CPU-written (alloc class 1) shape the lock does not answer (target,
/// display, window, MSAA, volume, two-plane or block format).
pub const CPU_WRITE_UNPORTED: Refusal = Refusal::new("texture-cpu-write-unported");
/// A CPU-written (alloc class 1) texture placed on memory the engine's CPU writes (request
/// `+0x10`): the Bink video planes. The decoder fills that memory every video frame; no seam yet
/// moves a decoded frame into a GPU texture at the frame-ready decision.
pub const CPU_WRITE_ENGINE_MEMORY: Refusal = Refusal::new("texture-cpu-write-engine-memory-unported");
/// Alloc class 2 outside arm B, or a readback shape the lock does not
/// answer (as for CPU-written textures).
pub const READBACK_UNPORTED: Refusal = Refusal::new("texture-readback-unported");
/// A readback texture with a source or window: the GPU produces its content.
pub const READBACK_WITH_CONTENT: Refusal = Refusal::new("texture-readback-with-content");
/// A declared view format (`+0x4B`) whose (resource, view) pair the D3D12
/// cast rules do not admit (`enginehook_contract::texture::cast`: a block or
/// planar format, a depth member outside its family, another element size).
pub const VIEW_CAST_INCOMPATIBLE: Refusal = Refusal::new("texture-view-cast-incompatible");
/// A depth-stencil target the engine also asks unordered access for (bind
/// DS + UAV) outside the one proven shape (D32S8 + SRV, 2D, one mip, one
/// slice, one sample), which gets a UAV companion.
pub const DEPTH_UAV_UNPORTED: Refusal = Refusal::new("texture-depth-uav-unported");
/// An alloc class outside the contract's rows (class 3 outside a placed
/// target).
pub const ALLOC_CLASS_UNKNOWN: Refusal = Refusal::new("texture-alloc-class-unknown");
/// No `host_format` row (incl. 121..124 and the UI ramp 1).
pub const UNKNOWN_FORMAT: Refusal = Refusal::new("texture-unknown-format");
/// Zero extent, mips 0 or > 16, array 0, sample index outside the table, a
/// 1D texture with a height, or a kind outside 0..=3.
pub const SHAPE: Refusal = Refusal::new("texture-shape");
/// Window content whose builder layout word names no console mode
/// (`layout_swizzle` answers `None`: a word the builders never write).
pub const SWIZZLE_UNKNOWN: Refusal = Refusal::new("texture-swizzle-unknown");
/// Window content in an XOR (`*_X`/`*_T`) mode: its address needs the
/// authoring console's pipe configuration, which the title never states.
/// Only RT/DS/UAV select XOR modes.
pub const DETILE_XOR_CONTENT: Refusal = Refusal::new("texture-detile-xor-content");
/// Window content whose console layout has no proven walk (the description
/// is outside `Layout::new`, e.g. a 3D `SW_64KB_D`).
pub const DETILE_UNADDRESSABLE: Refusal = Refusal::new("texture-detile-unaddressable");
/// The engine's window is shorter than the console image the layout needs.
pub const DETILE_SOURCE_SIZE: Refusal = Refusal::new("texture-detile-source-size");
/// Content for a two-plane depth/stencil format (20/118).
pub const DEPTH_STENCIL_CONTENT: Refusal = Refusal::new("texture-depth-stencil-content");
/// A target made in a stand-in format (`TextureFlags::stand_in`) with content,
/// a CPU side or a declared view cast: each states the title's own texels.
pub const STAND_IN_SHAPE: Refusal = Refusal::new("texture-stand-in-shape");
/// A CPU read of a target made in a stand-in format: the reader expects the
/// title's own texels.
pub const STAND_IN_READBACK: Refusal = Refusal::new("texture-stand-in-readback");
/// A render target, depth target, UAV or display target with content.
pub const TARGET_WITH_CONTENT: Refusal = Refusal::new("texture-target-with-content");
/// The caller stated the window is backing only, but the texture is not a
/// placed GPU-only target with a window and no source.
pub const BACKING_SHAPE: Refusal = Refusal::new("texture-backing-shape");
/// The caller stated a Bink plane, but the texture is not a placed
/// CPU-written single-mip, single-slice, single-sample 2D texture with a
/// request `+0x10`, no source, no target bit and a non-block format.
pub const PLANE_SHAPE: Refusal = Refusal::new("texture-plane-shape");
/// A backing-only call reached no texture create with a request (or the
/// statement was left unused).
pub const BACKING_NO_CREATE: Refusal = Refusal::new("texture-backing-no-create");
/// A backing-only call inside another one on the same thread.
pub const BACKING_NESTED: Refusal = Refusal::new("texture-backing-nested");
/// A CPU-written statement made while another was still armed.
pub const CPU_WRITTEN_NESTED: Refusal = Refusal::new("texture-cpu-written-nested");
/// The CPU-written call's engine create ran no texture create.
pub const CPU_WRITTEN_NO_CREATE: Refusal = Refusal::new("texture-cpu-written-no-create");
/// The create under a CPU-written statement is not the light grid's shape:
/// a placed class-1 texture with no render/depth bind, no content, one
/// sample, one plane, a non-block format.
pub const CPU_WRITTEN_SHAPE: Refusal = Refusal::new("texture-cpu-written-shape");
/// A whole-write statement made while another was still armed.
pub const WHOLE_WRITE_NESTED: Refusal = Refusal::new("texture-whole-write-nested");
/// The whole-write call's engine create ran no texture create.
pub const WHOLE_WRITE_NO_CREATE: Refusal = Refusal::new("texture-whole-write-no-create");
/// The create under a whole-write statement is not the depth target with UAV
/// companions it is proven for: D32S8 overwritten, D16S8 held, D32 overwritten
/// (or without a UAV).
pub const WHOLE_WRITE_SHAPE: Refusal = Refusal::new("texture-whole-write-shape");
/// Arm C (placed at an engine window) with no window to decode.
pub const PLACED_WITHOUT_WINDOW: Refusal = Refusal::new("texture-placed-without-window");
/// A linear source for a block-compressed format: the engine's row for a block
/// format ("W x bits / 8") is not proven to match block rows, nor its packing
/// of mips below one block.
pub const SOURCE_BLOCK_UNPORTED: Refusal = Refusal::new("texture-source-block-unported");
/// A multisampled texture with a source: no single-sample footprint.
pub const SOURCE_MSAA: Refusal = Refusal::new("texture-source-msaa");
/// The tight source size overflows the address space.
pub const SOURCE_SIZE: Refusal = Refusal::new("texture-source-size");
/// A CPU texel reader asked the CPU address of a texture it reads on the
/// CPU (`sites/texture.toml`, form `cpu-texel-reader-tripwire`): a native
/// texture has none and no readback seam exists for these readers.
pub const CPU_TEXEL_READER_UNPORTED: Refusal = Refusal::new("texture-cpu-texel-reader-unported");
/// The engine's page-out asked a texture's console page addresses: no native
/// meaning is ported.
pub const PAGE_OUT_CPU_ADDRESS_UNPORTED: Refusal = Refusal::new("texture-page-out-cpu-address-unported");
/// The lazy device-object create was reached (`+0x20 == 0`).
pub const LAZY_CREATE_REACHED: Refusal = Refusal::new("texture-lazy-create-reached");
/// The page-in arm asked without the SRV bind: the direct create builds the
/// record's descriptors only with it, the arm always; the equivalence is not
/// proven for that shape.
pub const DIRECT_NO_SRV: Refusal = Refusal::new("texture-queued-arm-without-srv");
pub const DIRECT_KEY_NULL: Refusal = Refusal::new("texture-queued-arm-key-null");
/// A hook ran before the device seam published the owner.
pub const DEVICE_MISSING: Refusal = Refusal::new("texture-device-missing");
/// The install did not run.
pub const NOT_INSTALLED: Refusal = Refusal::new("texture-sites-not-installed");
/// A `+0x20` that is not one of the resources EngineHook published.
pub const UNKNOWN_KEY: Refusal = Refusal::new("texture-unknown-key");
/// The release record carries engine-owned backing: native textures have none.
pub const RECORD_UNRELEASED_OWNED: Refusal = Refusal::new("texture-record-unreleased-owned");
/// The booked host object is not a texture.
pub const HOST_NOT_TEXTURE: Refusal = Refusal::new("texture-host-not-texture");
