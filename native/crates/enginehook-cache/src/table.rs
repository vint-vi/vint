//! The asset store's manifest: one file holding every entry as a fixed-size
//! record, sorted by a 64-bit mix of the key, read once at startup in chunks.
//! A store that is written or listed holds the record without what the key
//! already says ([`HELD`]): the mix is computed again where a lookup needs
//! it, the padding is dropped. Play holds less ([`Play`]).
//!
//! Layout (little endian): a 64-byte header (`EHASSETM`, version, flags
//! [bit 0: final, bit 1: dead bytes known, bit 2: no pass can reclaim them,
//! bit 3: its writer keeps stamps true ([`mark_stamped`]); an older program
//! reads neither of the last two and writes them clear], entry count, data-file length,
//! checksum of the records, dead bytes, data-file generation, checksum of
//! the header), then `count` records of 56 bytes: mix, key words `a`/`b`,
//! offset, payload checksum, stored length, raw length, kind, padding.
//!
//! Dead bytes: bytes of the data file no record names (payloads a later
//! entry superseded), counted when the manifest is written so the
//! compaction's decision ([`crate::store::compact`]) reads the header only.
//! A manifest written before the count existed has bit 1 clear and zeroes
//! there; its count is computed from the records once. The generation names
//! the data file (`0`: `store.data`, `n`: `store-<n>.data`); a manifest
//! written before generations existed has zero there.
//!
//! The data file is valid only up to the length the manifest names. Lookup is
//! an interpolation search over the mix (uniform by construction), bisecting
//! every fourth step so no input can make it slow.

use std::collections::HashSet;
use std::io::Read;

use enginehook_contract::refusal::Refusal;
use xxhash_rust::xxh3::Xxh3;

use crate::checksum::checksum;
use crate::index::Entry;
use crate::key::Key;
use crate::refusals::{CACHE_IO, CACHE_STORE_CORRUPT};

pub const MAGIC: [u8; 8] = *b"EHASSETM";
pub const VERSION: u32 = 1;
pub const HEADER_LEN: usize = 64;
pub const REC: usize = 56;
/// The mix, first in a record of the file, and the padding, last in it.
const MIX_LEN: usize = 8;
const PAD_LEN: usize = 7;
/// Bytes of one record in RAM: the file's without mix and padding.
pub const HELD: usize = REC - MIX_LEN - PAD_LEN;
/// Records read from the file at a time.
const READ_RECORDS: usize = 16 << 10;
const FLAG_FINAL: u32 = 1;
const FLAG_DEAD_KNOWN: u32 = 2;
const FLAG_PACKED: u32 = 4;
const FLAG_STAMPED: u32 = 8;

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}
fn u64_at(b: &[u8], at: usize) -> u64 {
    u64::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3], b[at + 4], b[at + 5], b[at + 6], b[at + 7]])
}

/// The key of a held record.
#[inline]
fn key_of(r: &[u8]) -> Key {
    Key::from_words(u64_at(r, 0), u64_at(r, 8))
}
/// The stored length of a held record.
#[inline]
fn stored_len(r: &[u8]) -> u32 {
    u32_at(r, 32)
}

/// The sort key of a key: a hash of its two words.
pub(crate) fn mix(key: Key) -> u64 {
    let (a, b) = key.words();
    let mut bytes = [0u8; 16];
    bytes[..8].copy_from_slice(&a.to_le_bytes());
    bytes[8..].copy_from_slice(&b.to_le_bytes());
    xxhash_rust::xxh3::xxh3_64(&bytes)
}

/// Reads a manifest of `len` bytes: checks the header, the length, the
/// records' checksum and that every record is filed under its own key's mix.
/// `each` gets every record as it comes, its mix and its [`HELD`] bytes; what
/// it gathers counts only when this returns the header.
fn scan(mut from: impl Read, len: u64, mut each: impl FnMut(u64, &[u8])) -> Result<[u8; HEADER_LEN], Refusal> {
    if len < HEADER_LEN as u64 {
        return Err(CACHE_STORE_CORRUPT);
    }
    let mut head = [0u8; HEADER_LEN];
    from.read_exact(&mut head).map_err(|_| CACHE_IO)?;
    if head[..8] != MAGIC || u32_at(&head, 8) != VERSION || checksum(&head[..56]) != u64_at(&head, 56) {
        return Err(CACHE_STORE_CORRUPT);
    }
    let count = u64_at(&head, 16);
    if count.checked_mul(REC as u64) != Some(len - HEADER_LEN as u64) {
        return Err(CACHE_STORE_CORRUPT);
    }
    let count = usize::try_from(count).map_err(|_| CACHE_STORE_CORRUPT)?;
    let mut chunk = vec![0u8; count.min(READ_RECORDS) * REC];
    let mut sum = Xxh3::new();
    let mut filed = true;
    let mut left = count;
    while left > 0 {
        let now = left.min(READ_RECORDS);
        let part = &mut chunk[..now * REC];
        from.read_exact(part).map_err(|_| CACHE_IO)?;
        sum.update(part);
        for r in part.chunks_exact(REC) {
            let kept = &r[MIX_LEN..REC - PAD_LEN];
            filed &= u64_at(r, 0) == mix(key_of(kept));
            each(u64_at(r, 0), kept);
        }
        left -= now;
    }
    if sum.digest() != u64_at(&head, 32) || !filed {
        return Err(CACHE_STORE_CORRUPT);
    }
    Ok(head)
}

/// A loaded manifest: its header and its records as they stay in RAM.
pub struct Table {
    /// The file's header; none for an empty table.
    head: Option<[u8; HEADER_LEN]>,
    /// [`HELD`] bytes per record, in the file's order.
    held: Vec<u8>,
    count: usize,
}

impl Table {
    pub fn empty() -> Self {
        Self { head: None, held: Vec::new(), count: 0 }
    }

    /// [`Table::read`] of a manifest image already in memory.
    pub fn parse(image: &[u8]) -> Result<Self, Refusal> {
        Self::read(image, image.len() as u64)
    }

    /// Reads a manifest of `len` bytes with every check of [`scan`].
    pub fn read(from: impl Read, len: u64) -> Result<Self, Refusal> {
        // A length the header does not name is refused before it is trusted.
        let room = (len.saturating_sub(HEADER_LEN as u64) / REC as u64) as usize;
        let mut held = Vec::with_capacity(room * HELD);
        let head = scan(from, len, |_, kept| held.extend_from_slice(kept))?;
        Ok(Self { head: Some(head), count: held.len() / HELD, held })
    }

    pub fn len(&self) -> usize {
        self.count
    }

    /// Length of the data file this manifest describes.
    pub fn data_len(&self) -> u64 {
        self.head.as_ref().map_or(0, |h| u64_at(h, 24))
    }

    /// What the header says; `None` for an empty table.
    pub fn header(&self) -> Option<Header> {
        self.head.as_ref().and_then(|h| Header::parse(h))
    }

    pub fn is_final(&self) -> bool {
        self.head.as_ref().is_some_and(|h| u32_at(h, 12) & FLAG_FINAL != 0)
    }

    /// Whether a stamp beside this manifest speaks of its entries
    /// ([`mark_stamped`]); not for an empty table.
    pub fn is_stamped(&self) -> bool {
        self.header().is_some_and(|h| h.stamped)
    }

    /// The data-file generation this manifest names (0 for an empty one).
    pub fn generation(&self) -> u64 {
        self.head.as_ref().map_or(0, |h| u64_at(h, 48))
    }

    /// Dead bytes as the header records them; `None` for a manifest written
    /// before the count existed.
    pub fn dead_recorded(&self) -> Option<u64> {
        let Some(h) = &self.head else { return Some(0) };
        (u32_at(h, 12) & FLAG_DEAD_KNOWN != 0).then(|| u64_at(h, 40))
    }

    /// Sum of the stored lengths of every record (the live bytes).
    pub fn live_bytes(&self) -> u64 {
        (0..self.count).map(|i| u64::from(stored_len(self.rec(i)))).sum()
    }

    /// Dead bytes: recorded, else computed from the records.
    pub fn dead_bytes(&self) -> u64 {
        self.dead_recorded().unwrap_or_else(|| self.data_len().saturating_sub(self.live_bytes()))
    }

    #[inline]
    fn rec(&self, i: usize) -> &[u8] {
        &self.held[i * HELD..(i + 1) * HELD]
    }

    #[inline]
    fn mix_at(&self, i: usize) -> u64 {
        mix(key_of(self.rec(i)))
    }

    fn decode(r: &[u8]) -> (Key, Entry) {
        let key = key_of(r);
        let entry = Entry {
            pack: 0,
            offset: u64_at(r, 16),
            checksum: u64_at(r, 24),
            stored_len: stored_len(r),
            raw_len: u32_at(r, 36),
            kind: r[40],
        };
        (key, entry)
    }

    /// First record whose mix is not below `target`.
    fn lower_bound(&self, target: u64) -> usize {
        let (mut lo, mut hi) = (0usize, self.count);
        let mut step = 0u32;
        while hi - lo > 16 {
            let (a, b) = (self.mix_at(lo), self.mix_at(hi - 1));
            if target <= a {
                return lo;
            }
            if target > b {
                return hi;
            }
            let span = hi - 1 - lo;
            let mut at = if step % 4 == 3 {
                lo + span / 2
            } else {
                lo + ((u128::from(target - a) * span as u128) / u128::from(b - a)) as usize
            };
            at = at.clamp(lo, hi - 1);
            if self.mix_at(at) < target {
                lo = at + 1;
            } else {
                hi = at;
            }
            step += 1;
        }
        while lo < hi && self.mix_at(lo) < target {
            lo += 1;
        }
        lo
    }

    pub fn get(&self, key: Key) -> Option<Entry> {
        if self.count == 0 {
            return None;
        }
        let target = mix(key);
        let mut i = self.lower_bound(target);
        while i < self.count {
            let r = self.rec(i);
            let at = key_of(r);
            if at == key {
                return Some(Self::decode(r).1);
            }
            if mix(at) != target {
                return None;
            }
            i += 1;
        }
        None
    }

    pub fn iter(&self) -> impl Iterator<Item = (Key, Entry)> + '_ {
        (0..self.count).map(|i| Self::decode(self.rec(i)))
    }

    /// The manifest image of `base` plus `fresh`, for a data file of
    /// `data_len` bytes of `generation`; a key in both keeps its `fresh`
    /// entry (superseded). `fresh` is sorted here. The header records the
    /// dead bytes: `data_len` less the bytes the records name.
    pub fn encode(base: &Table, fresh: &mut Vec<(Key, Entry)>, data_len: u64, final_: bool, generation: u64) -> Vec<u8> {
        Self::encode_without(base, &HashSet::new(), fresh, data_len, final_, generation)
    }

    /// [`Table::encode`] without the entries of `base` whose keys are `gone`:
    /// their bytes count as dead.
    pub fn encode_without(base: &Table, gone: &HashSet<Key>, fresh: &mut Vec<(Key, Entry)>, data_len: u64, final_: bool, generation: u64) -> Vec<u8> {
        let mut add: Vec<(u64, Key, Entry)> = fresh.drain(..).map(|(k, e)| (mix(k), k, e)).collect();
        add.sort_unstable_by_key(|(m, k, _)| (*m, k.words()));
        let mut out = Vec::with_capacity(HEADER_LEN + (base.count + add.len()) * REC);
        out.resize(HEADER_LEN, 0);
        let (mut i, mut j, mut live) = (0, 0, 0u64);
        while i < base.count || j < add.len() {
            if i < base.count && !gone.is_empty() && gone.contains(&key_of(base.rec(i))) {
                i += 1;
                continue;
            }
            let take_base = match (i < base.count, j < add.len()) {
                (true, true) => {
                    let r = base.rec(i);
                    let at_base = (base.mix_at(i), key_of(r).words());
                    let at_add = (add[j].0, add[j].1.words());
                    if at_base == at_add {
                        // A superseded key: the fresh entry is the one kept.
                        i += 1;
                        continue;
                    }
                    at_base < at_add
                }
                (b, _) => b,
            };
            if take_base {
                let r = base.rec(i);
                live += u64::from(stored_len(r));
                out.extend_from_slice(&base.mix_at(i).to_le_bytes());
                out.extend_from_slice(r);
                out.extend_from_slice(&[0; PAD_LEN]);
                i += 1;
            } else {
                let (m, k, e) = &add[j];
                let (a, b) = k.words();
                live += u64::from(e.stored_len);
                out.extend_from_slice(&m.to_le_bytes());
                out.extend_from_slice(&a.to_le_bytes());
                out.extend_from_slice(&b.to_le_bytes());
                out.extend_from_slice(&e.offset.to_le_bytes());
                out.extend_from_slice(&e.checksum.to_le_bytes());
                out.extend_from_slice(&e.stored_len.to_le_bytes());
                out.extend_from_slice(&e.raw_len.to_le_bytes());
                out.push(e.kind);
                out.extend_from_slice(&[0; PAD_LEN]);
                j += 1;
            }
        }
        let count = ((out.len() - HEADER_LEN) / REC) as u64;
        let body = checksum(&out[HEADER_LEN..]);
        out[..8].copy_from_slice(&MAGIC);
        out[8..12].copy_from_slice(&VERSION.to_le_bytes());
        let flags = FLAG_DEAD_KNOWN | if final_ { FLAG_FINAL } else { 0 };
        out[12..16].copy_from_slice(&flags.to_le_bytes());
        out[16..24].copy_from_slice(&count.to_le_bytes());
        out[24..32].copy_from_slice(&data_len.to_le_bytes());
        out[32..40].copy_from_slice(&body.to_le_bytes());
        out[40..48].copy_from_slice(&data_len.saturating_sub(live).to_le_bytes());
        out[48..56].copy_from_slice(&generation.to_le_bytes());
        let head = checksum(&out[..56]);
        out[56..64].copy_from_slice(&head.to_le_bytes());
        out
    }
}

/// What the 64-byte header of a manifest says, without its records (O(1):
/// the compaction's decision at boot). `None` for a damaged header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Header {
    pub final_: bool,
    pub data_len: u64,
    /// `None`: written before the dead-byte count existed.
    pub dead: Option<u64>,
    /// A compaction left these dead bytes: nothing fits them.
    pub packed: bool,
    /// A stamp beside it speaks of its entries ([`mark_stamped`]).
    pub stamped: bool,
    pub generation: u64,
}

/// The offset and stored length of every record of a manifest image.
pub fn places(image: &[u8]) -> impl Iterator<Item = (u64, u32)> + '_ {
    image[HEADER_LEN..].chunks_exact(REC).map(|r| (u64_at(r, MIX_LEN + 16), stored_len(&r[MIX_LEN..])))
}

/// Marks a manifest image as compacted as far as it goes. A manifest written
/// from its records later ([`Table::encode`]) is not marked.
pub fn mark_packed(image: &mut [u8]) {
    mark(image, FLAG_PACKED);
}

/// Marks a manifest image as one of a program that takes the stamp of another
/// rule away before it writes to the store. The earlier ones (2.1 and before)
/// leave it there while they supersede entries by their own rule, and their
/// manifests lack the mark: beside those a stamp may speak of entries that are gone.
pub fn mark_stamped(image: &mut [u8]) {
    mark(image, FLAG_STAMPED);
}

fn mark(image: &mut [u8], flag: u32) {
    let flags = u32_at(image, 12) | flag;
    image[12..16].copy_from_slice(&flags.to_le_bytes());
    let head = checksum(&image[..56]);
    image[56..64].copy_from_slice(&head.to_le_bytes());
}

impl Header {
    pub fn parse(head: &[u8]) -> Option<Self> {
        if head.len() < HEADER_LEN || head[..8] != MAGIC || u32_at(head, 8) != VERSION || checksum(&head[..56]) != u64_at(head, 56) {
            return None;
        }
        let flags = u32_at(head, 12);
        Some(Self {
            final_: flags & FLAG_FINAL != 0,
            data_len: u64_at(head, 24),
            dead: (flags & FLAG_DEAD_KNOWN != 0).then(|| u64_at(head, 40)),
            packed: flags & FLAG_PACKED != 0,
            stamped: flags & FLAG_STAMPED != 0,
            generation: u64_at(head, 48),
        })
    }
}

mod play;
pub use play::Play;

#[cfg(test)]
#[path = "table/tests.rs"]
mod tests;
