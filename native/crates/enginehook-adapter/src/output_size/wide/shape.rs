//! The screen's shape: the three rows that let a picture wider than 16:9 be
//! the title's own picture, decoded.
//!
//! The title's display apply stores the output's width over its height (the
//! device's aspect) at every apply, and its game viewports build their
//! projection from that number: a wider output already shows more at the
//! sides with the same height of view. Its camera and gameplay code asks
//! another number, set once at start to 16/9 or 4/3, when it needs the
//! picture's shape (camera frustum, on-screen tests, the black bars). The
//! load of that number is pointed at the device's aspect, so both agree at
//! every shape; at 16:9 the two hold the same bits.
//!
//! With a shape other than 16:9 the title's animated cameras multiply their
//! angle by 16/9 over the nearest shape the title knows, which at 21:9 cuts a
//! quarter of the height of every cutscene. That step's branch is always
//! taken, as it is at 16:9: the angle stays the animation's.
//!
//! No code of ours runs after install: the rows change operands of the
//! title's own instructions.

use enginehook_seam::call_target;

/// `vmovss xmm0, [rip+d32]; ret`.
pub const GETTER_LEN: usize = 9;
const MOVSS_XMM0_RIP: [u8; 4] = [0xC5, 0xFA, 0x10, 0x05];
const RET: u8 = 0xC3;

/// `call rel32` (5), `vmovaps xmm6, xmm0` (4), `call rel32` (5), `vdivss
/// xmm0, xmm6, xmm0` (4), `vmovss [rip+d32], xmm0` (8).
const STORE_LEN: usize = 26;
const MOVAPS_XMM6_XMM0: [u8; 4] = [0xC5, 0xF8, 0x28, 0xF0];
const DIVSS_XMM0_XMM6_XMM0: [u8; 4] = [0xC5, 0xCA, 0x5E, 0xC0];
const MOVSS_RIP_XMM0: [u8; 4] = [0xC5, 0xFA, 0x11, 0x05];

/// `call rel32` (5), `vmovaps xmm6, xmm0` (4), `call rel32` (5), `test al,
/// al` (2), `jne +15h` (2), `vmovaps xmm0, xmm6` (4), `call rel32` (5),
/// `vmulss xmm1, xmm7, [rip+d32]` (8), `vdivss xmm7, xmm1, xmm0` (4).
pub const ANIMATED_LEN: usize = 39;
const TEST_AL: [u8; 2] = [0x84, 0xC0];
/// The branch over the 21 bytes that change the angle.
const BRANCH_AT: usize = 16;
const JNE_OVER: [u8; 2] = [0x75, 0x15];
const JMP: u8 = 0xEB;
const MOVAPS_XMM0_XMM6: [u8; 4] = [0xC5, 0xF8, 0x28, 0xC6];
const MULSS_XMM1_XMM7_RIP: [u8; 4] = [0xC5, 0xC2, 0x59, 0x0D];
const DIVSS_XMM7_XMM1_XMM0: [u8; 4] = [0xC5, 0xF2, 0x5E, 0xF8];

fn rip(rva: usize, end: usize, disp: &[u8]) -> Option<usize> {
    let disp = i32::from_le_bytes(disp.try_into().ok()?);
    usize::try_from(i64::try_from(rva + end).ok()? + i64::from(disp)).ok()
}

/// The address the apply stores the device's aspect at, if `bytes` at `rva`
/// are the width call, the height call, their division and the store.
pub fn device_aspect(rva: usize, bytes: &[u8], width_rva: usize, height_rva: usize) -> Option<usize> {
    let whole = bytes.len() == STORE_LEN
        && call_target(rva, &bytes[..5]) == Some(width_rva)
        && bytes[5..9] == MOVAPS_XMM6_XMM0
        && call_target(rva + 9, &bytes[9..14]) == Some(height_rva)
        && bytes[14..18] == DIVSS_XMM0_XMM6_XMM0
        && bytes[18..22] == MOVSS_RIP_XMM0
        && width_rva != height_rva;
    if whole { rip(rva, STORE_LEN, &bytes[22..]) } else { None }
}

/// The camera code's aspect function, proved to be one load and a return.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Getter;

/// [`Getter`] if `bytes` at `rva` load `cached_rva` and return.
pub fn getter(rva: usize, bytes: &[u8], cached_rva: usize) -> Option<Getter> {
    let whole = bytes.len() == GETTER_LEN
        && bytes[..4] == MOVSS_XMM0_RIP
        && bytes[8] == RET
        && rip(rva, GETTER_LEN - 1, &bytes[4..8]) == Some(cached_rva);
    whole.then_some(Getter)
}

impl Getter {
    /// The function at `rva` loading `aspect_rva` instead.
    pub fn reading(self, rva: usize, aspect_rva: usize) -> Option<[u8; GETTER_LEN]> {
        let disp = i64::try_from(aspect_rva).ok()? - i64::try_from(rva + GETTER_LEN - 1).ok()?;
        let mut new = [RET; GETTER_LEN];
        new[..4].copy_from_slice(&MOVSS_XMM0_RIP);
        new[4..8].copy_from_slice(&i32::try_from(disp).ok()?.to_le_bytes());
        Some(new)
    }
}

/// The animated camera's aspect step with its branch always taken, if
/// `bytes` at `rva` are that step and its three calls reach `calls` (the
/// aspect, "is it 16:9", the nearest known shape).
pub fn animated(rva: usize, bytes: &[u8], calls: [usize; 3]) -> Option<[u8; ANIMATED_LEN]> {
    let old: [u8; ANIMATED_LEN] = bytes.try_into().ok()?;
    let whole = call_target(rva, &old[..5]) == Some(calls[0])
        && old[5..9] == MOVAPS_XMM6_XMM0
        && call_target(rva + 9, &old[9..14]) == Some(calls[1])
        && old[14..16] == TEST_AL
        && old[BRANCH_AT..BRANCH_AT + 2] == JNE_OVER
        && old[18..22] == MOVAPS_XMM0_XMM6
        && call_target(rva + 22, &old[22..27]) == Some(calls[2])
        && old[27..31] == MULSS_XMM1_XMM7_RIP
        && old[35..] == DIVSS_XMM7_XMM1_XMM0;
    // The branch lands on the first byte after the span.
    if !whole || BRANCH_AT + 2 + usize::from(JNE_OVER[1]) != ANIMATED_LEN {
        return None;
    }
    let mut new = old;
    new[BRANCH_AT] = JMP;
    Some(new)
}
