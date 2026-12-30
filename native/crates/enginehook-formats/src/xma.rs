//! XMA2, the console's hardware audio codec: mono or stereo WMA Pro frames of
//! 512 samples per channel, packed into 2048-byte packets.
//!
//! A packet starts with a 32-bit header (MSB first): the number of frames
//! that begin in it (6 bits), the number of bits that finish the previous
//! frame before the first new one (15), metadata (3) and how many packets of
//! other streams follow before this stream's next packet (8). Every frame
//! starts with its length in bits (15) and ends with a "more frames" bit.
//!
//! The frame decoder follows FFmpeg's `wmaprodec.c` (LGPL-2.1-or-later, used
//! under GPL-3.0-or-later) restricted to what XMA needs: at most two
//! channels, four subframe sizes (512 down to 128), no LFE channel.

//!
//! Layout of the module:
//! - `packet`: packet headers and the bit positions of frames across packets;
//! - `bits`: the in-frame bit reader and the Huffman tables;
//! - `parse`, `subframe`: the WMA Pro frame syntax and the per-subframe synthesis;
//! - `imdct`: the inverse MDCT in `f32`, with an AVX2 build chosen at run time;
//! - `decoder`: decoder state and the public API.
//!
//! Numerics: the transform runs in `f32` (it used to run in `f64`). Every
//! kernel executes the same IEEE operations in the same order, so the AVX2 and
//! the portable build give identical bits; against the old `f64` transform the
//! 16-bit output differs by at most one step (checked in `tests`).

mod bits;
mod decoder;
mod imdct;
mod packet;
mod parse;
mod subframe;
mod tables;
#[cfg(test)]
mod tests;

pub use decoder::{Carry, Decoder};
pub use packet::{Frame, Packet, Span, packet, read_frame, read_frame_into};

use bits::log2;

pub const PACKET_BYTES: usize = 2048;
const PACKET_BITS: usize = PACKET_BYTES * 8;
const HEADER_BITS: usize = 32;
/// Samples per channel in one frame.
pub const FRAME_SAMPLES: usize = 512;
/// Samples per channel in one subframe, the unit of skips and loop ends.
pub const SUBFRAME_SAMPLES: usize = 128;
const LENGTH_BITS: u32 = 15;
/// 512 >> 2: the smallest subframe.
const MIN_SUBFRAME: usize = SUBFRAME_SAMPLES;
const BLOCK_SIZES: usize = 3;
const MAX_BANDS: usize = 29;
const MAX_SUBFRAMES: usize = 32;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Error(pub &'static str);

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "XMA: {}", self.0)
    }
}

impl std::error::Error for Error {}

