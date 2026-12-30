//! The title's ray-tracing geometry record: one per geometry of each instance,
//! indexed by the instance's contribution to the hit group index (its first
//! record) + geometry index. The ray-tracing programs read a hit's triangle
//! through it; here is what the host writes or checks of it.

/// Bytes of one record.
pub const STRIDE: u32 = 116;
/// Type flags ([`flag`]).
pub const FLAGS: u32 = 4;
/// Strands: the first vertex, written by the host at the record writer.
pub const POSITION_START: u32 = 28;

/// The arms of the writer that need the host, by the flag word.
pub mod flag {
    /// Generated strands: the writer's first test.
    pub const STRANDS: u32 = 8;
    pub const PRIMITIVE_WORDS: [u32; 3] = [0x10, 0x20, 0x100];
}

/// Bytes of a quantized position. No other position format has this stride: the
/// build refuses any that would (`enginehook-adapter` `xdxr/decode.rs`).
pub const QUANTIZED_STRIDE: u32 = 8;
