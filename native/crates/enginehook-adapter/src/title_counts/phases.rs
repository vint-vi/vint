//! The phases a create declares: `ecx` of the title's eight creates, kept by
//! thread at their entry ([`stub`]).

use std::ops::Range;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

use enginehook_seam::stack::title_chain_here;

use crate::cpu_heaps::far_jump;

/// Places by thread number; two threads on one place only lose a value.
const PLACES: usize = 1024;
/// Title frames looked through for the create.
const DEPTH: usize = 12;

/// Thread number << 32 | the argument of its last create.
static LAST: [AtomicU64; PLACES] = [const { AtomicU64::new(0) }; PLACES];
/// The creates' code, as image offsets.
static CREATES: OnceLock<Vec<Range<usize>>> = OnceLock::new();

pub(super) fn set_creates(creates: Vec<Range<usize>>) {
    let _ = CREATES.set(creates);
}

pub(super) fn places() -> usize {
    LAST.as_ptr() as usize
}

const fn place(thread: u32) -> usize {
    (thread as usize >> 2) % PLACES
}

/// The entry's stub (jump stub in place of `displaced`): `mov eax, gs:[48h];
/// mov r10d, eax; shl r10, 32; mov r11d, ecx; or r10, r11; shr eax, 2; and
/// eax, PLACES-1; mov r11, places; mov [r11+rax*8], r10`, the displaced
/// instructions, `jmp [back]`. At a function's entry `rax`, `r10`, `r11` and
/// the flags hold nothing.
pub(super) fn stub(places: usize, displaced: &[u8], back: usize) -> Vec<u8> {
    let mut stub = vec![0x65, 0x8B, 0x04, 0x25, 0x48, 0, 0, 0];
    stub.extend_from_slice(&[0x41, 0x89, 0xC2, 0x49, 0xC1, 0xE2, 0x20, 0x41, 0x89, 0xCB, 0x4D, 0x09, 0xDA, 0xC1, 0xE8, 0x02, 0x25]);
    stub.extend_from_slice(&(PLACES as u32 - 1).to_le_bytes());
    stub.extend_from_slice(&[0x49, 0xBB]);
    stub.extend_from_slice(&(places as u64).to_le_bytes());
    stub.extend_from_slice(&[0x4D, 0x89, 0x14, 0xC3]);
    stub.extend_from_slice(displaced);
    stub.extend_from_slice(&far_jump(back));
    stub
}

/// Whether a return address of `chain` lies inside one of `creates`.
pub(super) fn inside(chain: &str, creates: &[Range<usize>]) -> bool {
    chain
        .split('>')
        .filter_map(|rva| usize::from_str_radix(rva.strip_prefix("0x")?, 16).ok())
        .any(|rva| creates.iter().any(|create| create.contains(&rva)))
}

/// The argument kept for `thread`, if the place still holds it.
pub(super) fn kept(places: &[AtomicU64], thread: u32) -> Option<u32> {
    let word = places[place(thread)].load(Ordering::Relaxed);
    ((word >> 32) as u32 == thread).then_some(word as u32)
}

/// The phases of the create this thread is in; `None` outside the eight.
pub(super) fn declared() -> Option<u32> {
    if !inside(&title_chain_here(DEPTH), CREATES.get()?) {
        return None;
    }
    // SAFETY: trivially.
    kept(&LAST, unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() })
}
