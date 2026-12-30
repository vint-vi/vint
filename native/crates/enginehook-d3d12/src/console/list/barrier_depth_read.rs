//! Texture barriers whose side reads depth without the sync that goes with it
//! ([`depth_read_sync`]): the engine's state 20 names `DEPTH_STENCIL_READ |
//! SHADER_RESOURCE` with `ALL_SHADING` alone, and the specification wants
//! `ALL`, `DRAW` or `DEPTH_STENCIL` beside a depth read. The records are
//! copied to the stack with `DEPTH_STENCIL` added, and the copy is recorded
//! like the title's array.
//!
//! Nothing else changes: no barrier is added, no other record is widened, and
//! a call that fits the stack stays one host call. Seen: about four records a
//! frame, in calls of up to 22 texture records.

use super::barrier_groups::{ConsoleGroup, ConsoleTexture, GROUP_TEXTURE};
use super::barrier_table::depth_read_sync;
use super::items;
use std::mem::MaybeUninit;

/// Texture records copied to the stack at once (2 KiB).
const RECORDS: usize = 32;
/// Groups of a call copied to the stack.
const GROUPS: usize = 4;

/// The host form of a checked barrier: `DEPTH_STENCIL` sync on each side that
/// reads depth without it.
#[inline]
pub(super) fn host(barrier: &ConsoleTexture) -> ConsoleTexture {
    let side = |at: usize| depth_read_sync(barrier.sync[at], barrier.access[at]);
    ConsoleTexture { sync: [side(0), side(1)], ..*barrier }
}

/// Copies `records` into `out` in their host form.
fn copy<'a>(records: &[ConsoleTexture], out: &'a mut [MaybeUninit<ConsoleTexture>]) -> &'a [ConsoleTexture] {
    let out = &mut out[..records.len()];
    for (out, record) in out.iter_mut().zip(records) {
        out.write(host(record));
    }
    // SAFETY: every element of `out` was just written.
    unsafe { std::slice::from_raw_parts(out.as_ptr().cast(), out.len()) }
}

fn textures(records: &[ConsoleTexture]) -> ConsoleGroup {
    ConsoleGroup { kind: GROUP_TEXTURE, count: records.len() as u32, barriers: records.as_ptr().cast() }
}

/// Hands `put` the groups with every texture record in its host form, in the
/// title's order: in one piece when the call fits the stack, else group by
/// group, the texture records in runs of [`RECORDS`].
///
/// # Safety
/// Each group's pointer names `count` records of its kind.
#[cold]
#[inline(never)]
pub(super) unsafe fn corrected(groups: &[ConsoleGroup], mut put: impl FnMut(&[ConsoleGroup])) {
    let mut held = [const { MaybeUninit::<ConsoleTexture>::uninit() }; RECORDS];
    let count: usize = groups.iter().filter(|g| g.kind == GROUP_TEXTURE).map(|g| g.count as usize).sum();
    if groups.len() <= GROUPS && count <= RECORDS {
        let mut call = [ConsoleGroup { kind: 0, count: 0, barriers: std::ptr::null() }; GROUPS];
        let mut free = &mut held[..];
        for (out, group) in call.iter_mut().zip(groups) {
            *out = *group;
            if group.kind == GROUP_TEXTURE {
                // SAFETY: the caller's contract.
                let records = unsafe { items(group.barriers.cast::<ConsoleTexture>(), group.count) };
                let (mine, rest) = std::mem::take(&mut free).split_at_mut(records.len());
                free = rest;
                *out = textures(copy(records, mine));
            }
        }
        put(&call[..groups.len()]);
        return;
    }
    for group in groups {
        if group.kind != GROUP_TEXTURE {
            put(std::slice::from_ref(group));
            continue;
        }
        // SAFETY: the caller's contract.
        let records = unsafe { items(group.barriers.cast::<ConsoleTexture>(), group.count) };
        for run in records.chunks(RECORDS) {
            put(&[textures(copy(run, &mut held))]);
        }
    }
}
