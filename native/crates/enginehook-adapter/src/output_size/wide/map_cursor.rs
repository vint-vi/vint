//! The pause-map cursor on a root wider than the authored layout.
//!
//! The pause-map cursor object keeps its position normalized at `+0xA8` and,
//! derives pixels as `norm x (W, H)` with `(W, H)` the UI root size. It
//! publishes those pixels through the float binding setter into its fields
//! `+0x140/+0x144`, which the map logic reads back as pixels (hover, blip get,
//! marker click, normalized getter, unproject, map instance).
//!
//! On a root of the authored shape the pane is the root and both readings
//! agree. On a wider root the pane starts `(W - 3840 s) / 2` to the right, so
//! the ring is drawn that much to the right of where the logic acts.
//!
//! The plan, only for a root other than the authored one: the two binding
//! writes receive `ux = px / s + (A / 2 - W / 2 / s)` (the pane's own units),
//! and every logic reader takes back the title's own pixels `norm x (W, H)`
//! from `+0xA8`. Decoded once at install; the stubs are the title's own
//! instructions with the transform beside them. With the authored root no
//! site is written.

use enginehook_contract::refusal::Refusal;

use crate::output_size::EMPTY_OUTPUT;

/// `vmovss xmm1, m32` (the binding setter's value register).
const LOAD_XMM1: [u8; 3] = [0xC5, 0xFA, 0x10];
/// `vmovsd xmm0..7, m64`.
const LOAD_PAIR: [u8; 3] = [0xC5, 0xFB, 0x10];
/// `vmulss xmm1, xmm1, [rip+d32]` and `vaddss xmm1, xmm1, [rip+d32]`.
const MUL_XMM1: [u8; 4] = [0xC5, 0xF2, 0x59, 0x0D];
const ADD_XMM1: [u8; 4] = [0xC5, 0xF2, 0x58, 0x0D];
const RET: u8 = 0xC3;
const INT3: u8 = 0xCC;

/// The cursor transform for one root: the title's pixels `norm x physical`,
/// pane units `px x inv + off`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CursorPlan {
    pub physical: [f32; 2],
    pub inv: f32,
    pub off: [f32; 2],
}

/// Decodes the plan for `root` (the legacy-UI size the settings carry) under
/// the title's `authored` layout size (checked against its reciprocals by
/// the caller). `None`: the root is the authored one, nothing to change.
pub fn plan(authored: (u32, u32), root: (u32, u32)) -> Result<Option<CursorPlan>, Refusal> {
    if root.0 == 0 || root.1 == 0 || authored.0 == 0 || authored.1 == 0 {
        return Err(EMPTY_OUTPUT);
    }
    if root == authored {
        return Ok(None);
    }
    let (aw, ah) = (authored.0 as f32, authored.1 as f32);
    let (w, h) = (root.0 as f32, root.1 as f32);
    // Vmulss by each reciprocal, then vminss.
    let scale = (w * (1.0 / aw)).min(h * (1.0 / ah));
    let inv = 1.0 / scale;
    let off = [aw * 0.5 - w * 0.5 * inv, ah * 0.5 - h * 0.5 * inv];
    Ok(Some(CursorPlan { physical: [w, h], inv, off }))
}

#[cfg(test)]
impl CursorPlan {
    /// The pane-space value the binding receives, as the write stub computes
    /// it (a multiply, then an add).
    pub fn to_ui(&self, px: [f32; 2]) -> [f32; 2] {
        [px[0] * self.inv + self.off[0], px[1] * self.inv + self.off[1]]
    }
}

/// The register a binding write loads (`vmovss xmm1, [base + d8?]`, no SIB,
/// no rip) followed by position-independent instructions; `load_len` is the
/// load's length.
pub fn write_shape(old: &[u8], load_len: usize) -> bool {
    if !(4..=5).contains(&load_len) || old.len() < load_len + 5 || old[..3] != LOAD_XMM1 {
        return false;
    }
    let modrm = old[3];
    let (mode, reg, rm) = (modrm >> 6, (modrm >> 3) & 7, modrm & 7);
    let expected_len = match mode {
        0 => 4,
        1 => 5,
        _ => 0,
    };
    let load_ok = reg == 1 && rm != 4 && rm != 5 && load_len == expected_len;
    // The rest: one `lea r64, [base + d32]` (REX.W 8D, mod 10, no SIB).
    let rest = &old[load_len..];
    let lea_ok = rest.len() == 7 && rest[0] == 0x48 && rest[1] == 0x8D && rest[2] >> 6 == 2 && rest[2] & 7 != 4;
    load_ok && lea_ok
}

/// The stub standing for a binding write: the load, `xmm1 = xmm1 x inv +
/// off`, then the rest of the displaced instructions, `ret`, data.
pub fn write_stub(old: &[u8], load_len: usize, inv: f32, off: f32) -> Vec<u8> {
    let code_len = load_len + 2 * 8 + (old.len() - load_len) + 1;
    let data = code_len;
    let mut c = Vec::with_capacity(data + 8);
    c.extend_from_slice(&old[..load_len]);
    for (op, at) in [(MUL_XMM1, data), (ADD_XMM1, data + 4)] {
        c.extend_from_slice(&op);
        let end = c.len() + 4;
        c.extend_from_slice(&((at as i32) - end as i32).to_le_bytes());
    }
    c.extend_from_slice(&old[load_len..]);
    c.push(RET);
    debug_assert_eq!(c.len(), data);
    c.extend_from_slice(&inv.to_le_bytes());
    c.extend_from_slice(&off.to_le_bytes());
    c
}

/// The `xmm` register of a pixel read `vmovsd xmmN, [base + binding]`
/// (mod 10, no SIB), if `old` is one.
pub fn read_register(old: &[u8], binding_offset: u32) -> Option<u8> {
    if old.len() != 8 || old[..3] != LOAD_PAIR {
        return None;
    }
    let modrm = old[3];
    if modrm >> 6 != 2 || modrm & 7 == 4 || old[4..8] != binding_offset.to_le_bytes() {
        return None;
    }
    Some((modrm >> 3) & 7)
}

/// The stub standing for a pixel read: `vmovsd xmmN, [base + norm]`,
/// `vmulps xmmN, xmmN, [W, H, 0, 0]`, `ret`, data. The product is the title's
/// own function pixels (lanes 2..3 stay zero, as after the original load).
pub fn read_stub(old: &[u8], register: u8, norm_offset: u32, physical: [f32; 2]) -> Vec<u8> {
    const DATA: usize = 32;
    let mut c = Vec::with_capacity(DATA + 16);
    c.extend_from_slice(&old[..4]);
    c.extend_from_slice(&norm_offset.to_le_bytes());
    // VEX.128.0F 59 /r: vvvv = ~N, R = 1, L = 0, pp = 00.
    c.extend_from_slice(&[0xC5, 0x80 | ((!register & 0xF) << 3), 0x59, (register << 3) | 5]);
    let end = c.len() + 4;
    c.extend_from_slice(&((DATA as i32) - end as i32).to_le_bytes());
    c.push(RET);
    c.resize(DATA, INT3);
    for v in [physical[0], physical[1], 0.0, 0.0] {
        c.extend_from_slice(&v.to_le_bytes());
    }
    c
}
