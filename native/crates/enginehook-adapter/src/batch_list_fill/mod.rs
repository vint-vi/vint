//! Seam `policy/batch-list-fill`: the title's fill of the lists of batches
//! writes with plain stores.
//!
//! For each batch the card culls, the engine writes one 32-bit value N times,
//! once for each 64 instances. Its compiler made one loop of it that stores
//! eight lanes a turn through a mask, also when the mask is full. On AMD
//! processors that store is 42 micro-operations, and the list lies in card
//! memory. Plain stores write the same values at the same places.
//!
//! The new loop stands in the bytes of the old one: no hook, no call, nothing
//! of ours on the frame path.

mod install;
#[cfg(test)]
mod tests;

pub use install::{audit, install, install_table};

/// Seam of the loop.
pub const SEAM: &str = "policy/batch-list-fill";

/// Bytes of the title's loop, and how many of them, whole instructions from
/// its start, the new one is written over. No branch leads to the others.
const LOOP: usize = 84;
const WRITTEN: usize = 50;
/// `int3`: what is left of the written bytes, never executed.
const FILL: u8 = 0xCC;

/// The loop's place holds the value eight times in ymm0, N in rcx (at least 1,
/// zero-extended from 32 bits), the destination in r14 and 0 in rax. Eight
/// lanes at a time while eight are left, then one at a time: rising
/// addresses, nothing at or past N. Changes rax, rdx and the flags, which the
/// title's loop changes too. Both ways out go to the code after the loop,
/// `LOOP + 4` bytes from its start (past the title's `jmp` and the arm of
/// N = 0).
const PLAIN: [u8; 45] = [
    0x48, 0x89, 0xCA, // mov rdx, rcx
    0x48, 0x83, 0xE2, 0xF8, // and rdx, -8
    0x74, 0x0F, // je the rest
    0xC4, 0xC1, 0x7E, 0x7F, 0x04, 0x86, // eight: vmovdqu [r14+rax*4], ymm0
    0x48, 0x83, 0xC0, 0x08, // add rax, 8
    0x48, 0x39, 0xD0, // cmp rax, rdx
    0x75, 0xF1, // jne eight
    0x48, 0x39, 0xC8, // the rest: cmp rax, rcx
    0x74, 0x3B, // je the end
    0xC4, 0xC1, 0x79, 0x7E, 0x04, 0x86, // one: vmovd [r14+rax*4], xmm0
    0x48, 0xFF, 0xC0, // inc rax
    0x48, 0x39, 0xC8, // cmp rax, rcx
    0x75, 0xF2, // jne one
    0xEB, 0x2B, // jmp the end
];

/// The bytes written over the start of the title's loop.
pub fn plain_loop() -> [u8; WRITTEN] {
    let mut new = [FILL; WRITTEN];
    new[..PLAIN.len()].copy_from_slice(&PLAIN);
    new
}
