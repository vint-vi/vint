//! The host operations a graphics backend performs, as one native D3D12
//! foundation.
//!
//! This crate is the backend: it owns the host device, its command queues and
//! the fence that proves a queue's work finished. It carries **no** engine
//! seam, no portable resource contract and no emulation: a caller hands it a
//! decision already decoded into a plan, and it executes that plan against
//! D3D12. It never re-inspects the engine record, flags, bytes or address to
//! choose a case.
//!
//! Every failure is a named [`Error`]. There is no default adapter that
//! silently replaces a missing one, no software device standing in for a real
//! one, no runtime switch and no "original if unavailable" branch: a host
//! operation that cannot run answers the error whose name says why.
//!
//! # The modules
//!
//! - [`device`]: a D3D12 device on an adapter the caller selected.
//! - [`queue`]: a direct and a copy command queue.
//! - [`command`]: a direct and a copy command allocator and list. A list is
//!   created closed, and the caller submits it through the queue's one
//!   execute path.
//! - [`fence`]: signal on a queue, wait for a value, with named errors when a
//!   value cannot be waited on or the wait is not confirmed.
//! - [`object`]: the COM object base — the vtable prefix, the refcount and the
//!   `E_NOTIMPL` slots — for a wrapper that stands in place of a host object:
//!   the console device, queue, list, allocator and fence of [`console`].
//! - [`heap`], [`resource`], [`descriptor`], [`present`], [`pipeline`],
//!   [`acceleration`], [`texture`]: the plan types and host operations of the
//!   resource, descriptor, present, pipeline and texture paths. Each module
//!   states what it executes and what it refuses by name.
//! - [`residency`]: the card's DXGI budget and the residency priority of
//!   GPU-written memory.
//!
//! Tests are split by what they need: the policy, plan and validation tests run
//! device-free, the others on the software device of `enginehook_contract::test_card`;
//! the few that need the card are `card_test!`s, run only with the user's permission.

#![deny(unsafe_op_in_unsafe_fn)]

// Text to the console goes through the privacy filter.
#[allow(unused_imports)]
#[macro_use(print, println, eprint, eprintln)]
extern crate enginehook_contract;

#[cfg(not(windows))]
compile_error!(
    "enginehook-d3d12 is a host backend: it builds only for Windows targets"
);

mod error;
pub use error::{Error, Result, Step};

/// Whether this crate was built for tests: a program made with it (`cargo
/// test` builds the product's binary too) translates and names its caches in
/// its own way, and refuses to play.
pub const TEST_BUILD: bool = cfg!(any(test, feature = "test-vendor-ags"));

pub mod acceleration;
#[cfg(feature = "amd")]
mod ags;
/// AMD Anti-Lag 2 through the Radeon driver's own interface.
pub mod antilag;
/// A small timed piece of work at the start, where the build has one.
mod card_probe;
pub mod command;
/// The console objects the title holds, on the object base: device, queue,
/// command list, allocator and fence.
pub mod console;
pub mod descriptor;
pub mod device;
#[cfg(feature = "amd")]
mod driver_cache;
pub mod dxbc;
pub mod gpu_build;
mod wine;
pub mod target_format;
/// What measures and explains the GPU work.
pub mod measure;
pub mod fence;
pub mod frame;
// VINT, 2026-12-30. Generate paced FSR 2x pictures on the native direct queue.
pub mod framegen;
// VINT, 2026-12-30. Shared scene and presentation HDR calibration.
pub mod hdr;
pub mod locks;
pub mod machine;
pub mod heap;
/// The object base a native device or list wrapper answers with: the COM
/// prefix, the refcount, `QueryInterface`/`AddRef`/`Release`, and the table of
/// `E_NOTIMPL` slots behind an unported method.
pub mod object;
pub mod overlay;
pub mod picture;
pub mod pipeline;
pub mod present;
pub mod queue;
// VINT, 2026-12-30. Direct-queue reflection denoising and Beer guides.
mod fidelityfx;
pub mod ray_regeneration;
pub mod removal;
pub mod resource;
/// PC residency: the card's budget and the residency priority of GPU-written
/// memory.
pub mod residency;
/// Stored content into GPU resources: DirectStorage with GPU GDeflate.
pub mod storage;
pub mod texture;
mod thread_name;
/// Tests only: releases GPU waits on CPU-signalled fences at test end.
#[cfg(test)]
pub(crate) mod test_gpu_release;
/// Tests only: a crash ends the test process without an error window.
#[cfg(test)]
mod test_process;
/// Temporal upscaling: the FidelityFX SDK host (FSR 4).
pub mod upscale;
/// The one CPU worker pool: streaming decode, detile and cache compression.
pub mod workers;
