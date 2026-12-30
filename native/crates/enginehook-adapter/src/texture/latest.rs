//! The exposure readback pairs: two 1x1 render targets the GPU writes and the
//! CPU reads one engine frame later, with no wait.
//!
//! - **Decision (create)**: the engine's two calls (rows `exposure_create_*`,
//!   form `latest-readback-create`) state class 2 and bind 0x100 (CPU read) for
//!   a render target, with a 16-byte initial texel (`request = {src, 16}`).
//!   [`exposure_create`] runs the engine's own create, then books one
//!   `Purpose::Readback` buffer of `host::TARGETS` copy targets
//!   ([`attach_latest`]), writes the create's texel into each and publishes it
//!   (`enginehook_d3d12::texture::readback::register_latest`). The texture
//!   stays GPU-only in VRAM.
//! - **Copy**: at the engine's own barrier that ends each write (render target
//!   -> state 259, `SHADER_RESOURCE`), which the engine's tracker batches and
//!   flushes with both layouts named (`console::list::barrier_readback`); a
//!   copy never lands on the newest completed target (`host::next_target`). The
//!   engine's end-of-write step only marks a pending byte and copies a staged
//!   pair (class 0); at it the batched transition may not be flushed, so the
//!   native layout there is unknown and no copy is recorded there.
//! - **Read** (read mode, subresource 0): [`lock_rows`] answers the newest
//!   target whose copy completed on the direct queue, or the create's texel
//!   before any did. Never a wait (the title has none before this lock), never
//!   a target in flight. The last completed content stays readable however far
//!   behind the GPU is, as in the console's one buffer.
//! - **Retirement**: the parent's final release releases the child
//!   (`super::readback::release_child`).
//!
//! The sibling pairs of the same reader (two pairs each) hold class-0 GPU
//! textures with the engine's own arm-B readback staging (bind 0x100). The
//! engine makes those four pairs; its entry (row `exposure_pairs_145bca590`,
//! form `latest-readback-pairs`) states that every create under it is such a
//! staging read latest-completed: [`staging_pairs`] arms [`take`], the create
//! decodes `TextureFlags::latest_readback` (the targets in the one READBACK
//! buffer) and [`register_staging`] publishes it; afterwards every pair with a
//! staging must hold one. The engine's own copy into it at its end of write
//! (after its transition 280) lands in the next target
//! (`console::list::copy_readback`); the read is [`lock_rows`].

use std::sync::atomic::{AtomicUsize, Ordering};

use enginehook_contract::plan::{BufferFlags, BufferPlan, Plan, Purpose};
use enginehook_contract::refusal::{Refusal, Value};
use enginehook_core::resources::{QueueUse, ReadbackChild};
use enginehook_d3d12::resource::HostResource;
use enginehook_d3d12::texture::cpu::Rows;
use enginehook_d3d12::texture::readback as host;
use enginehook_telemetry::count;
use windows::Win32::Graphics::Direct3D12::ID3D12Resource;
use windows::core::Interface;

use super::lock::{READBACK_FORMAT, READBACK_LAYOUT, console_rows};
use super::record::Record;
use super::{DEVICE_MISSING, NOT_INSTALLED, UNKNOWN_KEY};
use crate::device::{self, DeviceOwner};

enginehook_telemetry::counters! {
    pub LATEST_CREATES = "create/texture/latest-readback-creates";
    pub LATEST_READS = "lock/texture/latest-readback-reads";
    pub LATEST_DECLINED = "lock/texture/latest-readback-declined";
}

/// The create's arguments or the created texture are not the stated shape
/// (class 2, bind 0x100, a one-mip 1x1 single-slice 2D texture).
pub const SHAPE: Refusal = Refusal::new("texture-latest-readback-shape");
/// The create's request names no initial texel.
pub const NO_INITIAL: Refusal = Refusal::new("texture-latest-readback-initial-missing");
/// A lock that writes: the CPU only reads these textures.
pub const LOCK_WRITE: Refusal = Refusal::new("texture-latest-readback-lock-write");
/// A lock of a subresource other than 0 (the textures have one).
pub const SUBRESOURCE: Refusal = Refusal::new("texture-latest-readback-subresource");
/// The direct queue's completed value could not be read.
pub const CLOCK: Refusal = Refusal::new("texture-latest-readback-clock");
/// The copy targets are this far apart (D3D12 texture placement alignment).
pub const TARGET_ALIGN: u64 = 512;

/// The row's build facts (`sites/texture.toml`, form `latest-readback-create`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CreateFacts {
    pub callee: usize,
    /// The class and bind the caller states.
    pub class: u8,
    pub bind: u32,
}

static CALLEE: AtomicUsize = AtomicUsize::new(0);
static STATED: std::sync::OnceLock<(u8, u32)> = std::sync::OnceLock::new();

/// Publishes the facts before the rows are patched.
pub(super) fn set_facts(facts: CreateFacts) {
    let _ = STATED.set((facts.class, facts.bind));
    CALLEE.store(facts.callee, Ordering::Release);
}

/// The caller's arguments are the stated ones. Pure.
pub fn args_ok(stated: (u8, u32), class: u64, bind: u64) -> bool {
    class as u8 == stated.0 && bind as u32 == stated.1
}

/// The created texture is the one-mip 1x1 single-slice 2D shape. Pure.
pub fn texture_ok(width: u64, height: u32, depth: u16, mips: u16) -> bool {
    width == 1 && height == 1 && depth == 1 && mips == 1
}

/// Bytes between the two copy targets: one target holds `row_pitch * rows`
/// bytes, aligned to [`TARGET_ALIGN`]. Pure.
pub fn target_stride(row_pitch: u32, rows: u32) -> Option<u32> {
    u64::from(row_pitch).checked_mul(u64::from(rows))?.checked_next_multiple_of(TARGET_ALIGN)?.try_into().ok()
}

/// The texture of an engine holder: `*(*(holder + 8) + 0x20)`.
///
/// # Safety
/// `holder` is null or the holder the engine just returned.
unsafe fn holder_resource(holder: usize) -> Option<usize> {
    if holder == 0 {
        return None;
    }
    // SAFETY: by this function's contract; each pointer checked before use.
    unsafe {
        let record = ((holder + 8) as *const usize).read();
        if record == 0 {
            return None;
        }
        match ((record + 0x20) as *const usize).read() {
            0 => None,
            resource => Some(resource),
        }
    }
}

/// Books `resource`'s readback child of [`host::TARGETS`] targets, writes
/// `initial` into each and publishes it. Rolls its own booking back on failure.
pub(super) fn attach_latest(owner: &DeviceOwner, resource: usize, initial: &[u8]) -> Result<(), Refusal> {
    let parent = owner.keys().get(resource).ok_or(UNKNOWN_KEY)?;
    let raw = resource as *mut std::ffi::c_void;
    // SAFETY: a resource the create seam published and the keys map holds.
    let texture = unsafe { ID3D12Resource::from_raw_borrowed(&raw) }.ok_or(SHAPE)?;
    let (child, total) = host::footprint(owner.backend().device(), texture, host::Rows::Footprint)?;
    if initial.len() as u64 != total {
        return Err(NO_INITIAL);
    }
    let stride = target_stride(child.row_pitch, child.height).ok_or(SHAPE)?;
    let plan = Plan::Buffer(BufferPlan {
        size: host::TARGETS as u64 * u64::from(stride),
        stride: 0,
        flags: BufferFlags::default(),
        purpose: Purpose::Readback,
    });
    let book = owner.book();
    let (key, published) = book.create(plan)?;
    let tie = ReadbackChild { parent, child: key, mapped: published.mapped, row_pitch: child.row_pitch, rows: child.height, last_copy: 0 };
    let done = (|| {
        // Mapped memory the GPU has not been given: written in place.
        book.with(key, |host, _| match host {
            HostResource::Buffer(buffer) => {
                (0..host::TARGETS as u64).try_for_each(|target| buffer.copy_in(target * u64::from(stride), initial))
            }
            _ => Err(super::HOST_NOT_TEXTURE),
        })??;
        book.readback().attach(tie)?;
        let latest = host::Child { buffer: published.resource as *mut _, slot_stride: stride, mapped: published.mapped, ..child };
        host::set_direct_clock(owner.frame().timeline());
        host::register_latest(raw, latest, true).inspect_err(|_| {
            book.readback().detach(parent);
        })
    })();
    if let Err(refusal) = done {
        let _ = book.release(key, QueueUse::NONE);
        return Err(refusal);
    }
    count!(LATEST_CREATES);
    Ok(())
}

type Create = extern "system" fn(u64, u64, u64, u64, u64, u64, u64, u64, u64) -> u64;

/// Replaces the engine's call: the engine's own create, then the texture's
/// readback child holding the request's texel.
#[allow(clippy::too_many_arguments)]
pub extern "system" fn exposure_create(
    a1: u64,
    a2: u64,
    a3: u64,
    a4: u64,
    a5: u64,
    request: u64,
    class: u64,
    a8: u64,
    bind: u64,
) -> u64 {
    let args = [
        ("request", Value::Hex(request)),
        ("class", Value::U(class & 0xFF)),
        ("bind", Value::Hex(bind & 0xFFFF_FFFF)),
    ];
    let callee = CALLEE.load(Ordering::Acquire);
    let Some(&stated) = STATED.get().filter(|_| callee != 0) else { super::call_sites::stop_located(NOT_INSTALLED, &args) };
    if !args_ok(stated, class, bind) || request == 0 {
        super::call_sites::stop_located(SHAPE, &args);
    }
    // SAFETY: the engine's function, verified against the rows' rel32; same nine
    // arguments.
    let engine: Create = unsafe { std::mem::transmute::<usize, Create>(callee) };
    let holder = engine(a1, a2, a3, a4, a5, request, class, a8, bind) as usize;
    let Some(owner) = device::owner() else { super::call_sites::stop_located(DEVICE_MISSING, &args) };
    // SAFETY: the holder the engine just returned.
    let Some(resource) = (unsafe { holder_resource(holder) }) else {
        super::call_sites::stop_located(SHAPE, &[args[0], ("holder", Value::Hex(holder as u64))])
    };
    let fields = [args[0], ("holder", Value::Hex(holder as u64)), ("resource", Value::Hex(resource as u64))];
    let raw = resource as *mut std::ffi::c_void;
    // SAFETY: the native texture the create seam published at `+0x20`.
    let Some(texture) = (unsafe { ID3D12Resource::from_raw_borrowed(&raw) }) else {
        super::call_sites::stop_located(SHAPE, &fields)
    };
    // SAFETY: a live resource.
    let d = unsafe { texture.GetDesc() };
    if !texture_ok(d.Width, d.Height, d.DepthOrArraySize, d.MipLevels) {
        super::call_sites::stop_located(SHAPE, &fields);
    }
    // SAFETY: the request the caller built on its stack: `+0` the texel source,
    // read before it returns.
    let src = unsafe { (request as *const u64).read_unaligned() } as usize;
    if src == 0 {
        super::call_sites::stop_located(NO_INITIAL, &fields);
    }
    let texel_bytes = enginehook_contract::texture::format(d.Format.0 as u32).map_or(0, |f| f.bytes as usize);
    // SAFETY: the engine's texel source holds one texel of the format (the
    // create seam uploaded the same bytes).
    let initial = unsafe { std::slice::from_raw_parts(src as *const u8, texel_bytes) };
    if let Err(refusal) = attach_latest(owner, resource, initial) {
        super::call_sites::stop_located(refusal, &fields);
    }
    holder as u64
}

/// The rows a CPU read of a latest-completed child gets: the newest target
/// whose copy completed by `completed`, in the console layout the reader
/// expects; `Ok(None)` when a staging has had no copy complete yet (the
/// engine's own lock failure, `host::declines`). `None` when
/// `resource` has no such child.
pub(super) fn lock_rows(
    owner: &DeviceOwner,
    record: &Record,
    resource: usize,
    mode: u8,
    sub: u32,
) -> Option<Result<Option<Rows>, Refusal>> {
    if !host::is_latest(resource as *mut _) {
        return None;
    }
    Some((|| {
        if mode != 1 {
            return Err(LOCK_WRITE);
        }
        if sub != 0 {
            return Err(SUBRESOURCE);
        }
        let completed = owner.frame().timeline().completed().map_err(|_| CLOCK)?;
        if host::declines(resource as *mut _, completed) {
            count!(LATEST_DECLINED);
            enginehook_telemetry::once! {
                tracing::info!(resource, completed, "readback staging read before its first copy completed: the lock fails (the engine's own branch)");
            }
            return Ok(None);
        }
        let (child, offset) = host::read_offset(resource as *mut _, completed).ok_or(UNKNOWN_KEY)??;
        let element = enginehook_contract::texture::format(u32::from(record.format)).ok_or(READBACK_FORMAT)?.bytes;
        if console_rows(record, element, 0) != Some((0, child.row_pitch)) {
            return Err(READBACK_LAYOUT);
        }
        if child.mapped == 0 {
            return Err(UNKNOWN_KEY);
        }
        let size = u64::from(child.row_pitch) * u64::from(child.height);
        count!(LATEST_READS);
        Ok(Some(Rows { ptr: child.mapped + offset as usize, offset, row_pitch: child.row_pitch, slice_pitch: size, size }))
    })())
}

/// A create under the pairs' statement that is not an arm-B readback (class
/// 2, bind 0x100) of one subresource.
pub const STAGING_SHAPE: Refusal = Refusal::new("texture-latest-staging-shape");
/// A pair with a staging the statement's creates did not make.
pub const STAGING_MISSING: Refusal = Refusal::new("texture-latest-staging-missing");
/// The pairs' call nested in itself.
pub const STAGING_NESTED: Refusal = Refusal::new("texture-latest-staging-nested");

/// The pairs row's build facts (`sites/texture.toml`, form
/// `latest-readback-pairs`): pair `i` at `object + first + i * stride`, its
/// staging record at `pair + staging`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PairFacts {
    pub first: usize,
    pub stride: usize,
    pub pairs: usize,
    pub staging: usize,
}

static PAIRS: std::sync::OnceLock<PairFacts> = std::sync::OnceLock::new();
pub static ORIGINAL_PAIRS: AtomicUsize = AtomicUsize::new(0);

thread_local! {
    static ARMED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Arms the statement on this thread; `false` when one is already armed.
pub(super) fn arm() -> bool {
    ARMED.with(|armed| !armed.replace(true))
}

/// Disarms the statement on this thread.
pub(super) fn disarm() {
    ARMED.with(|armed| armed.set(false));
}

/// Publishes the facts before the row is patched.
pub(super) fn set_pairs(facts: PairFacts) {
    let _ = PAIRS.set(facts);
}

/// Whether the create running now on this thread is under the statement
/// (every create under it takes it).
pub fn take() -> bool {
    ARMED.with(|armed| armed.get())
}

/// The staging records of the pairs at `object` (null where a pair has none).
///
/// # Safety
/// `object` is the engine's live pair object.
unsafe fn stagings(facts: &PairFacts, object: usize) -> Vec<usize> {
    (0..facts.pairs)
        // SAFETY: by this function's contract.
        .map(|i| unsafe { ((object + facts.first + i * facts.stride + facts.staging) as *const usize).read() })
        .collect()
}

/// The pairs' stagings all hold a latest-completed child. Pure over the
/// resources of the staging records (0: no staging).
pub fn stagings_ok(resources: &[Option<usize>], latest: impl Fn(usize) -> bool) -> Result<(), Refusal> {
    for resource in resources.iter().flatten() {
        if !latest(*resource) {
            return Err(STAGING_MISSING);
        }
    }
    Ok(())
}

type Pairs = extern "system" fn(usize, usize, usize) -> u64;

/// The detour of an engine function: the engine's own pairing under the
/// statement, then every staging it holds must be a latest-completed one.
pub extern "system" fn staging_pairs(object: usize, a: usize, b: usize) -> u64 {
    let fields = [("object", Value::Hex(object as u64))];
    let original = ORIGINAL_PAIRS.load(Ordering::Acquire);
    let Some(facts) = PAIRS.get().filter(|_| original != 0) else { super::call_sites::stop_located(NOT_INSTALLED, &fields) };
    if !arm() {
        super::call_sites::stop_located(STAGING_NESTED, &fields);
    }
    // SAFETY: the detour stored the engine's own entry: same signature.
    let engine: Pairs = unsafe { std::mem::transmute::<usize, Pairs>(original) };
    let answer = engine(object, a, b);
    disarm();
    // SAFETY: the pair object the engine just filled; each record checked.
    let resources: Vec<Option<usize>> = unsafe { stagings(facts, object) }
        .into_iter()
        .map(|record| (record != 0).then(|| unsafe { ((record + 0x20) as *const usize).read() }))
        .collect();
    if let Err(refusal) = stagings_ok(&resources, |r| r != 0 && host::is_latest(r as *mut _)) {
        super::call_sites::stop_located(refusal, &fields);
    }
    answer
}

/// The decode of a create under the statement: an arm-B readback of one
/// subresource, else [`STAGING_SHAPE`]. Pure.
pub fn staging_plan(plan: &mut enginehook_contract::plan::TexturePlan) -> Result<(), Refusal> {
    if plan.purpose != Purpose::Readback || plan.shape.mips != 1 || plan.shape.depth_or_array != 1 {
        return Err(STAGING_SHAPE);
    }
    plan.flags.latest_readback = true;
    Ok(())
}

/// Publishes the staging the create just booked (`key`, native
/// buffer `resource`) as a latest-completed child of itself; no content
/// before its first copy (`host::declines`).
pub(super) fn register_staging(
    owner: &DeviceOwner,
    key: enginehook_core::resources::Key,
    resource: usize,
) -> Result<(), Refusal> {
    let child = owner.book().with(key, |host, _| match host {
        HostResource::Texture(texture) => match texture.cpu() {
            enginehook_d3d12::texture::cpu::CpuSide::Readback(r) if r.targets() as usize == host::TARGETS => {
                let f = r.footprints().first().copied().ok_or(STAGING_SHAPE)?;
                let raw = f.raw();
                Ok(host::Child {
                    buffer: resource as *mut _,
                    format: raw.Footprint.Format.0 as u32,
                    width: raw.Footprint.Width,
                    height: raw.Footprint.Height,
                    row_pitch: f.row_pitch,
                    at_write_end: false,
                    slot_stride: u32::try_from(r.span()).map_err(|_| STAGING_SHAPE)?,
                    offset: 0,
                    mapped: r.mapped(),
                })
            }
            _ => Err(STAGING_SHAPE),
        },
        _ => Err(super::HOST_NOT_TEXTURE),
    })??;
    host::set_direct_clock(owner.frame().timeline());
    host::register_latest(resource as *mut _, child, false)?;
    count!(LATEST_CREATES);
    Ok(())
}

/// The staging's final release: it leaves the console layer's table (a
/// child of itself: no tie to release).
pub(super) fn release_staging(resource: usize) {
    if host::is_latest(resource as *mut _) {
        host::unregister(resource as *mut _);
    }
}
