//! BCPack requests: the engine states the codec in the request options (`BcpackMode` = BC format 1..7,
//! alone or after zlib). The read's bytes are unpacked **once**, on a decode pool thread
//! ([`super::decode_pool`]) once the read landed, into the destination the request names as plain BCn
//! blocks: exactly the bytes the console's DirectStorage leaves there. Nothing runs per frame.
//!
//! The decoder is `enginehook_formats::bcpack`, the workspace's pure format codec
//! (bytes in, BCn out; no engine, host or memory model), tested in
//! its own crate. Its constant tables are parsed once per process.

use std::sync::OnceLock;

use enginehook_contract::refusal::Refusal;
use enginehook_telemetry::count;
use enginehook_formats::bcpack::{Tables, decode};
use zlib_rs::{Inflate, InflateFlush, Status as ZStatus};

/// The format's constant tables did not parse.
pub const TABLES: Refusal = Refusal::new("dstorage-bcpack-tables");
/// The stream does not unpack into exactly the destination's blocks
/// (truncated, trailing data, or an invalid stream).
pub const DECODE_FAILED: Refusal = Refusal::new("dstorage-bcpack-decode-failed");
/// The zlib stage before BCPack did not end its stream.
pub const INFLATE_FAILED: Refusal = Refusal::new("dstorage-bcpack-inflate-failed");

fn tables() -> Result<&'static Tables, Refusal> {
    static TABLES_ONCE: OnceLock<Option<Tables>> = OnceLock::new();
    TABLES_ONCE.get_or_init(|| Tables::builtin().ok()).as_ref().ok_or(TABLES)
}

/// Unpacks the BCPack stream `source` of BC format `bc` into `destination`
/// (its size is the request's destination size: every block written, else
/// [`DECODE_FAILED`]).
pub fn unpack(bc: u8, source: &[u8], destination: &mut [u8]) -> Result<(), Refusal> {
    decode(bc, source, destination, tables()?).map_err(|_| DECODE_FAILED)?;
    count!(super::BCPACK_UNPACKED);
    count!(super::BCPACK_BYTES, destination.len());
    Ok(())
}

/// Inflates the RFC 1950 stream `source` to its end into `scratch` (grown,
/// reused per thread) and returns the inflated bytes. The request states no
/// intermediate size (the builder leaves `+0x34` zero); the zlib stream's own
/// end bounds it.
pub fn inflate_to_end<'s>(inflater: &mut Inflate, source: &[u8], scratch: &'s mut Vec<u8>, hint: usize) -> Result<&'s [u8], Refusal> {
    inflater.reset(true);
    if scratch.len() < hint {
        enginehook_telemetry::zeroed!(INFLATE_SCRATCH, hint - scratch.len(), scratch.resize(hint, 0));
    }
    loop {
        let consumed = inflater.total_in() as usize;
        let produced = inflater.total_out() as usize;
        let status = inflater
            .decompress(&source[consumed..], &mut scratch[produced..], InflateFlush::NoFlush)
            .map_err(|_| INFLATE_FAILED)?;
        let produced = inflater.total_out() as usize;
        match status {
            ZStatus::StreamEnd => return Ok(&scratch[..produced]),
            _ if produced == scratch.len() => {
                let grown = scratch.len().max(4096) * 2;
                enginehook_telemetry::zeroed!(INFLATE_SCRATCH, grown - scratch.len(), scratch.resize(grown, 0));
            }
            // Input exhausted (or no progress) before the stream ended.
            _ => return Err(INFLATE_FAILED),
        }
    }
}
