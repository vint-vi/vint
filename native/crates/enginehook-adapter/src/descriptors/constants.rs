//! The page-constant CBVs over constants the engine already holds in R3..R5.
//!
//! - **Decision**: the function the engine's wrapper jumps to turns "constants
//!   at CPU address `addr`" into the engine's `(base, offset)` for its record
//!   writer.
//! - **Plan**: `base` = the arena buffer's GPU VA, `offset` = the byte of the
//!   buffer `addr` names (`arena::ArenaPlan::offset_of`: the engine's own
//!   `addr - R3`, or a place in the card memory), everything else passed
//!   through; then the engine's own function. No allocation, no copy: three
//!   atomic loads and a few instructions per bind.
//! - **Failure**: `descriptor-constants-no-arena`, `-outside-arena`,
//!   `-unaligned` (the consumer's allocation is not ported to 256-byte
//!   placement yet; the stop's first title frame names the consumer).

use enginehook_contract::refusal::{Refusal, Value, hex, stop_with};
use enginehook_d3d12::descriptor::arena::{self, ArenaPlan};
use enginehook_telemetry::count;

use super::arena_rows::SEAM_NODES;
use super::regions;

enginehook_telemetry::counters! {
    pub REQUESTS = "descriptor-constants/requests";
    pub APPLIED = "descriptor-constants/applied";
    pub REFUSED = "descriptor-constants/refused";
}

/// The regions seam has not registered the arena (or its facts).
pub const NO_ARENA: Refusal = Refusal::new("descriptor-constants-no-arena");
/// The constants are not inside the arena.
pub const OUTSIDE: Refusal = Refusal::new("descriptor-constants-outside-arena");
/// The constants' GPU location is not 256-byte aligned: the consumer's
/// allocation decision is not ported.
pub const UNALIGNED: Refusal = Refusal::new("descriptor-constants-unaligned");

/// D3D12's constant-buffer placement alignment.
const CBV_ALIGN: u64 = 256;

/// The arena facts the translation reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Arena {
    /// Where the CPU has it.
    pub plan: ArenaPlan,
    /// The booked arena buffer's GPU VA.
    pub gpu_va: u64,
}

/// The arena GPU VA and the u32 offset of `addr` in the buffer. Device-free.
pub fn translate(arena: Arena, addr: u64, size: u64) -> Result<(u64, u32), Refusal> {
    let offset = arena.plan.offset_of(addr, size).ok_or(OUTSIDE)?;
    let offset32 = u32::try_from(offset).map_err(|_| OUTSIDE)?;
    if arena.gpu_va.wrapping_add(offset) % CBV_ALIGN != 0 {
        return Err(UNALIGNED);
    }
    Ok((arena.gpu_va, offset32))
}

fn current(record_of: fn(&regions::Facts) -> usize) -> Option<(usize, Arena)> {
    let record = record_of(regions::FACTS.get()?);
    let plan = arena::plan()?;
    let gpu_va = arena::gpu_va()?;
    Some((record, Arena { plan, gpu_va }))
}

type RecordFn = unsafe extern "system" fn(usize, usize, u64, u32, u64) -> u64;

pub extern "system" fn constants_cbv(ctx: usize, slot: usize, addr: u64, size: u64) -> u64 {
    bind(|facts| facts.constants_record, ctx, slot, addr, size)
}

pub extern "system" fn constants_cbv_b(ctx: usize, slot: usize, addr: u64, size: u64) -> u64 {
    bind(|facts| facts.constants_record_b, ctx, slot, addr, size)
}

#[inline(always)]
fn bind(record_of: fn(&regions::Facts) -> usize, ctx: usize, slot: usize, addr: u64, size: u64) -> u64 {
    count!(REQUESTS);
    let Some((record, arena)) = current(record_of) else {
        count!(REFUSED);
        refuse(NO_ARENA, None, slot, addr, size)
    };
    match translate(arena, addr, size) {
        Ok((base, offset)) => {
            count!(APPLIED);
            // SAFETY: the verified target of the engine's own call, with the wrapper's
            // arguments and the GPU base.
            unsafe {
                let record: RecordFn = std::mem::transmute(record);
                record(ctx, slot, base, offset, size)
            }
        }
        Err(refusal) => {
            count!(REFUSED);
            refuse(refusal, Some(arena), slot, addr, size)
        }
    }
}

/// The constants stop: the request, the arena and the title chain (its first
/// frame is the consumer that bound the constants).
#[cold]
#[inline(never)]
fn refuse(refusal: Refusal, arena: Option<Arena>, slot: usize, addr: u64, size: u64) -> ! {
    let (cpu_base, card_cpu) = arena.map_or((0, 0), |arena| (arena.plan.cpu_base as u64, arena.plan.video.cpu as u64));
    let gpu_va = arena.map_or(0, |arena| arena.gpu_va);
    let offset = arena.and_then(|arena| arena.plan.offset_of(addr, 1)).unwrap_or(addr.wrapping_sub(cpu_base));
    let frames = enginehook_seam::stack::title_chain_here(10);
    stop_with(
        SEAM_NODES,
        refusal,
        &[
            ("addr", hex(addr)),
            ("size", Value::U(size)),
            ("slot", hex(slot as u64 & 0xFFFF)),
            ("arena_offset", hex(offset)),
            ("location", hex(gpu_va.wrapping_add(offset))),
            ("location_mod_256", hex(gpu_va.wrapping_add(offset) % CBV_ALIGN)),
            ("arena_cpu", hex(cpu_base)),
            ("card_cpu", hex(card_cpu)),
            ("arena_gpu", hex(gpu_va)),
            ("title_frames", Value::Show(&frames)),
        ],
    )
}
