//! The hook path's one x86-64 decoder: the instruction window a detour
//! displaces, and the boundaries of a window a site declares.
//!
//! The enginehook installer ([`crate::site`]) reads code through this module,
//! so the hook path has exactly one decoder and one answer to "where does the
//! fourth whole instruction end". It is `iced-x86`, already a workspace
//! dependency.
//!
//! [`displaced`] accepts a window of RIP-relative operands and of direct
//! `call rel32` (its field is aimed like a RIP-relative one, see
//! [`crate::patch`]). It refuses a window that holds any other relative
//! branch — `jcc`, `jmp`, the `loop` family — and a window that a branch
//! later in the scanned code jumps into. A refused window is a clean
//! refusal: the seam declines and the engine's own path runs.
//!
//! Widening a rel8 branch into a rel32 one (`jcc` `0f 8x`, `jmp` `e9`, the
//! `loop` family as `loop +2; jmp short +5; jmp rel32`), as Victory's
//! trampoline does, is **not implemented**. It belongs here, as a second
//! window form, and is to be added only when a measured seam needs its entry
//! prologue to cover a short branch. Until then such a site is refused, never
//! guessed at.

use iced_x86::{Decoder, DecoderOptions, FlowControl};

/// The fewest bytes a detour displaces: the five of its `jmp rel32`.
pub(crate) const MIN_WINDOW: usize = 5;
/// The most bytes a site's expected window may hold.
pub(crate) const MAX_WINDOW: usize = 64;

/// The first whole instructions of `[target, end)` that a detour displaces
/// (five bytes or more), with the offsets of the 32-bit fields that are
/// relative to the instruction's end: RIP-relative operands and direct
/// calls. `None` if they hold any other relative branch, if an instruction
/// is not whole, or if code up to `end` branches into them.
///
/// `end` is both the last readable byte and the extent of the search for
/// branches into the window. A caller that knows the function's end passes
/// it (no branch of the function can then be missed); a caller that knows
/// only the declared window passes that window's end, and a branch from
/// beyond it into the window is the table's to have verified.
///
/// # Safety
/// `[target, end)` is mapped code that starts at an instruction.
pub(crate) unsafe fn displaced(target: usize, end: usize) -> Option<(Vec<u8>, Vec<usize>)> {
    if end < target {
        return None;
    }
    // SAFETY: by contract.
    let code = unsafe { std::slice::from_raw_parts(target as *const u8, end - target) };
    let mut decoder = Decoder::with_ip(64, code, target as u64, DecoderOptions::NONE);
    let mut len = 0;
    let mut relative = Vec::new();
    while len < MIN_WINDOW {
        let ins = decoder.decode();
        if ins.is_invalid() {
            return None;
        }
        let offsets = decoder.get_constant_offsets(&ins);
        match ins.flow_control() {
            FlowControl::Next => {
                if ins.is_ip_rel_memory_operand() {
                    if offsets.displacement_size() != 4 {
                        return None;
                    }
                    relative.push(len + offsets.displacement_offset());
                }
            }
            // `call rel32`: its field is aimed like a RIP-relative one.
            FlowControl::Call if ins.len() == 5 && code[len] == 0xE8 => relative.push(len + 1),
            _ => return None,
        }
        len += ins.len();
    }
    while decoder.can_decode() {
        let ins = decoder.decode();
        if ins.is_invalid() {
            break;
        }
        if matches!(
            ins.flow_control(),
            FlowControl::ConditionalBranch | FlowControl::UnconditionalBranch
        ) {
            let to = ins.near_branch_target() as usize;
            if to > target && to < target + len {
                return None;
            }
        }
    }
    Some((code[..len].to_vec(), relative))
}

/// The offset of the first `call`/`jmp` in `bytes` whose target is not a
/// `rel32` immediate, or of the first byte that does not decode as an
/// instruction; `None` when the bytes are straight code with no indirect
/// branch.
///
/// This is the CFG admission test for bytes a seam supplies (a stub under
/// [`crate::site::Injection::CallStub`] or `JumpStub`): CFG checks an
/// indirect branch and nothing else, so only bytes this answers `None` for
/// are admitted while the policy may check them. A byte that does not decode
/// is `Some` on purpose: the answer to "is there an indirect branch" is not
/// proven, and an unproven stub is refused rather than guessed at.
pub(crate) fn indirect(bytes: &[u8]) -> Option<usize> {
    let mut decoder = Decoder::with_ip(64, bytes, 0, DecoderOptions::NONE);
    while decoder.can_decode() {
        let at = decoder.ip() as usize;
        let ins = decoder.decode();
        if ins.is_invalid() {
            return Some(at);
        }
        if matches!(
            ins.flow_control(),
            FlowControl::IndirectBranch | FlowControl::IndirectCall
        ) {
            return Some(at);
        }
    }
    None
}

/// Checks that `bytes` is a whole number of instructions from its first
/// byte: what a declared window and the bytes written over it both must be.
/// Returns the instruction boundaries (offsets, including 0 and
/// `bytes.len()`), or the offset of the instruction that runs past the end.
pub(crate) fn boundaries(bytes: &[u8]) -> Result<Vec<usize>, usize> {
    let mut decoder = Decoder::with_ip(64, bytes, 0, DecoderOptions::NONE);
    let mut bounds = vec![0usize];
    while decoder.can_decode() {
        let start = decoder.ip() as usize;
        if decoder.decode().is_invalid() {
            return Err(start);
        }
        bounds.push(decoder.ip() as usize);
    }
    Ok(bounds)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The window `displaced` finds in `code`, with `code`'s own extent as
    /// the scan bound.
    fn window(code: &[u8]) -> Option<(Vec<u8>, Vec<usize>)> {
        let target = code.as_ptr() as usize;
        // SAFETY: `displaced` reads only `[target, target + len)`, this
        // slice's allocation.
        unsafe { displaced(target, target + code.len()) }
    }

    fn only(code: &[u8]) -> (Vec<u8>, Vec<usize>) {
        window(code).unwrap_or_else(|| panic!("no window in {code:02x?}"))
    }

    /// Legacy prefix, `0f` map, REX and a RIP-relative disp32: endbr64 then
    /// `mov rax,[rip+0x10]`. The window is both instructions; the
    /// displacement is at offset 7.
    #[test]
    fn legacy_prefix_rex_and_rip_relative() {
        let code = [
            0xF3, 0x0F, 0x1E, 0xFA, // endbr64
            0x48, 0x8B, 0x05, 0x10, 0, 0, 0, // mov rax,[rip+0x10]
        ];
        let (bytes, relative) = only(&code);
        assert_eq!(bytes, code);
        assert_eq!(relative, [7]);
    }

    /// The `0f 38` and `0f 3a` maps: pshufb (5 bytes) and palignr
    /// (6 bytes), with their legacy `66` prefix.
    #[test]
    fn two_byte_maps_are_sized() {
        assert_eq!(only(&[0x66, 0x0F, 0x38, 0x00, 0xC1]).0.len(), 5);
        assert_eq!(only(&[0x66, 0x0F, 0x3A, 0x0F, 0xC1, 0x08]).0.len(), 6);
    }

    /// ModRM, SIB, displacement and immediate sizes: a mis-sized one moves
    /// the window's end.
    #[test]
    fn modrm_sib_disp_and_immediates_are_sized() {
        // mov rax,[rsp+0x10]
        assert_eq!(only(&[0x48, 0x8B, 0x84, 0x24, 0x10, 0, 0, 0]).0.len(), 8);
        // mov qword [rax+0x10],imm32
        let c7 = [0x48, 0xC7, 0x80, 0x10, 0, 0, 0, 1, 2, 3, 4];
        assert_eq!(only(&c7).0.len(), 11);
        // mov rax,imm64
        let mut imm64 = vec![0x48, 0xB8];
        imm64.extend(1..=8);
        assert_eq!(only(&imm64).0.len(), 10);
        // cmp cl,1 ; xor eax,eax
        assert_eq!(only(&[0x80, 0xF9, 0x01, 0x31, 0xC0]).0.len(), 5);
    }

    #[test]
    fn short_prologues_are_whole_instructions() {
        // push rbp ; xor eax,eax ; test ecx,ecx
        let five = [0x55, 0x31, 0xC0, 0x85, 0xC9];
        assert_eq!(only(&five), (five.to_vec(), vec![]));
        // push r15 ; push r14 ; push r13
        assert_eq!(
            only(&[0x41, 0x57, 0x41, 0x56, 0x41, 0x55]).0,
            [0x41, 0x57, 0x41, 0x56, 0x41, 0x55]
        );
    }

    /// `call rel32` is the one branch the window relocates: its field is at
    /// offset 1 (Victory `TestCallRelocation`).
    #[test]
    fn call_rel32_is_relocated() {
        let (bytes, relative) = only(&[0xE8, 0x01, 0x02, 0x03, 0x04]);
        assert_eq!(bytes, [0xE8, 0x01, 0x02, 0x03, 0x04]);
        assert_eq!(relative, [1]);
    }

    /// Every other relative branch is refused in the window: `jcc`, `jmp`
    /// and the `loop` family, rel8 and rel32.
    #[test]
    fn relative_branches_in_the_window_are_refused() {
        for code in [
            &[0x74, 0x05, 0x90, 0x90, 0x90][..], // je rel8
            &[0x0F, 0x84, 0x01, 0x02, 0x03, 0x04], // je rel32
            &[0xEB, 0x02, 0x90, 0x90, 0x90],       // jmp rel8
            &[0xE9, 0x01, 0x02, 0x03, 0x04],       // jmp rel32
            &[0xE2, 0xF0, 0x90, 0x90, 0x90],       // loop rel8
            &[0xE0, 0xF0, 0x90, 0x90, 0x90],       // loopne rel8
        ] {
            assert!(
                window(code).is_none(),
                "a relative branch was accepted: {code:02x?}"
            );
        }
    }

    /// A branch after the window that jumps back into it is refused; one
    /// that jumps past it is not.
    #[test]
    fn branches_into_the_window_are_refused() {
        // Five proxied bytes, then jmp -5 into byte 2.
        assert!(window(&[0x55, 0x31, 0xC0, 0x85, 0xC9, 0xEB, 0xFB]).is_none());
        // Five proxied bytes, then jmp +2 past the window.
        let (bytes, _) = only(&[0x55, 0x31, 0xC0, 0x85, 0xC9, 0xEB, 0x02, 0x90, 0x90]);
        assert_eq!(bytes.len(), 5);
    }

    /// A cut instruction and a window that does not fit the code are
    /// refused.
    #[test]
    fn truncated_windows_are_refused() {
        assert!(window(&[]).is_none());
        assert!(window(&[0x48, 0x8B]).is_none(), "a cut ModRM");
        assert!(window(&[0x66; 16]).is_none(), "sixteen prefixes");
    }

    /// A terminator stops the prologue: ret, hlt, int3 and ud2.
    #[test]
    fn terminators_in_the_window_are_refused() {
        for code in [&[0xC3][..], &[0xF4], &[0xCC], &[0x0F, 0x0B]] {
            assert!(
                window(code).is_none(),
                "a terminator was accepted: {code:02x?}"
            );
        }
    }

    #[test]
    fn boundaries_are_whole_instructions_or_a_cut_offset() {
        assert_eq!(boundaries(&[0x55, 0x31, 0xC0]), Ok(vec![0, 1, 3]));
        assert_eq!(boundaries(&[0x90]), Ok(vec![0, 1]));
        assert_eq!(boundaries(&[]), Ok(vec![0]));
        assert_eq!(boundaries(&[0x48, 0x8B]), Err(0));
        assert_eq!(boundaries(&[0x90, 0x48, 0x8B]), Err(1));
    }

    /// The CFG admission test: a direct `call`/`jmp` is not an indirect
    /// branch, `call`/`jmp` through a register or memory is, and bytes that
    /// do not decode are not proven either.
    #[test]
    fn indirect_branches_are_named() {
        // mov eax,7; ret
        assert_eq!(indirect(&[0xB8, 0x07, 0, 0, 0, 0xC3]), None);
        // call rel32
        assert_eq!(indirect(&[0xE8, 0x01, 0x02, 0x03, 0x04]), None);
        // jmp rel32
        assert_eq!(indirect(&[0xE9, 0x01, 0x02, 0x03, 0x04]), None);
        // jmp [rip+0]; <address> (the form this loader no longer writes)
        assert_eq!(
            indirect(&[0xFF, 0x25, 0, 0, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8]),
            Some(0)
        );
        // call rax
        assert_eq!(indirect(&[0x90, 0xFF, 0xD0]), Some(1));
        // jmp rax
        assert_eq!(indirect(&[0x48, 0xB8, 0, 0, 0, 0, 0, 0, 0, 0, 0xFF, 0xE0]), Some(10));
        // A byte that does not decode: unproven, so not admitted.
        assert_eq!(indirect(&[0xB8, 0x07, 0, 0, 0, 0xC3, 0x0F]), Some(6));
    }
}
