//! The title's step from a CPU address of the arena to a byte of its buffer.
//!
//! The title takes the step in one function and, spelled out, in the five
//! draws and dispatches that read their arguments from the arena; the page
//! constants take it in [`super::constants`]. Every form keeps the registers
//! the title's instruction keeps.

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use enginehook_contract::refusal::Refusal;
use enginehook_d3d12::descriptor::arena::ArenaPlan;
use enginehook_seam::{DetourError, near_data, patch, place_code_at};

/// `mov rax, rcx; sub rax, [rip+disp32]`; a `ret` follows.
pub(super) const FUNCTION: [u8; 6] = [0x48, 0x89, 0xC8, 0x48, 0x2B, 0x05];
/// `sub rsi, [rip+disp32]`: the arguments of an indirect draw or dispatch.
pub(super) const ARGUMENTS: [u8; 3] = [0x48, 0x2B, 0x35];

/// What the stubs read: the part in card memory. No bytes until the regions
/// are made, so an address before that takes the title's own subtraction.
#[repr(C)]
pub(super) struct Cell {
    cpu: AtomicU64,
    bytes: AtomicU64,
    /// Its first byte in the buffer.
    offset: AtomicU64,
}

impl Cell {
    /// Before the title gets the first address there.
    pub(super) fn set(&self, plan: &ArenaPlan) {
        self.cpu.store(plan.video.cpu as u64, Ordering::Relaxed);
        self.offset.store(plan.native_bytes, Ordering::Relaxed);
        self.bytes.store(plan.video.bytes, Ordering::Release);
    }
}

/// The cell of the installed stubs, within a 32-bit displacement of them.
static CELL: AtomicUsize = AtomicUsize::new(0);

/// The one cell, made near `at` at the first call (install runs on one thread).
fn cell(at: usize) -> Result<usize, DetourError> {
    match CELL.load(Ordering::Acquire) {
        0 => {
            let made = near_data(at, size_of::<Cell>())?;
            CELL.store(made, Ordering::Release);
            Ok(made)
        }
        made => Ok(made),
    }
}

/// Gives the stubs the card memory of `plan`; `missing` when none is installed.
pub(super) fn publish(plan: &ArenaPlan, missing: Refusal) -> Result<(), Refusal> {
    match CELL.load(Ordering::Acquire) {
        0 => Err(missing),
        cell => {
            // SAFETY: the zeroed block `cell` made, never freed, only used as this.
            unsafe { &*(cell as *const Cell) }.set(plan);
            Ok(())
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Site {
    /// The function: `rcx` to `rax`, then its return.
    Function,
    /// `rsi` in place, as a call.
    Arguments,
}

/// The code for `site` at `at`: `r3` is the title's global, `cell` a [`Cell`].
/// `None` when one of them is past a 32-bit displacement.
pub(super) fn stub(site: Site, at: usize, r3: usize, cell: usize) -> Option<Vec<u8>> {
    let (cpu, bytes, offset) = (cell, cell + 8, cell + 16);
    // `op reg, [rip+disp32]`: `reg` is rax or rsi.
    let reg: u8 = if site == Site::Function { 0x05 } else { 0x35 };
    let mut out: Vec<u8> = Vec::with_capacity(48);
    let access = |out: &mut Vec<u8>, op: u8, target: usize| {
        let next = at + out.len() + 7;
        let disp = i32::try_from(target as i64 - next as i64).ok()?;
        out.extend_from_slice(&[0x48, op, reg]);
        out.extend_from_slice(&disp.to_le_bytes());
        Some(())
    };
    const ADD: u8 = 0x03;
    const SUB: u8 = 0x2B;
    const CMP: u8 = 0x3B;
    const COPY: [u8; 3] = [0x48, 0x89, 0xC8];
    if site == Site::Function {
        out.extend_from_slice(&COPY);
    }
    access(&mut out, SUB, cpu)?;
    access(&mut out, CMP, bytes)?;
    // `jb` over the title's own case.
    let jump = out.len();
    out.extend_from_slice(&[0x72, 0]);
    match site {
        Site::Function => out.extend_from_slice(&COPY),
        Site::Arguments => access(&mut out, ADD, cpu)?,
    }
    access(&mut out, SUB, r3)?;
    out.push(0xC3);
    out[jump + 1] = (out.len() - jump - 2) as u8;
    access(&mut out, ADD, offset)?;
    out.push(0xC3);
    Some(out)
}

/// Puts the stub in place of the `old` instructions at `at`.
///
/// # Safety
/// `at` is mapped code whose bytes `old` are the instructions of `site`; no
/// thread runs them.
pub(super) unsafe fn install(site: Site, at: usize, old: &[u8], r3: usize) -> Result<(), DetourError> {
    enginehook_seam::phase::writable(at)?;
    let cell = cell(at)?;
    let code = place_code_at(at, |code| stub(site, code, r3, cell).ok_or(DetourError::Reach(code)))?;
    let to = i32::try_from(code as i64 - (at as i64 + 5)).map_err(|_| DetourError::Reach(code))?;
    let mut new = vec![0x90; old.len()];
    new[0] = if site == Site::Function { 0xE9 } else { 0xE8 };
    new[1..5].copy_from_slice(&to.to_le_bytes());
    // SAFETY: by this function's contract.
    unsafe { patch(at, old, &new) }
}
