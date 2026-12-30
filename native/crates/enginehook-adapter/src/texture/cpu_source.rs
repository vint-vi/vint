//! The CPU texel source of a static texture the engine reads on the CPU.
//!
//! - Natively `+0x18` is 0 and `+0x58` of a texture is 0: the read was at 0x0.
//! - **Port**: [`linear_computer`] (row form `linear-computer-call`) rewrites the
//!   description to the one mip the item reads (its dword `+0x10`), linear
//!   (selector 0) and one mip long, and runs the engine's own function: the
//!   computer then describes exactly one mip of the copy below (a multi-mip linear
//!   layout puts mip 0 after the smaller mips, 0x16100 bytes in for BC7 512x512
//!   x10). The item reads it through slot 6 and slot 9; [`cpu_texel_source`] (row
//!   form `cpu-texel-source`), called next on the same thread, answers the `+0x58`
//!   call with that mip's rows in one booked `Purpose::Readback` buffer holding
//!   every mip of slice 0, each in rows of its own linear pitch ([`mip_rows`], the
//!   same `Layout` the host XG computer answers from), copied once and waited once.
//!   The buffer is the texture's child (`ResourceBook::readback`): a later item for
//!   the same texture reads the same copy (the content is static), and the parent's
//!   release releases it. Two threads asking for the same texture at once are
//!   serialized per parent ([`FirstCopy`]): the second waits for the first's tie
//!   and answers it, never a second child (`readback-child-twice`).
//! - **Failure**: no published texture, a texture without content, a
//!   GPU-written texture, a shape or pitch the copy cannot make: named stops.
//!   The engine never gets a null source.

use std::cell::Cell;
use std::sync::atomic::{AtomicUsize, Ordering};

use enginehook_contract::plan::{BufferFlags, BufferPlan, Dimension as Shape, Plan, Purpose, TexturePlan};
use enginehook_contract::refusal::Refusal;
use enginehook_contract::texture::{Desc, Dimension, Layout, Swizzle, format};
use enginehook_core::resources::{Key, QueueUse, ReadbackChild};
use enginehook_d3d12::resource::HostResource;
use enginehook_d3d12::resource::upload::DEVICE_LOST;
use enginehook_d3d12::texture::cpu_copy::{self, MipRows};
use enginehook_telemetry::count;
use windows::Win32::Graphics::Direct3D12::ID3D12Resource;
use windows::core::Interface;

use super::{DEVICE_MISSING, HOST_NOT_TEXTURE, NOT_INSTALLED, UNKNOWN_KEY};
use crate::device::{self, DeviceOwner};
use crate::first_copy::FirstCopy;

/// The texture's plan is not a texture or its format has no element size.
pub const PLAN: Refusal = Refusal::new("texture-cpu-source-plan");
/// A child already tied to the texture whose rows are not this pitch, or a
/// mip whose rows are not at the pitch the item's computer answers.
pub const CHILD_PITCH: Refusal = Refusal::new("texture-cpu-source-child-pitch");
/// The copy's wait failed (device lost or no progress).
pub const WAIT: Refusal = Refusal::new("texture-cpu-source-wait");

/// Bound of the one wait for the copy: the copy is behind the texture's own
/// load on the upload queue; not done by then is a named stop, never a
/// silent answer.
const WAIT_MS: u32 = 10_000;

static COMPUTER_CALLEE: AtomicUsize = AtomicUsize::new(0);

/// The description byte the engine writes from its selector argument (record
/// `+0x40` in the item's copy): 0 is linear.
pub(super) const SELECTOR: usize = 8;

pub(super) const MIPS: usize = 10;

/// The rest of the description the engine takes (the builder): width, height,
/// depth or array count (`u16`), kind (3 is a volume), format, then the mip
/// the item reads (`u32`) and the texture's bind bits.
const WIDTH: usize = 0;
const HEIGHT: usize = 2;
const DEPTH: usize = 4;
const KIND: usize = 6;
const FORMAT: usize = 7;
const READ_MIP: usize = 0x10;
const BIND: usize = 0x18;
const VOLUME: u8 = 3;
/// Render target and depth: they add a metadata plane to a console image,
/// never to the linear rows of the copy.
const TARGETS: u8 = 0x60;

thread_local! {
    /// The mip and row pitch the last computer built on this thread
    /// describes: `alloc_dest` asks for the source of the same item next.
    static ITEM_MIP: Cell<(u32, u32)> = const { Cell::new((0, 0)) };
}

/// Rewrites `desc` to its one read mip, linear; answers that mip and the row
/// pitch its computer will have (0: a format with no element size, which the
/// computer refuses itself).
///
/// # Safety
/// `desc` is the builder's description (0x20 bytes readable and writable).
pub(super) unsafe fn one_mip(desc: *mut u8) -> (u32, u32) {
    // SAFETY: by the contract, every offset is inside the description.
    unsafe {
        let mip = desc.add(READ_MIP).cast::<u32>().read_unaligned();
        let shrink = |at: usize| {
            let field = desc.add(at).cast::<u16>();
            let edge = field.read_unaligned();
            field.write_unaligned(edge.checked_shr(mip).unwrap_or(0).max(1));
        };
        if mip != 0 {
            shrink(WIDTH);
            shrink(HEIGHT);
            if desc.add(KIND).read() == VOLUME {
                shrink(DEPTH);
            }
        }
        desc.add(SELECTOR).write(0);
        desc.add(MIPS).write(1);
        desc.add(READ_MIP).cast::<u32>().write_unaligned(0);
        desc.add(BIND).write(desc.add(BIND).read() & !TARGETS);
        let edge = |at: usize| u32::from(desc.add(at).cast::<u16>().read_unaligned());
        let pitch = linear_pitch(u32::from(desc.add(FORMAT).read()), edge(WIDTH), edge(HEIGHT)).unwrap_or(0);
        (mip, pitch)
    }
}

/// Publishes the engine's builder before its row is patched.
pub(super) fn set_computer_callee(address: usize) {
    COMPUTER_CALLEE.store(address, Ordering::Release);
}

type Builder = extern "system" fn(*mut u8) -> u64;

/// Replaces a call: the item's computer describes the linear rows
/// [`cpu_texel_source`] hands the item.
pub extern "system" fn linear_computer(desc: *mut u8) -> u64 {
    let callee = COMPUTER_CALLEE.load(Ordering::Acquire);
    if callee == 0 || desc.is_null() {
        super::call_sites::stop_located(NOT_INSTALLED, &[]);
    }
    // SAFETY: the engine's stack description (14 bytes plus its tail).
    ITEM_MIP.set(unsafe { one_mip(desc) });
    // SAFETY: the engine's own builder, verified at install.
    let build: Builder = unsafe { std::mem::transmute::<usize, Builder>(callee) };
    build(desc)
}

/// The linear row pitch in bytes of subresource 0 of `shape`: the `Layout`
/// the host XG computer answers a linear (selector 0) description with.
pub fn linear_pitch(dxgi: u32, width: u32, height: u32) -> Result<u32, Refusal> {
    let f = format(dxgi).ok_or(PLAN)?;
    let desc = Desc {
        dimension: Dimension::Tex2d,
        width,
        height,
        depth: 1,
        mips: 1,
        element_bytes: f.bytes,
        block: f.block,
        samples: 1,
        swizzle: Swizzle::LINEAR,
    };
    let layout = Layout::new(&desc).map_err(|_| PLAN)?;
    let mip = layout.mips.first().ok_or(PLAN)?;
    mip.pitch.checked_mul(f.bytes).ok_or(PLAN)
}

/// The rows of every mip of slice 0 of `plan`'s texture in its CPU copy: mip
/// 0 at `pitch` (its own linear pitch when `None`), each later mip at the
/// linear pitch of its own extents. Pure.
pub(super) fn mip_rows(plan: &TexturePlan, pitch: Option<u32>) -> Result<Vec<MipRows>, Refusal> {
    if plan.flags.stand_in {
        return Err(super::STAND_IN_READBACK);
    }
    let shape = &plan.shape;
    let block = format(plan.format).ok_or(PLAN)?.block;
    let mut offset = 0;
    (0..u32::from(shape.mips))
        .map(|m| {
            let edge = |e: u32| (e >> m).max(1);
            let own = linear_pitch(plan.format, edge(shape.width), edge(shape.height))?;
            let mip = MipRows {
                offset,
                pitch: pitch.filter(|_| m == 0).unwrap_or(own),
                rows: edge(shape.height).div_ceil(block),
                depth: if shape.dimension == Shape::Texture3D { edge(u32::from(shape.depth_or_array)) } else { 1 },
            };
            offset = mip.next_offset();
            Ok(mip)
        })
        .collect()
}

/// [`mip_rows`] of the booked texture `parent`.
fn rows(owner: &DeviceOwner, parent: Key, pitch: Option<u32>) -> Result<Vec<MipRows>, Refusal> {
    owner.book().with(parent, |_, plan| {
        let Plan::Texture(tp) = plan else { return Err(PLAN) };
        mip_rows(tp, pitch)
    })?
}

/// Books the child, copies once at `pitch` (the texture's own linear pitch
/// when `None`), waits once, ties it; answers its mapping (mip 0). A texture
/// already tied answers its child (the content is static) when the rows match.
pub(super) fn copy_once(owner: &DeviceOwner, parent: Key, pitch: Option<u32>) -> Result<usize, Refusal> {
    copy_mips(owner, parent, &rows(owner, parent, pitch)?)
}

fn copy_mips(owner: &DeviceOwner, parent: Key, mips: &[MipRows]) -> Result<usize, Refusal> {
    let pitch = mips.first().ok_or(PLAN)?.pitch;
    let tied = |tie: ReadbackChild| if tie.row_pitch == pitch { Ok(tie.mapped) } else { Err(CHILD_PITCH) };
    if let Some(tie) = owner.book().readback().of(parent) {
        return tied(tie);
    }
    FIRST_COPY.run(parent, || owner.book().readback().of(parent).map(tied), || first_copy(owner, parent, mips))
}

/// The rows of mip `mip` of `parent`'s copy; `pitch` is what the item's
/// computer answers for that mip (0: not known).
fn mip_source(owner: &DeviceOwner, parent: Key, mip: u32, pitch: u32) -> Result<usize, Refusal> {
    let mips = rows(owner, parent, None)?;
    let at = *mips.get(mip as usize).ok_or(PLAN)?;
    if pitch != 0 && pitch != at.pitch {
        return Err(CHILD_PITCH);
    }
    Ok(copy_mips(owner, parent, &mips)? + at.offset as usize)
}

static FIRST_COPY: FirstCopy = FirstCopy::new();

/// The first copy of `parent`: books the child, copies, waits, ties.
fn first_copy(owner: &DeviceOwner, parent: Key, mips: &[MipRows]) -> Result<usize, Refusal> {
    let (first, last) = (mips.first().ok_or(PLAN)?, mips.last().ok_or(PLAN)?);
    let device = owner.backend().device().clone();
    let placed = owner.book().with(parent, |host, _| {
        let HostResource::Texture(texture) = host else { return Err(HOST_NOT_TEXTURE) };
        cpu_copy::footprints(&device, texture, mips)
    })??;
    let plan = Plan::Buffer(BufferPlan { size: last.end(), stride: 0, flags: BufferFlags::default(), purpose: Purpose::Readback });
    let (child, published) = owner.book().create(plan)?;
    let copied = (|| -> Result<u64, Refusal> {
        let raw = published.resource as *mut std::ffi::c_void;
        // SAFETY: the buffer the book just created and holds.
        let dst = unsafe { ID3D12Resource::from_raw_borrowed(&raw) }.ok_or(PLAN)?;
        let uploader = owner.backend().uploader();
        let mut value = 0;
        #[cfg(feature = "telemetry")]
        let mut moved = None;
        owner
            .book()
            .with_produced(parent, |host, _| {
                let HostResource::Texture(texture) = host else { return Err(HOST_NOT_TEXTURE) };
                #[cfg(feature = "telemetry")]
                {
                    moved = enginehook_d3d12::measure::relayout::Window::open(texture.resource(), texture.layout());
                }
                value = cpu_copy::record(uploader, texture, dst, &placed)?;
                Ok(None)
            })??;
        uploader.wait_executed(value, WAIT_MS).map_err(|why| if why == DEVICE_LOST { why } else { WAIT })?;
        #[cfg(feature = "telemetry")]
        if let Some(moved) = moved {
            moved.close();
        }
        owner.book().content_ready(child, value)?;
        let tie = ReadbackChild {
            parent,
            child,
            mapped: published.mapped,
            row_pitch: first.pitch,
            rows: first.rows,
            last_copy: value,
        };
        owner.book().readback().attach(tie)?;
        Ok(value)
    })();
    if let Err(refusal) = copied {
        let _ = owner.book().release(child, QueueUse::NONE);
        return Err(refusal);
    }
    count!(super::CPU_SOURCE_COPIES);
    Ok(published.mapped)
}

pub extern "system" fn cpu_texel_source(resource: u64) -> u64 {
    let Some(owner) = device::owner() else {
        super::call_sites::stop_at_call(DEVICE_MISSING, 0, resource)
    };
    let answer = owner.keys().get(resource as usize).ok_or(UNKNOWN_KEY).and_then(|parent| {
        let (mip, pitch) = ITEM_MIP.get();
        // A capture's item reads a render target its own rows copy.
        if super::photo::take_statement() && super::photo::gpu_written(owner, resource as usize)? {
            return super::photo::source(owner, resource as usize, mip, pitch);
        }
        mip_source(owner, parent, mip, pitch)
    });
    match answer {
        Ok(mapped) if mapped != 0 => mapped as u64,
        Ok(_) => super::call_sites::stop_at_call(PLAN, 0, resource),
        Err(refusal) => super::call_sites::stop_at_call(refusal, 0, resource),
    }
}

/// Replaces the colour ramp's call: the ramp reads the texture through the
/// computer it builds from the texture's own description (made linear by its
/// `linear-computer-call` row), so the source is the same copy as the readback
/// item's.
pub extern "system" fn cpu_texel_call(source: u64, resource: u64) -> u64 {
    let Some(owner) = device::owner() else {
        super::call_sites::stop_at_call(DEVICE_MISSING, source, resource)
    };
    let answer = owner.keys().get(resource as usize).ok_or(UNKNOWN_KEY).and_then(|parent| copy_once(owner, parent, None));
    match answer {
        Ok(mapped) if mapped != 0 => mapped as u64,
        Ok(_) => super::call_sites::stop_at_call(PLAN, source, resource),
        Err(refusal) => super::call_sites::stop_at_call(refusal, source, resource),
    }
}
