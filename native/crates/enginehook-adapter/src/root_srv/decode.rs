//! The pure half: decodes one load instruction and produces the patched bytes.
//! Nothing here reads memory or patches code.

use super::{BAD_LOAD, BAD_ROW};
use enginehook_contract::refusal::Refusal;

/// A decoded `mov rdx,[rec+disp8]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Load {
    /// Instruction length: 4, or 5 with a SIB byte (record in `r12`).
    pub len: usize,
    /// Index of the disp8 byte inside the instruction.
    pub disp_at: usize,
}

/// Decodes `REX.W 8B /r` with `mod=01`, `reg=rdx`, `rm` = any base and
/// `disp8 == old_disp`. An unknown shape is a named refusal.
pub fn decode_load(bytes: &[u8], len: usize, old_disp: u8) -> Result<Load, Refusal> {
    if !(len == 4 || len == 5) || bytes.len() < len {
        return Err(BAD_ROW);
    }
    let modrm = bytes[2];
    let base_is_sib = modrm & 7 == 4;
    let expected_len = if base_is_sib { 5 } else { 4 };
    let rex_w = bytes[0] & 0xFE == 0x48; // REX.W, R=0, X=0 (B free)
    let shape = rex_w && bytes[1] == 0x8B && modrm & 0xF8 == 0x50;
    if !shape || len != expected_len || bytes[len - 1] != old_disp {
        return Err(BAD_LOAD);
    }
    if base_is_sib && bytes[3] != 0x24 {
        // SIB must be [base] with no index.
        return Err(BAD_LOAD);
    }
    Ok(Load { len, disp_at: len - 1 })
}

/// The window with the load's disp8 replaced; the rest is unchanged.
pub fn patched(window: &[u8], load: Load, new_disp: u8) -> Vec<u8> {
    let mut out = window.to_vec();
    out[load.disp_at] = new_disp;
    out
}
