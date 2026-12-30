//! The converted-asset cache unit: the coarsest stream's mips of one slice
//! together, each finer mip of one slice alone, or a volume's whole chain,
//! keyed by its own facts, never by the upgrade that read it.
//!
//! The coarsest stream is the engine's smallest read (state 0 -> 1): its
//! mips always come together, so they are one unit and one DirectStorage
//! request instead of one of a few hundred bytes per mip.
//!
//! A unit's key is `xxh3_128` over the converter version, the slot's 14-byte
//! descriptor, the plan facts, the unit's subresources `(first, count)`, the
//! image's top mip, the archive identity, the logical store offset and size of
//! the unit's console bytes, and the codecs of the requests that hold them.
//! The logical offset is the engine's own, so an ordinary texture's mip has
//! one key whatever residency the upgrade starts from; a cube stream (a
//! standalone image of the chain from its top mip) keys its own copy.
//!
//! Play ([`crate::dstorage::textures::load`]) and the prewarm's store walk
//! ([`super::walk`]) both build units and keys here, from their own
//! submits and requests: the same function, never a second derivation.

use enginehook_cache::Key;
use enginehook_contract::refusal::Refusal;
use enginehook_contract::texture::{Dimension, Layout};

use super::convert_list::Facts;
use crate::dstorage::textures::stream::{LayoutRecord, PARTIAL_MIP, STATE, StreamTexture, chain_layout};

/// How the mips are grouped into units. The conversion stamp names it, so a
/// new grouping walks the stores again; the keys do not, so every unit both
/// groupings share stays stored and only the new ones are converted.
pub const GROUPING: &str = "coarsest-stream";

/// One unit of an upgrade: whole-chain subresources `first..first + count`
/// and the console bytes `lo..hi` of the staged image that hold them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    pub first: u32,
    pub count: u32,
    pub lo: u64,
    pub hi: u64,
}

/// The finest mip of the coarsest stream of `record`: stream `s` ends at mip
/// `s` (`stream`, module note), so the last one holds mips `streams - 1` on.
pub fn coarsest_mip(record: &LayoutRecord) -> Result<u32, Refusal> {
    record.streams().checked_sub(1).ok_or(STATE)
}

/// The units of an upgrade of mips `first_mip..=last_mip` from an image of
/// the chain from `top` (pure): per slice, each mip finer than the group
/// alone and the group's mips together; a volume's chain is one unit. The
/// group starts at `coarsest` ([`coarsest_mip`]), or at the tail when that
/// is finer (tail mips share one block). A group covered only in part is
/// [`PARTIAL_MIP`].
pub fn spans(texture: &StreamTexture, top: u32, first_mip: u32, last_mip: u32, coarsest: u32) -> Result<Vec<Span>, Refusal> {
    let mips = texture.desc.mips;
    if first_mip < top || last_mip < first_mip || last_mip >= mips {
        return Err(PARTIAL_MIP);
    }
    let layout = chain_layout(texture, top)?;
    let span = |first: u32, count: u32| {
        let (lo, hi) = unit_bytes(&layout, mips, top, first, count);
        Span { first, count, lo, hi }
    };
    if texture.desc.dimension == Dimension::Tex3d {
        return Ok(vec![span(first_mip, last_mip - first_mip + 1)]);
    }
    let tail = top + layout.first_tail_mip.min(layout.desc.mips);
    let group = coarsest.min(tail);
    if last_mip >= group && (first_mip > group || last_mip != mips - 1) {
        return Err(PARTIAL_MIP);
    }
    let mut out = Vec::new();
    for slice in 0..layout.host_slices() {
        let base = slice * mips;
        out.extend((first_mip..=last_mip).take_while(|&m| m < group).map(|m| span(base + m, 1)));
        if last_mip >= group {
            out.push(span(base + group, mips - group));
        }
    }
    Ok(out)
}

/// The bytes of a unit in the staged image of the chain from `top`, laid out
/// as `layout` (pure): `first..first + count` are subresources of the whole
/// chain of `mips` mips, inside one slice. The small mips come first and
/// chain mip `c` ends where mip `c - 1` starts (`stream::mips_of`); the tail
/// is the slice's first block; a volume's mips lie in every slab.
pub fn unit_bytes(layout: &Layout, mips: u32, top: u32, first: u32, count: u32) -> (u64, u64) {
    if layout.desc.dimension == Dimension::Tex3d {
        return (0, layout.size);
    }
    let (slice, c) = (first / mips, first % mips - top);
    let base = u64::from(slice) * layout.slice_size;
    let tail = layout.first_tail_mip.min(layout.desc.mips);
    let lo = if c + count > tail { 0 } else { layout.mips[(c + count - 1) as usize].offset };
    let hi = match c {
        c if c >= tail => layout.alignment,
        0 => layout.slice_size,
        c => layout.mips[c as usize - 1].offset,
    };
    (base + lo, base + hi)
}

/// One engine submit: logical store offset, staging offset and size.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SubmitAt {
    pub logical: u64,
    pub dest: u64,
    pub size: u64,
}

/// One request as the key reads it: staging offset, size and codec code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RequestAt {
    pub staging: u64,
    pub size: u32,
    pub codec: u8,
}

/// A unit's own facts (everything its key hashes but the descriptor and
/// the plan facts).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UnitId {
    pub first: u32,
    pub count: u32,
    pub top: u32,
    pub archive: u64,
    pub logical: u64,
    pub size: u64,
    /// `1 << code` of each request holding the unit's bytes.
    pub codecs: u64,
}

/// The facts of `span` (pure), or `None` when its bytes do not lie in one
/// submit (the unit has no single logical range: served, never cached).
pub fn unit_id(span: &Span, top: u32, archive: u64, submits: &[SubmitAt], requests: &[RequestAt]) -> Option<UnitId> {
    let s = submits.iter().find(|s| s.dest <= span.lo && span.hi <= s.dest + s.size)?;
    let codecs = requests
        .iter()
        .filter(|r| r.staging < span.hi && span.lo < r.staging + u64::from(r.size))
        .fold(0u64, |mask, r| mask | (1u64 << (r.codec & 0x3F)));
    Some(UnitId { first: span.first, count: span.count, top, archive, logical: s.logical + (span.lo - s.dest), size: span.hi - span.lo, codecs })
}

/// The cache key of a unit (pure).
pub fn unit_key(desc: &[u8; 14], facts: &Facts, id: &UnitId) -> Key {
    let mut bytes = Vec::with_capacity(128);
    bytes.extend_from_slice(super::stored::CONVERTER_VERSION.as_bytes());
    bytes.extend_from_slice(desc);
    super::convert_list::encode_facts(&mut bytes, facts);
    for v in [id.first, id.count, id.top] {
        bytes.extend_from_slice(&v.to_le_bytes());
    }
    for v in [id.archive, id.logical, id.size, id.codecs] {
        bytes.extend_from_slice(&v.to_le_bytes());
    }
    Key::from_content(xxhash_rust::xxh3::xxh3_128(&bytes).to_le_bytes())
}

#[cfg(test)]
#[path = "tests_units.rs"]
mod tests;
