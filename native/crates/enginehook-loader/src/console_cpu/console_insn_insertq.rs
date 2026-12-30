//! `insertq` with its field in the instruction, as a call to ordinary SSE2 code.
//!
//! The instruction is 6 or 7 bytes long, so a 5-byte `call` and a NOP take its
//! place. A call, not a jump: the title's own return address stays in the
//! chain, and each thunk has unwind data, so a stack walk from inside one goes
//! on in the title's function.
//!
//! SSE2 without VEX on purpose: like `insertq` it leaves the upper half of the
//! wide registers alone.

use super::{Rewrites, Stubs, STUBS_LEN, can_swap, decode, flush, jump};
use windows_sys::Win32::System::Diagnostics::Debug::{
    IMAGE_RUNTIME_FUNCTION_ENTRY, IMAGE_RUNTIME_FUNCTION_ENTRY_0, RtlAddFunctionTable,
};

/// The operands of one instruction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Insertq {
    pub dst: u8,
    pub src: u8,
    pub len: u8,
    pub idx: u8,
}

/// A region of thunks: the function table, the unwind data all of them share,
/// then the slots. The table names every slot from the start, so Windows is
/// told once.
const SLOTS: usize = 512;
const UNWIND_AT: usize = SLOTS * size_of::<IMAGE_RUNTIME_FUNCTION_ENTRY>();
const SLOTS_AT: usize = (UNWIND_AT + UNWIND.len()).next_multiple_of(16);
/// A slot: the code, then the 16-byte mask of what the destination keeps.
const CODE: usize = 64;
const SLOT: usize = CODE + 16;
const _: () = assert!(SLOTS_AT + SLOTS * SLOT <= STUBS_LEN);

/// `lea rsp, [rsp - 24]` and back: unlike `sub` and `add` they leave the flags.
/// 24 and the return address keep a 16-byte aligned stack aligned.
const PROLOG: [u8; 5] = [0x48, 0x8d, 0x64, 0x24, 0xe8];
const EPILOG: [u8; 6] = [0x48, 0x8d, 0x64, 0x24, 0x18, 0xc3];
/// `UNWIND_INFO`, version 1: a prolog of 5 bytes and one code, at its end
/// UWOP_ALLOC_SMALL (2) of 2 * 8 + 8 bytes; codes are padded to an even count.
const UNWIND: [u8; 8] = [1, PROLOG.len() as u8, 1, 0, PROLOG.len() as u8, 2 << 4 | 2, 0, 0];

impl Insertq {
    /// Width and position of the field, if it ends inside the quadword; what
    /// the processor does past bit 63 is not defined.
    fn field(self) -> Option<(u8, u8)> {
        let len = if self.len % 64 == 0 { 64 } else { self.len % 64 };
        let idx = self.idx % 64;
        (len + idx <= 64).then_some((len, idx))
    }

    /// Whether the `bytes` long instruction at `at` can become a call: a no is
    /// for good, and needs no lock.
    pub(super) fn replaceable(self, at: usize, bytes: usize) -> bool {
        matches!(bytes, 6 | 7) && can_swap(at, bytes) && self.field().is_some()
    }

    /// The thunk: `dst` becomes what the emulator makes of it, every other
    /// register, the flags and the stack are left as they were.
    fn slot(self) -> Option<[u8; SLOT]> {
        let (len, idx) = self.field()?;
        let Self { dst, src, .. } = self;
        // One of three registers is neither operand.
        let tmp = (0..3).find(|&r| r != dst && r != src)?;
        let mut slot = [0xcc; SLOT];
        let mut at = 0;
        let mut put = |bytes: &[u8]| {
            slot[at..at + bytes.len()].copy_from_slice(bytes);
            at += bytes.len();
            at
        };
        put(&PROLOG);
        put(&[0xf3, 0x0f, 0x7f, tmp << 3 | 4, 0x24]); // movdqu [rsp], tmp
        // tmp = the low `len` bits of src, at `idx`, and nothing else.
        put(&[0x66, 0x40 | src >> 3, 0x0f, 0x6f, 0xc0 | tmp << 3 | src & 7]); // movdqa tmp, src
        put(&[0x66, 0x0f, 0x73, 0xf0 | tmp, 64 - len]); // psllq tmp, 64 - len
        put(&[0x66, 0x0f, 0x73, 0xd0 | tmp, 64 - len - idx]); // psrlq tmp, 64 - len - idx
        put(&[0xf3, 0x0f, 0x7e, 0xc0 | tmp << 3 | tmp]); // movq tmp, tmp
        let rex = 0x40 | (dst >> 3) << 2;
        let pand = put(&[0x66, rex, 0x0f, 0xdb, (dst & 7) << 3 | 5]); // pand dst, [rip + mask]
        put(&((CODE - pand - 4) as u32).to_le_bytes());
        put(&[0x66, rex, 0x0f, 0xeb, 0xc0 | (dst & 7) << 3 | tmp]); // por dst, tmp
        put(&[0xf3, 0x0f, 0x6f, tmp << 3 | 4, 0x24]); // movdqu tmp, [rsp]
        put(&EPILOG);
        let keep = decode::insertq(u64::MAX, 0, len, idx);
        slot[CODE..CODE + 8].copy_from_slice(&keep.to_le_bytes());
        slot[CODE + 8..].fill(0);
        Some(slot)
    }
}

/// Fills the fresh region at `base` up to its slots and names them to Windows.
fn furnish(base: usize) -> bool {
    let table = base as *mut IMAGE_RUNTIME_FUNCTION_ENTRY;
    for k in 0..SLOTS {
        let begin = (SLOTS_AT + k * SLOT) as u32;
        let entry = IMAGE_RUNTIME_FUNCTION_ENTRY {
            BeginAddress: begin,
            EndAddress: begin + CODE as u32,
            Anonymous: IMAGE_RUNTIME_FUNCTION_ENTRY_0 { UnwindInfoAddress: UNWIND_AT as u32 },
        };
        unsafe { table.add(k).write(entry) };
    }
    unsafe {
        std::ptr::copy_nonoverlapping(UNWIND.as_ptr(), (base + UNWIND_AT) as *mut u8, UNWIND.len());
        RtlAddFunctionTable(table, SLOTS as u32, base as u64) != 0
    }
}

/// The bytes at `at` that call `to`, with a NOP up to the length of `old`.
fn call(at: usize, to: usize, old: &[u8]) -> Option<([u8; 7], usize)> {
    let [_, a, b, c, d] = jump(at, to)?;
    let nop = if old.len() == 6 { [0x90, 0] } else { [0x66, 0x90] };
    Some(([0xe8, a, b, c, d, nop[0], nop[1]], old.len()))
}

impl Rewrites {
    /// Makes the instruction `old` at `at`, which is [`Insertq::replaceable`],
    /// a call to a thunk of its own.
    pub(super) fn replace_insertq(&mut self, at: usize, old: &[u8], what: Insertq) -> bool {
        let Some(slot) = what.slot() else { return false };
        let fit = |s: &Stubs| {
            let thunk = s.base + SLOTS_AT + s.used * SLOT;
            (s.used < SLOTS).then_some(())?;
            Some((thunk, call(at, thunk, old)?))
        };
        let mut found = self.thunks.iter().enumerate().find_map(|(k, s)| Some((k, fit(s)?)));
        if found.is_none() {
            let Some(base) = self.room(at) else { return false };
            if !furnish(base) {
                self.no_room = Some(at >> 30);
                return false;
            }
            self.thunks.push(Stubs { base, used: 0 });
            found = self.thunks.last().and_then(fit).map(|f| (self.thunks.len() - 1, f));
        }
        let Some((region, (thunk, (new, len)))) = found else { return false };
        // Nothing calls it yet: the slot is used up only once the call is written.
        unsafe { std::ptr::copy_nonoverlapping(slot.as_ptr(), thunk as *mut u8, SLOT) };
        flush(thunk, SLOT);
        // A thread that faulted on the old bytes runs the call.
        let done = self.rewrite(at, old, &new[..len], at);
        if done {
            self.thunks[region].used += 1;
        }
        done
    }
}

#[cfg(test)]
#[path = "tests/console_insn_insertq.rs"]
mod tests;
