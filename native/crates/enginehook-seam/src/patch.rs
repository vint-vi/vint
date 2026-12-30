//! Detours: our code in place of a title function, which stays callable.
//!
//! ```text
//! function:  jmp relay              ; E9 rel32, over its first instructions
//! relay:     jmp hook               ; E9 rel32, or FF 25 00000000 <hook>
//! original:  <the instructions the jump displaced>
//!            jmp function + length ; E9 rel32
//! ```
//!
//! The function's jump to the relay and the copy's jump back into the
//! function are always direct `jmp rel32`, so the relay page lies within
//! ±2 GiB of the **function**. The relay's own jump to the hook is direct
//! when the hook is within a 32-bit displacement of the relay, and absolute
//! (`jmp [rip+0] <hook>`) otherwise. In the product the absolute form is the
//! normal one: the title's preferred base `0x140000000` is taken by
//! `enginehook.exe`, so the image is relocated about 140 TB away from our handlers,
//! and no page between the two can bridge that.
//!
//! The absolute jump is indirect, so CFG would check it. When the process
//! policy reads as *provably on* the detour is refused **before a byte is
//! written** (a page between function and hook is tried first, so a direct
//! relay can still be used); a policy read as off, or one that cannot be
//! read, admits it. `enginehook.exe` is built without `/guard:cf`, so in the
//! product CFG is off and the absolute relay installs.
//!
//! Calling `original` runs the function as it was: no register is touched on
//! either way, and from the end of the displaced instructions on the
//! function's frame and unwind data are its own (a stack walk from inside it
//! passes through the hook's frame to the title's caller). The copy itself
//! has no unwind data: a walk of a thread caught in those few instructions
//! reads it as a leaf.
//!
//! shortcut: this module does not decode. The window comes from
//! [`crate::arch::displaced`], which decodes the function with iced-x86 and
//! names the displaced bytes (whole instructions, five bytes or more) and
//! the 32-bit fields that are relative to the instruction's end. Here the
//! bytes are compared with the image before anything is written, so another
//! build is refused and not broken. A moved instruction needs one thing
//! changed, a relative displacement, and the caller says where those lie.
//!
//! A direct `call rel32` can be displaced: its field is aimed like a
//! RIP-relative operand, so the copy calls the same function and returns
//! into the copy. A relative branch (`jcc`, `jmp`, the `loop` family)
//! cannot be: widening or re-aiming it is not implemented, `arch::displaced`
//! refuses such a window whole, and the seam declines. Nor can a window that
//! another branch of the function jumps into.
//!
//! Every entry here that writes the title's code asks [`crate::phase`] first:
//! once `enginehook_loader::spawn_main` starts the title's first thread, a write is
//! refused with [`DetourError::AfterStart`] before `VirtualProtect` and before
//! any byte. The 5-byte entry write is not atomic, so the phase check is what
//! keeps the "sites go in before the title runs" contract from being only a
//! comment.

use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use windows_sys::Win32::System::Diagnostics::Debug::FlushInstructionCache;
use windows_sys::Win32::System::Memory::{
    MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_EXECUTE_READ, PAGE_EXECUTE_READWRITE,
    PAGE_READWRITE, VirtualAlloc, VirtualFree, VirtualProtect,
};
use windows_sys::Win32::System::Threading::GetCurrentProcess;

use crate::mitigation::Mitigations;
use crate::phase::TooLate;

/// A `jmp rel32`: five bytes, the only transfer the function and the copy
/// use.
const JUMP_LEN: usize = 5;
/// `jmp [rip+0]`, followed by the absolute address: the relay's jump to a
/// hook a 32-bit displacement cannot reach (the product's normal case).
const ABS_JUMP: [u8; 6] = [0xFF, 0x25, 0, 0, 0, 0];
const ABS_LEN: usize = ABS_JUMP.len() + 8;
/// The most bytes a detour displaces: a five-byte jump can end inside an
/// instruction of up to fifteen.
const MAX_DISPLACED: usize = 19;
/// The most bytes a stub [`call_stub`] may hold (one slot has to fit it).
const MAX_STUB: usize = 48;
/// One detour's room in a page: the relay, the copy and the jump back.
const DETOUR_SLOT: usize = ABS_LEN + MAX_DISPLACED + JUMP_LEN;
/// One detour's or stub's room in a page: whichever is larger, to a slot.
const SLOT: usize = (if DETOUR_SLOT > MAX_STUB { DETOUR_SLOT } else { MAX_STUB }).next_multiple_of(16);
const PAGE: usize = 0x1000;
/// How far from a function a page of an earlier detour may lie to serve it
/// too. A new page lies within a 32-bit jump of the function; the rest is
/// for what the displaced instructions address, elsewhere in the image.
const REACH: usize = 0x6000_0000;

/// Our pages and how much of each is used.
static PAGES: Mutex<Vec<(usize, usize)>> = Mutex::new(Vec::new());

/// Held across [`write_ours`]'s protect, copy and restore: the pages'
/// protection is process-wide state shared by every writer.
static PROTECT: Mutex<()> = Mutex::new(());

#[derive(Debug, thiserror::Error)]
pub enum DetourError {
    #[error("a detour displaces 5 to {MAX_DISPLACED} bytes and a patch as many as it replaces, not {0}")]
    Length(usize),
    #[error("a displacement at {0} is not inside the displaced bytes")]
    Displacement(usize),
    #[error("the code at {0:#x} is not the code the hook was written for")]
    OtherCode(usize),
    #[error("no free page near {0:#x}")]
    NoRoom(usize),
    #[error("{0:#x} is out of reach of a 32-bit displacement")]
    Reach(usize),
    #[error("{0:#x} is only reachable with an indirect jump, which CFG checks; the site is left as it was")]
    IndirectUnderCfg(usize),
    #[error("the code at {0:#x} cannot be made writable")]
    Protect(usize),
    #[error("the other threads could not be held while the code at {0:#x} is written")]
    Threads(usize),
    /// The title has started: a code write is refused before any byte. This is
    /// [`crate::phase`]'s guard, named after the phase it comes from.
    #[error(transparent)]
    AfterStart(#[from] TooLate),
}


/// Says why a write of the title's code was refused, once, where the reason
/// is still known: the installers answer with their own refusal name only.
/// A title address is shown as its image offset.
#[cold]
fn refused(what: &'static str, target: usize, error: &DetourError) {
    let at = crate::stack::describe(target);
    tracing::error!(what, at = %at, %error, "seam: the write is refused");
}

fn named<T>(what: &'static str, target: usize, result: Result<T, DetourError>) -> Result<T, DetourError> {
    result.inspect_err(|error| refused(what, target, error))
}

/// The five bytes of `jmp rel32` from `at` to `to`, if the displacement
/// fits.
fn branch(at: usize, to: usize) -> Result<[u8; JUMP_LEN], DetourError> {
    let rel = i32::try_from(to as i64 - (at as i64 + JUMP_LEN as i64))
        .map_err(|_| DetourError::Reach(to))?;
    let mut bytes = [0xE9u8; JUMP_LEN];
    bytes[1..].copy_from_slice(&rel.to_le_bytes());
    Ok(bytes)
}

/// The relay's jump from `at` to `hook`: a direct `jmp rel32` when the hook
/// is within a 32-bit displacement, else `jmp [rip+0]; <hook>`, which works
/// at any distance. The returned length says how many of the bytes are the
/// jump: [`JUMP_LEN`] or [`ABS_LEN`].
fn transfer(at: usize, hook: usize) -> ([u8; ABS_LEN], usize) {
    let mut bytes = [0u8; ABS_LEN];
    if let Ok(direct) = branch(at, hook) {
        bytes[..JUMP_LEN].copy_from_slice(&direct);
        (bytes, JUMP_LEN)
    } else {
        bytes[..ABS_JUMP.len()].copy_from_slice(&ABS_JUMP);
        bytes[ABS_JUMP.len()..].copy_from_slice(&(hook as u64).to_le_bytes());
        (bytes, ABS_LEN)
    }
}

/// Whether a five-byte jump at `at` reaches `to`.
fn reaches(at: usize, to: usize) -> bool {
    i32::try_from(to as i64 - (at as i64 + JUMP_LEN as i64)).is_ok()
}

/// A free slot of ours: its page and its address. A five-byte jump from
/// `target` reaches the slot; when `hook` is given, the slot's own five-byte
/// jump reaches it too (a direct relay), and when no page can do both this
/// is [`DetourError::Reach`] and no page is allocated. Nothing is written;
/// the slot is reserved.
fn slot_for(target: usize, hook: Option<usize>) -> Result<(usize, usize), DetourError> {
    let mut pages = PAGES.lock().unwrap_or_else(|e| e.into_inner());
    let serves = |&(page, used): &(usize, usize)| {
        page.abs_diff(target) <= REACH
            && used + SLOT <= PAGE
            && reaches(target, page + used)
            && hook.is_none_or(|hook| reaches(page + used, hook))
    };
    let index = match pages.iter().position(serves) {
        Some(index) => index,
        None => {
            let page = fresh_page(target, hook)?;
            pages.push((page, 0));
            pages.len() - 1
        }
    };
    let (page, used) = pages[index];
    pages[index].1 = used + SLOT;
    Ok((page, page + used))
}

/// Gives back a slot [`slot_for`] reserved and nothing has used: when it is
/// the last slot of its page, the page's fill falls back to it. A slot that
/// is not the last stays reserved (a later slot is already placed after it).
fn release_slot(page: usize, slot: usize) {
    let mut pages = PAGES.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(entry) = pages.iter_mut().find(|(p, _)| *p == page)
        && entry.1 == slot - page + SLOT
    {
        entry.1 = slot - page;
    }
}

/// The addresses `page` may take for a slot that `target` reaches and that
/// reaches `hook`: the two 32-bit windows, intersected. `None` when they do
/// not meet, which is the only entirely hopeless case.
fn feasible(target: usize, hook: Option<usize>) -> Option<(i64, i64)> {
    const MIN: i64 = i32::MIN as i64;
    const MAX: i64 = i32::MAX as i64;
    let t = target as i64;
    let (mut low, mut high) = (t + JUMP_LEN as i64 + MIN, t + JUMP_LEN as i64 + MAX);
    if let Some(hook) = hook {
        let h = hook as i64;
        low = low.max(h - JUMP_LEN as i64 - MAX);
        high = high.min(h - JUMP_LEN as i64 - MIN);
    }
    (low <= high).then_some((low, high))
}

/// A fresh page of ours with the same reach as [`slot_for`]'s slot: a jump
/// from `target` reaches the page, and the page's own jump reaches `hook`.
///
/// The pages are probed nearest-first on the hook's side of `target` and
/// then on the other side, so a hook the function cannot reach directly is
/// still served by a page between them. A page that does not have both
/// reaches is released and the next candidate tried.
fn fresh_page(target: usize, hook: Option<usize>) -> Result<usize, DetourError> {
    const GRANULE: usize = 0x1_0000;
    // 2 GiB of 64 KiB steps on each side: a 32-bit displacement's reach.
    const STEPS: usize = 0x8000;
    let (low, high) = feasible(target, hook)
        .ok_or_else(|| DetourError::Reach(hook.unwrap_or(target)))?;
    let t = target as i64;
    let upward = hook.is_none_or(|hook| hook >= target);
    let mut up = t;
    let mut down = t;
    for _ in 0..STEPS {
        up += GRANULE as i64;
        down -= GRANULE as i64;
        for hint in if upward { [up, down] } else { [down, up] } {
            if hint < low || hint > high || hint < 0x1_0000 {
                continue;
            }
            // SAFETY: a fresh allocation at that address, or null; it is
            // released again when it does not have the reaches wanted.
            let page = unsafe {
                VirtualAlloc(
                    hint as usize as *const core::ffi::c_void,
                    PAGE,
                    MEM_COMMIT | MEM_RESERVE,
                    PAGE_READWRITE,
                )
            } as usize;
            if page == 0 {
                continue;
            }
            if reaches(target, page) && hook.is_none_or(|hook| reaches(page, hook)) {
                return Ok(page);
            }
            // SAFETY: the allocation just made.
            unsafe { VirtualFree(page as *mut core::ffi::c_void, 0, MEM_RELEASE) };
        }
    }
    Err(DetourError::NoRoom(target))
}

/// Copies `code` into `at` in `page` of ours and makes the page executable
/// again; nothing runs it yet. Refuses, writing nothing, if the page cannot
/// be made writable.
fn write_ours(page: usize, at: usize, code: &[u8]) -> Result<(), DetourError> {
    // A page is shared by the slots of several detours ([`slot_for`]); its
    // protection is one per page, so the writable window of one write must
    // not be closed by another writer's restore before its copy is done.
    let _protect = PROTECT.lock().unwrap_or_else(|e| e.into_inner());
    // SAFETY: a page of ours, executable whenever a detour in it can run
    // (other slots of it may be running now); made writable for the write.
    unsafe {
        let mut was = 0u32;
        if VirtualProtect(page as *const _, PAGE, PAGE_EXECUTE_READWRITE, &mut was) == 0 {
            return Err(DetourError::Protect(page));
        }
        std::ptr::copy_nonoverlapping(code.as_ptr(), at as *mut u8, code.len());
        let restored = VirtualProtect(page as *const _, PAGE, PAGE_EXECUTE_READ, &mut was);
        FlushInstructionCache(GetCurrentProcess(), at as *const _, code.len());
        if restored == 0 {
            return Err(DetourError::Protect(page));
        }
    }
    Ok(())
}

/// Puts `hook` in place of the function at `target`, whose first bytes are
/// `displaced`, and stores in `original` what to call for the function as
/// it was (same signature), before the first call can reach the hook.
/// `rip_relative` holds the offsets in `displaced` of the 32-bit
/// displacements of RIP-relative operands. On an error the function is as
/// it was, and `original` is unset.
///
/// The relay is `jmp hook` (direct when the hook is in reach of the relay,
/// else `jmp [rip+0]; <hook>`) and the copy ends in
/// `jmp target + displaced.len()`; the function's jump to the relay and the
/// copy's jump back are always direct `rel32`. The relay page is within
/// ±2 GiB of `target`; the hook may be anywhere. An absolute relay under a
/// CFG policy that reads as on is refused before anything is written.
///
/// # Safety
/// `target` is the start of a function in mapped code whose first
/// `displaced.len()` bytes are whole instructions that no branch targets and
/// that hold no relative branch but a direct `call`; `hook` has the
/// function's signature and lives as long as the process; no thread is
/// executing those bytes (the write over them is not atomic: detours go in
/// before the title runs).
pub unsafe fn detour(
    target: usize,
    displaced: &[u8],
    rip_relative: &[usize],
    hook: usize,
    original: &AtomicUsize,
) -> Result<(), DetourError> {
    // SAFETY: as this function's contract.
    named("detour", target, unsafe { detour_with(target, displaced, rip_relative, hook, original, *Mitigations::current()) })
}

/// [`detour`] over an exported function of a system library, for a measuring
/// build: its first bytes are read here, since they differ between Windows
/// versions. [`DetourError::OtherCode`] when they cannot be moved.
///
/// # Safety
/// `target` is an export's first instruction with 32 mapped bytes behind it;
/// `hook` has its signature and lives as long as the process. Other threads
/// may be calling it and may stand in its first instructions (the loader's
/// own threads do, from before `main`): they are held while the entry is
/// written and moved over to the copy.
pub unsafe fn detour_export(target: usize, hook: usize, original: &AtomicUsize) -> Result<(), DetourError> {
    const READ: usize = 32;
    // SAFETY: by contract.
    let (bytes, relative) = unsafe { crate::arch::displaced(target, target + READ) }.ok_or(DetourError::OtherCode(target))?;
    // SAFETY: whole instructions, just decoded; the rest by contract.
    unsafe { place(target, &bytes, &relative, hook, original, *Mitigations::current(), true) }
}

/// [`detour`] with the process mitigations given, so the CFG admission of
/// the absolute relay can be exercised without changing the host's policy.
///
/// # Safety
/// As [`detour`].
pub(crate) unsafe fn detour_with(
    target: usize,
    displaced: &[u8],
    rip_relative: &[usize],
    hook: usize,
    original: &AtomicUsize,
    mitigations: Mitigations,
) -> Result<(), DetourError> {
    // SAFETY: as this function's contract.
    unsafe { place(target, displaced, rip_relative, hook, original, mitigations, false) }
}

/// The detour itself. `others`: threads may be executing the entry, and are
/// held while it is written.
///
/// # Safety
/// As [`detour`], but for the threads when `others` is set.
unsafe fn place(
    target: usize,
    displaced: &[u8],
    rip_relative: &[usize],
    hook: usize,
    original: &AtomicUsize,
    mitigations: Mitigations,
    others: bool,
) -> Result<(), DetourError> {
    // The title's code may not be written once its first thread runs. Before
    // every other check, so the refusal is the phase's and no byte is read for
    // a decision, let alone written.
    crate::phase::writable(target)?;
    let len = displaced.len();
    if !(JUMP_LEN..=MAX_DISPLACED).contains(&len) {
        return Err(DetourError::Length(len));
    }
    if let Some(&at) = rip_relative.iter().find(|&&at| at + 4 > len) {
        return Err(DetourError::Displacement(at));
    }
    // SAFETY: mapped code, by contract.
    if unsafe { std::slice::from_raw_parts(target as *const u8, len) } != displaced {
        return Err(DetourError::OtherCode(target));
    }
    // Everything is laid out, and every displacement checked, before a byte
    // is written: a refusal leaves the function untouched.
    //
    // A page whose jump reaches the hook gives a direct relay and is
    // preferred; when no page can do both, the relay holds the absolute
    // address, which is what the product always needs (the title is ~140 TB
    // from our handlers). That branch is indirect, so it is refused under a
    // CFG policy that reads as on.
    let (page, relay) = match slot_for(target, Some(hook)) {
        Ok((page, relay)) => (page, relay),
        Err(_) if mitigations.prohibits_indirect_targets() => {
            return Err(DetourError::IndirectUnderCfg(hook));
        }
        Err(_) => slot_for(target, None)?,
    };
    // The slot is reserved: any refusal before the entry is written gives
    // it back, so a failed install does not use up the page.
    let laid = (|| -> Result<([u8; JUMP_LEN], usize), DetourError> {
        let (relay_code, jump_len) = transfer(relay, hook);
        let copy = relay + jump_len;
        let mut code = Vec::with_capacity(jump_len + len + JUMP_LEN);
        code.extend_from_slice(&relay_code[..jump_len]);
        code.extend_from_slice(displaced);
        for &at in rip_relative {
            // The operand is where it was; the instruction is not.
            let field = jump_len + at;
            let old = i32::from_le_bytes(code[field..field + 4].try_into().expect("four bytes"));
            let aimed = (target + at + 4).wrapping_add_signed(old as isize);
            let new = i32::try_from(aimed as i64 - (copy + at + 4) as i64)
                .map_err(|_| DetourError::Reach(aimed))?;
            code[field..field + 4].copy_from_slice(&new.to_le_bytes());
        }
        code.extend_from_slice(&branch(copy + len, target + len)?);
        let site = branch(target, relay)?;
        write_ours(page, relay, &code)?;
        Ok((site, copy))
    })();
    let (site, copy) = match laid {
        Ok(laid) => laid,
        Err(error) => {
            release_slot(page, relay);
            return Err(error);
        }
    };
    // Before the entry leads to the hook: a thread that calls the function
    // the moment after finds it.
    original.store(copy, Ordering::Release);
    let written = (|| {
        // From here to its end nothing allocates or takes a lock.
        let held = if others { Some(crate::held::Held::all().ok_or(DetourError::Threads(target))?) } else { None };
        // SAFETY: the function's first bytes, by contract, made writable for
        // the jump and given their protection back. No error follows the
        // write, so the entry is either whole or untouched.
        unsafe {
            let mut was = 0u32;
            if VirtualProtect(target as *const _, len, PAGE_EXECUTE_READWRITE, &mut was) == 0 {
                return Err(DetourError::Protect(target));
            }
            let free = held.as_ref().is_none_or(|h| h.move_out(target, len, copy));
            if free {
                let entry = std::slice::from_raw_parts_mut(target as *mut u8, len);
                // The jump, and traps over what is left of the last instruction.
                entry[..JUMP_LEN].copy_from_slice(&site);
                entry[JUMP_LEN..].fill(0xCC);
            }
            VirtualProtect(target as *const _, len, was, &mut was);
            FlushInstructionCache(GetCurrentProcess(), target as *const _, len);
            if free { Ok(()) } else { Err(DetourError::Threads(target)) }
        }
    })();
    if let Err(error) = written {
        original.store(0, Ordering::Release);
        // A thread moved to the copy may still be in it: that slot stays.
        if !matches!(error, DetourError::Threads(_)) {
            release_slot(page, relay);
        }
        return Err(error);
    }
    enginehook_contract::trace!(
        target = format_args!("{target:#x}"),
        relay = format_args!("{relay:#x}"),
        hook = format_args!("{hook:#x}"),
        "detour: placed"
    );
    Ok(())
}

/// The 32-bit displacement that takes a five-byte jump or call at `target`
/// to `hook`: to the hook itself where it is in reach, else to a relay of
/// ours whose own jump is direct (a page between the two) or absolute (the
/// product's case). Refuses, before anything is written, when CFG reads as
/// on and only the absolute relay is possible.
fn reach(target: usize, hook: usize, mitigations: Mitigations) -> Result<i32, DetourError> {
    if reaches(target, hook) {
        return i32::try_from(hook as i64 - (target as i64 + JUMP_LEN as i64))
            .map_err(|_| DetourError::Reach(hook));
    }
    let at = match slot_for(target, Some(hook)) {
        Ok((page, at)) => {
            let relay = branch(at, hook)?;
            write_ours(page, at, &relay)?;
            at
        }
        Err(_) if mitigations.prohibits_indirect_targets() => {
            return Err(DetourError::IndirectUnderCfg(hook));
        }
        Err(_) => {
            let (page, at) = slot_for(target, None)?;
            let (relay, len) = transfer(at, hook);
            write_ours(page, at, &relay[..len])?;
            at
        }
    };
    let to = i32::try_from(at as i64 - (target as i64 + JUMP_LEN as i64))
        .map_err(|_| DetourError::Reach(at))?;
    Ok(to)
}

/// Puts `hook` in place of the function at `target` for good: the
/// function's entry jumps to the hook (directly, or through a relay in a
/// page of ours when the hook is out of a 32-bit jump's reach) and nothing
/// that can run the function as it was is kept. `entry` names the
/// function's first bytes, compared with the image before anything is
/// written, so another build is refused and not broken. On an error the
/// function is as it was.
///
/// The bytes the jump covers are never run again, so unlike [`detour`]'s
/// they may hold a relative call or branch, or a RIP-relative operand. What
/// is still required: `entry` is whole instructions of five bytes or more
/// (the jump's five, with traps over the rest of the last), no thread is
/// inside them while they are written, and the function is at least as long
/// as the jump.
///
/// # Safety
/// `target` is the start of a function in mapped code, at least five bytes
/// long, whose first bytes are `entry`; `hook` has the function's signature
/// and does all the function did that its callers rely on, and lives as long
/// as the process; no thread is executing those bytes (replacements go in
/// before the title runs).
pub unsafe fn replace(target: usize, entry: &[u8], hook: usize) -> Result<(), DetourError> {
    // SAFETY: as this function's contract.
    named("replace", target, unsafe { replace_with(target, entry, hook, *Mitigations::current()) })
}

/// [`replace`] with the process mitigations given, so the CFG admission of
/// the absolute relay can be exercised without changing the host's policy.
///
/// # Safety
/// As [`replace`].
unsafe fn replace_with(
    target: usize,
    entry: &[u8],
    hook: usize,
    mitigations: Mitigations,
) -> Result<(), DetourError> {
    // The title's code may not be written once its first thread runs; before
    // every other check and before any byte.
    crate::phase::writable(target)?;
    let len = entry.len();
    if !(5..=MAX_DISPLACED).contains(&len) {
        return Err(DetourError::Length(len));
    }
    // SAFETY: mapped code, by contract.
    if unsafe { std::slice::from_raw_parts(target as *const u8, len) } != entry {
        return Err(DetourError::OtherCode(target));
    }
    let jump = reach(target, hook, mitigations)?;
    // SAFETY: the function's first bytes, by contract, made writable for the
    // jump and given their protection back.
    unsafe {
        let mut old = 0u32;
        if VirtualProtect(target as *const _, len, PAGE_EXECUTE_READWRITE, &mut old) == 0 {
            return Err(DetourError::Protect(target));
        }
        let bytes = std::slice::from_raw_parts_mut(target as *mut u8, len);
        bytes[0] = 0xE9;
        bytes[1..5].copy_from_slice(&jump.to_le_bytes());
        bytes[5..].fill(0xCC);
        VirtualProtect(target as *const _, len, old, &mut old);
        FlushInstructionCache(GetCurrentProcess(), target as *const _, len);
    }
    enginehook_contract::trace!(
        target = format_args!("{target:#x}"),
        hook = format_args!("{hook:#x}"),
        "replacement: placed"
    );
    Ok(())
}

/// Makes the call at `target` (the five bytes `old`: `E8` and a 32-bit
/// displacement) call `hook` in place of the function it named; the
/// arguments and the return are the instruction's own, so `hook` has the
/// signature of the function it stands in for at this one site. On an error
/// the code is as it was.
///
/// # Safety
/// `target` is a direct call in mapped code whose bytes are `old`; `hook`
/// may be called there and lives as long as the process; no thread is
/// executing those bytes (they go in before the title runs).
pub unsafe fn call_site(target: usize, old: &[u8; 5], hook: usize) -> Result<(), DetourError> {
    // SAFETY: as this function's contract.
    named("call-site", target, unsafe { call_site_with(target, old, hook, *Mitigations::current()) })
}

/// [`call_site`] with the process mitigations given, so the CFG admission of
/// the absolute relay can be exercised without changing the host's policy.
///
/// # Safety
/// As [`call_site`].
unsafe fn call_site_with(
    target: usize,
    old: &[u8; 5],
    hook: usize,
    mitigations: Mitigations,
) -> Result<(), DetourError> {
    // Before the call is inspected, laid out or reached: the title may not be
    // running when its code changes.
    crate::phase::writable(target)?;
    if old[0] != 0xE8 {
        return Err(DetourError::OtherCode(target));
    }
    // SAFETY: mapped code, by contract.
    if unsafe { std::slice::from_raw_parts(target as *const u8, 5) } != old {
        return Err(DetourError::OtherCode(target));
    }
    let to = reach(target, hook, mitigations)?;
    let mut new = [0xE8u8; 5];
    new[1..].copy_from_slice(&to.to_le_bytes());
    // SAFETY: as this function's contract.
    unsafe { patch(target, old, &new) }
}

/// `len` zeroed, writable bytes of ours that a 32-bit displacement in code
/// near `target` reaches, for a table of the title's moved out of its
/// image ([`patch`] then aims the instructions that address it). Never
/// freed.
pub fn near_data(target: usize, len: usize) -> Result<usize, DetourError> {
    crate::near::near_block(target, 0, len).map(|p| p as usize).ok_or(DetourError::NoRoom(target))
}

/// Copies `code` into a fresh page within rel32 of `target`, makes the page
/// `PAGE_EXECUTE_READ` and returns its address. The page is leaked, like a
/// detour's: title code calls into it for the life of the process.
///
/// This is the placement [`jump_stub`] and [`crate::site`] use; the caller
/// writes the branch to it (a direct `e9`/`e8` rel32, so CFG has nothing to
/// check).
pub fn place_code(target: usize, code: &[u8]) -> Result<usize, DetourError> {
    place_code_at(target, |_| Ok(code.to_vec()))
}

/// [`place_code`] with the code built once the page's address is known: a
/// stub's direct legs are filled for where it will lie. `build` is called
/// with the page address before anything is written; if it refuses, the page
/// is released and nothing is touched.
pub fn place_code_at(
    target: usize,
    build: impl FnOnce(usize) -> Result<Vec<u8>, DetourError>,
) -> Result<usize, DetourError> {
    let page = crate::near::near(target, 0).ok_or(DetourError::NoRoom(target))? as usize;
    let code = match build(page) {
        Ok(code) => code,
        Err(error) => {
            // SAFETY: the fresh allocation just made, empty of code.
            unsafe { VirtualFree(page as *mut core::ffi::c_void, 0, MEM_RELEASE) };
            return Err(error);
        }
    };
    if code.is_empty() || code.len() > PAGE {
        // SAFETY: as above.
        unsafe { VirtualFree(page as *mut core::ffi::c_void, 0, MEM_RELEASE) };
        return Err(DetourError::Length(code.len()));
    }
    // SAFETY: our fresh page, writable from `tls::near`, and nothing runs it
    // yet; it is made executable before any branch to it goes in. No page is
    // ever both writable and executable (`W^X`).
    unsafe {
        std::ptr::copy_nonoverlapping(code.as_ptr(), page as *mut u8, code.len());
        let mut old = 0u32;
        if VirtualProtect(page as *const _, PAGE, PAGE_EXECUTE_READ, &mut old) == 0 {
            return Err(DetourError::Protect(page));
        }
        FlushInstructionCache(GetCurrentProcess(), page as *const _, code.len());
    }
    Ok(page)
}

/// Puts `stub` in a page of ours near `target` and writes a five-byte jump
/// to it over the instructions `old` there (whole instructions, five to
/// nineteen bytes; what is left of them becomes no-ops). The stub does what
/// `old` did, and more, then continues the function itself; it must leave
/// every register the title still needs as the displaced instructions
/// would have. Returns the stub's address. On an error the code at `target`
/// is as it was.
///
/// # Safety
/// `target` is mapped code whose bytes `old` are whole instructions that no
/// branch enters but at their first; `stub` may run in their place and lives
/// as long as the process; no thread is executing those bytes (stubs go in
/// before the title runs).
pub unsafe fn jump_stub(target: usize, old: &[u8], stub: &[u8]) -> Result<usize, DetourError> {
    // Before the stub page is placed as well as before the title is written.
    crate::phase::writable(target)?;
    if !(5..=MAX_DISPLACED).contains(&old.len()) {
        return Err(DetourError::Length(old.len()));
    }
    let at = place_code(target, stub)?;
    let to =
        i32::try_from(at as i64 - (target + 5) as i64).map_err(|_| DetourError::Reach(at))?;
    let mut new = vec![0x90u8; old.len()];
    new[0] = 0xE9;
    new[1..5].copy_from_slice(&to.to_le_bytes());
    // SAFETY: as this function's contract; `patch` compares `old` first.
    unsafe { patch(target, old, &new)? };
    Ok(at)
}

/// Writes `new` over the bytes `old` of title code at `target` (whole
/// instructions of the same length). On an error the code is as it was.
///
/// # Safety
/// `target` is mapped code whose bytes `old` are whole instructions, and
/// `new` is code that may stand there; no thread is executing those bytes
/// (patches go in before the title runs).
pub unsafe fn patch(target: usize, old: &[u8], new: &[u8]) -> Result<(), DetourError> {
    // SAFETY: as this function's contract.
    named("patch", target, unsafe { write_title(target, old, new) })
}

/// [`patch`] itself.
///
/// # Safety
/// As [`patch`].
unsafe fn write_title(target: usize, old: &[u8], new: &[u8]) -> Result<(), DetourError> {
    // The one byte writer: every caller (call site, stub, replacement) is
    // refused here, before `VirtualProtect` and before any byte.
    crate::phase::writable(target)?;
    let len = old.len();
    if len == 0 || new.len() != len {
        return Err(DetourError::Length(new.len()));
    }
    // SAFETY: mapped code, by contract; made writable for the write and
    // given its protection back.
    unsafe {
        if std::slice::from_raw_parts(target as *const u8, len) != old {
            return Err(DetourError::OtherCode(target));
        }
        let mut before = 0u32;
        if VirtualProtect(target as *const _, len, PAGE_EXECUTE_READWRITE, &mut before) == 0 {
            return Err(DetourError::Protect(target));
        }
        std::ptr::copy_nonoverlapping(new.as_ptr(), target as *mut u8, len);
        VirtualProtect(target as *const _, len, before, &mut before);
        FlushInstructionCache(GetCurrentProcess(), target as *const _, len);
    }
    Ok(())
}

/// Writes `new` over the bytes `old` of title data at `target` (a read-only
/// table the title reads at its own init, e.g. a configuration row in
/// `.rdata`). Same guards as [`patch`]: refused once the title runs, the
/// bytes compared before the write, the page given its protection back. The
/// page is made read-write only, never executable. On an error the data is as
/// it was.
///
/// # Safety
/// `target` is mapped title data of `old.len()` bytes; no thread reads it yet
/// (data rows go in before the title runs).
pub unsafe fn patch_data(target: usize, old: &[u8], new: &[u8]) -> Result<(), DetourError> {
    crate::phase::writable(target)?;
    let len = old.len();
    if len == 0 || new.len() != len {
        return Err(DetourError::Length(new.len()));
    }
    // SAFETY: mapped data, by contract; made writable for the write and given
    // its protection back.
    unsafe {
        if std::slice::from_raw_parts(target as *const u8, len) != old {
            return Err(DetourError::OtherCode(target));
        }
        let mut before = 0u32;
        if VirtualProtect(target as *const _, len, PAGE_READWRITE, &mut before) == 0 {
            return Err(DetourError::Protect(target));
        }
        std::ptr::copy_nonoverlapping(new.as_ptr(), target as *mut u8, len);
        VirtualProtect(target as *const _, len, before, &mut before);
    }
    Ok(())
}

/// Puts `stub` (position-independent code that ends in `ret` and leaves
/// every register the title's code at `target` still needs) in a page of
/// ours near `target` and writes a call to it over the instructions `old`
/// there (whole instructions, five bytes or more; what is left of them
/// becomes no-ops). The stub does what `old` did, and more. On an error the
/// code is as it was.
///
/// # Safety
/// `target` is mapped code whose bytes `old` are whole instructions that no
/// branch enters but at their first; `stub` may run in their place; no
/// thread is executing those bytes (stubs go in before the title runs).
pub unsafe fn call_stub(target: usize, old: &[u8], stub: &[u8]) -> Result<(), DetourError> {
    // Before the stub's slot is reserved or written.
    crate::phase::writable(target)?;
    if !(JUMP_LEN..=MAX_DISPLACED).contains(&old.len()) {
        return Err(DetourError::Length(old.len()));
    }
    if stub.len() > SLOT {
        return Err(DetourError::Length(stub.len()));
    }
    let (page, at) = slot_for(target, None)?;
    let to = i32::try_from(at as i64 - (target as i64 + JUMP_LEN as i64))
        .map_err(|_| DetourError::Reach(at))?;
    write_ours(page, at, stub)?;
    let mut new = vec![0x90u8; old.len()];
    new[0] = 0xE8;
    new[1..JUMP_LEN].copy_from_slice(&to.to_le_bytes());
    // SAFETY: as this function's contract.
    unsafe { patch(target, old, &new) }
}

/// The loader's writer, exercised on synthetic executable pages. The cases
/// are ported from an earlier inline-hook test suite where a primitive
/// exists here: the loader finds the displaced window with `crate::arch`, so the
/// decoder cases live in `arch.rs` and this module tests what writes bytes.
#[cfg(test)]
mod tests;

