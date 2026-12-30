//! Where in the title a stop happened: the one stack renderer shared by the
//! `STRICT STOP` hook and the crash handler.
//!
//! The title is a manually mapped image: a symbolising backtrace shows its
//! frames as bare addresses. The loader registers the image once
//! ([`set_title`]); a frame inside it is then printed as `title+0x<rva>` plus
//! `va=0x<preferred base + rva>`, the address a debugger uses, so the
//! log alone says where to attach without a rerun. Other frames are
//! `<module>+0x<offset>`. The first title frame of a stop is the engine call
//! site that entered our seam: it is named on its own `caller=` line.
//!
//! Everything here runs on the stop path only (`#[cold]`).

use std::fmt::Write as _;
use std::sync::atomic::{AtomicUsize, Ordering};

use windows_sys::Win32::Foundation::HMODULE;
use windows_sys::Win32::System::Diagnostics::Debug::RtlCaptureStackBackTrace;
use windows_sys::Win32::System::LibraryLoader::{
    GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
    GetModuleFileNameW, GetModuleHandleExW,
};

/// Frames a stop lists at most.
pub const MAX_FRAMES: usize = 48;

static BASE: AtomicUsize = AtomicUsize::new(0);
static SIZE: AtomicUsize = AtomicUsize::new(0);
static PREFERRED: AtomicUsize = AtomicUsize::new(0);

/// Registers the title's main image. Call once, at the map.
pub fn set_title(base: usize, size: usize, preferred: u64) {
    PREFERRED.store(preferred as usize, Ordering::Relaxed);
    SIZE.store(size, Ordering::Relaxed);
    BASE.store(base, Ordering::Release);
}

/// `(rva, preferred address)` when `address` is inside the title image.
pub fn title_rva(address: usize) -> Option<(usize, usize)> {
    let base = BASE.load(Ordering::Acquire);
    let size = SIZE.load(Ordering::Relaxed);
    if base == 0 || address < base || address - base >= size {
        return None;
    }
    let rva = address - base;
    Some((rva, PREFERRED.load(Ordering::Relaxed) + rva))
}

/// One address as text: `title+0x<rva> va=0x<va>`, `<module>+0x<off>` or the
/// bare address.
#[cold]
pub fn describe(address: usize) -> String {
    if let Some((rva, va)) = title_rva(address) {
        return format!("title+{rva:#x} va={va:#x}");
    }
    module_offset(address).unwrap_or_else(|| format!("{address:#x}"))
}

#[cold]
fn module_offset(address: usize) -> Option<String> {
    let mut module: HMODULE = std::ptr::null_mut();
    // SAFETY: the address is only looked up, never read (FROM_ADDRESS), the reference count is
    // left unchanged and `module` is a live out pointer.
    let found = unsafe {
        GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
            address as *const u16,
            &mut module,
        )
    };
    if found == 0 {
        return None;
    }
    let mut path = [0u16; 260];
    // SAFETY: `module` was just returned by the lookup and the buffer length passed is the
    // buffer's own.
    let len = unsafe { GetModuleFileNameW(module, path.as_mut_ptr(), path.len() as u32) };
    let path = String::from_utf16_lossy(&path[..len as usize]);
    let name = path.rsplit('\\').next().unwrap_or(&path);
    Some(format!("{name}+{:#x}", address - module as usize))
}

/// Walks the current thread's stack, skipping `skip` frames (this function's
/// callers' own plumbing).
#[cold]
#[inline(never)]
pub fn capture(skip: u32) -> Vec<usize> {
    let mut frames = [std::ptr::null_mut::<core::ffi::c_void>(); MAX_FRAMES];
    // SAFETY: the call writes at most MAX_FRAMES entries into `frames`, and no hash is asked for.
    let n = unsafe {
        RtlCaptureStackBackTrace(skip + 1, MAX_FRAMES as u32, frames.as_mut_ptr(), std::ptr::null_mut())
    };
    frames[..n as usize].iter().map(|p| *p as usize).collect()
}

/// Frames [`title_callers`] walks at most: a book create is a few frames
/// below the seam handler the title called, plus the title's allocation
/// funnel and the two frames above it.
pub const CALLER_FRAMES: usize = 16;

/// The title's allocation funnels, as the return addresses (image RVAs) our seam returns to inside them. As a caller they
/// name the funnel, not the code that wanted the resource. A stop skips them and names the next title frames. Data, not a
/// branch: a frame listed here is only skipped in a stop, never handled differently.
pub const FUNNEL_RETURNS: &[usize] = &[0x34c001, 0x6ebb35, 0xad0b5c, 0xb694cf, 0x4ec5496];

/// The first two title frames of `frames` that are not a funnel return
/// ([`FUNNEL_RETURNS`]), innermost first; 0 where there is none. Pure.
pub fn meaningful_callers(frames: &[usize], funnels: &[usize]) -> [usize; 2] {
    let mut out = [0; 2];
    let mut found = frames
        .iter()
        .copied()
        .filter(|pc| title_rva(*pc).is_some_and(|(rva, _)| !funnels.contains(&rva)));
    out[0] = found.next().unwrap_or(0);
    out[1] = found.next().unwrap_or(0);
    out
}

/// The calling thread's two meaningful title frames ([`meaningful_callers`]):
/// the code that asked for the resource a stop is about. A fixed array, no
/// allocation, but 1.6 to 2 µs in the running title: for the stop path only.
#[cold]
#[inline(never)]
pub fn title_callers() -> [usize; 2] {
    let mut frames = [std::ptr::null_mut::<core::ffi::c_void>(); CALLER_FRAMES];
    // SAFETY: `frames` holds `CALLER_FRAMES` writable slots.
    let n = unsafe {
        RtlCaptureStackBackTrace(1, CALLER_FRAMES as u32, frames.as_mut_ptr(), std::ptr::null_mut())
    };
    let mut pcs = [0usize; CALLER_FRAMES];
    for (pc, frame) in pcs.iter_mut().zip(&frames[..n as usize]) {
        *pc = *frame as usize;
    }
    meaningful_callers(&pcs[..n as usize], FUNNEL_RETURNS)
}

/// The `caller=` line naming the first title frame (or saying there is none),
/// then the numbered frame lines; newline-terminated.
#[cold]
pub fn render(frames: &[usize]) -> String {
    let mut out = String::new();
    match frames.iter().find(|pc| title_rva(**pc).is_some()) {
        Some(pc) => {
            let _ = writeln!(out, "STRICT STOP caller={}", describe(*pc));
        }
        None => {
            let _ = writeln!(out, "STRICT STOP caller=<no title frame on the stack>");
        }
    }
    for (i, pc) in frames.iter().enumerate() {
        let _ = writeln!(out, "  #{i:<2} {}", describe(*pc));
    }
    out
}

/// The title frames of `frames` as `0x<rva>>0x<rva>...` (innermost first),
/// at most `most`; `-` when none. A stop field for the threads whose stop is
/// not the one that prints the backtrace (the first stop aborts the process).
#[cold]
pub fn title_chain(frames: &[usize], most: usize) -> String {
    let rvas: Vec<String> =
        frames.iter().filter_map(|pc| title_rva(*pc)).take(most).map(|(rva, _)| format!("{rva:#x}")).collect();
    if rvas.is_empty() { "-".to_owned() } else { rvas.join(">") }
}

/// [`title_chain`] of the calling thread.
#[cold]
#[inline(never)]
pub fn title_chain_here(most: usize) -> String {
    title_chain(&capture(1), most)
}

/// Whether the up to 7 bytes before a return address end with a call:
/// `E8 rel32`, or `FF /2` with a 1- to 6-byte operand (`call r`, `call [r]`,
/// `call [r+d8]`, `call [rip+d32]`, `call [r+d32]`, with or without SIB).
/// `before[6]` is the byte just before the return address. Pure.
fn ends_with_call(before: &[u8; 7]) -> bool {
    if before[2] == 0xE8 {
        return true;
    }
    // Where the FF byte sits for a 2-, 3-, 4-, 6- and 7-byte indirect call.
    [5, 4, 3, 1, 0].iter().any(|&at| before[at] == 0xFF && (before[at + 1] >> 3) & 7 == 2)
}

/// The title return addresses among `words` (stack slots, innermost first):
/// a word inside the title whose preceding bytes (`code`) end with a call.
/// At most `most`. Pure.
pub fn scan_returns(words: &[usize], code: impl Fn(usize) -> Option<[u8; 7]>, most: usize) -> Vec<usize> {
    words
        .iter()
        .copied()
        .filter(|&pc| title_rva(pc).is_some_and(|(rva, _)| rva >= 7))
        .filter(|&pc| code(pc).is_some_and(|before| ends_with_call(&before)))
        .take(most)
        .collect()
}

/// The title return addresses on this thread's stack from `slot` upward
/// (a slot the title wrote, e.g. a hooked function's own return slot), as
/// [`title_chain`]. For a stop entered through a stub without unwind data,
/// where [`capture`] ends at the stub. A scan, so a stale return address
/// left in a frame's locals may appear: a diagnostic, never a decision.
#[cold]
pub fn title_returns_above(slot: usize, most: usize) -> String {
    const SCAN: usize = 0x800;
    let (mut low, mut high) = (0usize, 0usize);
    // SAFETY: two writable out slots.
    unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadStackLimits(&mut low, &mut high) };
    if slot < low || slot % 8 != 0 || slot >= high {
        return "-".to_owned();
    }
    let end = high.min(slot + SCAN);
    // SAFETY: `slot..end` lies in this thread's committed stack (between
    // the live frame of `slot` and the stack base), 8-byte aligned.
    let words = unsafe { std::slice::from_raw_parts(slot as *const usize, (end - slot) / 8) };
    let code = |pc: usize| -> Option<[u8; 7]> {
        // SAFETY: `scan_returns` passes only pcs at least 7 bytes into the
        // mapped title image.
        Some(unsafe { ((pc - 7) as *const [u8; 7]).read_unaligned() })
    };
    title_chain(&scan_returns(words, code, most), most)
}

/// The stop's whole location block for the calling thread.
#[cold]
pub fn here(skip: u32) -> String {
    render(&capture(skip + 1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_title_frame_is_named_with_rva_and_va() {
        set_title(0x7ffd_0000_0000, 0x1000_0000, 0x1_4000_0000);
        let at = 0x7ffd_0000_0000 + 0x1234;
        assert_eq!(describe(at), "title+0x1234 va=0x140001234");
        assert!(title_rva(0x7ffd_0000_0000 + 0x1000_0000).is_none());
        let out = render(&[0x10, at]);
        assert!(out.contains("#1  title+0x1234 va=0x140001234"));
        assert!(out.contains("STRICT STOP caller=title+0x1234 va=0x140001234"));
        assert!(!render(&[0x10]).contains("va="));
        assert_eq!(title_chain(&[0x10, at, at + 4], 1), "0x1234");
        assert_eq!(title_chain(&[0x10, at, at + 4], 8), "0x1234>0x1238");
        assert_eq!(title_chain(&[0x10], 8), "-");
    }

    #[test]
    fn funnel_returns_are_skipped_for_the_creator() {
        set_title(0x7ffd_0000_0000, 0x1000_0000, 0x1_4000_0000);
        let t = |rva: usize| 0x7ffd_0000_0000 + rva;
        let frames = [0x10, t(0x34c001), t(0x2000), 0x20, t(0x3000), t(0x4000)];
        assert_eq!(meaningful_callers(&frames, FUNNEL_RETURNS), [t(0x2000), t(0x3000)]);
        assert_eq!(meaningful_callers(&frames, &[]), [t(0x34c001), t(0x2000)]);
        assert_eq!(meaningful_callers(&[0x10, t(0x6ebb35)], FUNNEL_RETURNS), [0, 0]);
    }

    #[test]
    fn a_stack_scan_keeps_title_words_that_follow_a_call() {
        set_title(0x7ffd_0000_0000, 0x1000_0000, 0x1_4000_0000);
        let t = |rva: usize| 0x7ffd_0000_0000 + rva;
        let code = |pc: usize| -> Option<[u8; 7]> {
            Some(match pc - 0x7ffd_0000_0000 {
                0x4fb0795 => [0, 0, 0xE8, 1, 2, 3, 4],             // call rel32
                0x2000 => [0, 0, 0, 0, 0, 0xFF, 0xD0],            // call rax
                0x3000 => [0, 0, 0, 0, 0, 0x48, 0x8B],            // a mov, no call
                0x4000 => [0x90; 7],                              // nops
                0x5000 => [0, 0, 0, 0, 0xFF, 0x50, 0x20],         // call [rax+20h]
                0x6000 => [0, 0xFF, 0x15, 1, 2, 3, 4],            // call [rip+d32]
                _ => [0; 7],
            })
        };
        let words = [0x10, t(0x4fb0795), t(0x3000), t(0x2000), t(0x4000), t(0x5000), t(0x6000), t(3)];
        assert_eq!(
            scan_returns(&words, code, 8),
            vec![t(0x4fb0795), t(0x2000), t(0x5000), t(0x6000)]
        );
        assert_eq!(scan_returns(&words, code, 1), vec![t(0x4fb0795)]);
    }

    #[test]
    fn our_own_frames_have_a_module_and_offset() {
        let frames = capture(0);
        assert!(!frames.is_empty());
        assert!(describe(frames[0]).contains('+'));
    }
}
