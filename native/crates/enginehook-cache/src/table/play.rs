//! What stays in RAM of a finished manifest while playing: where each payload
//! lies and nothing else. 19 bytes a record against the 41 of
//! [`super::Table`]: 40 bits of the key's mix in place of the key, no payload
//! checksum (it is read from the manifest file by the one call that asks for
//! it, never on the play path).
//!
//! The records keep the file's order, sorted by mix, so its highest bits are
//! the record's bucket and are not stored: a small directory holds where each
//! bucket starts, about eight records apart. A lookup reads one word of the
//! directory and one short run of records.
//!
//! Two keys of the store that agree in all the bits compared are found while
//! loading and answered by whole key. A key the store does not hold is taken
//! for another once in about 10^11 lookups; the lengths its reader checks
//! then refuse it.

use std::fs::File;
use std::io::Read;

use enginehook_contract::refusal::Refusal;

use super::{HEADER_LEN, REC, key_of, mix, scan, u32_at, u64_at};
use crate::index::Place;
use crate::key::Key;
use crate::refusals::{CACHE_IO, CACHE_STORE_CORRUPT, CACHE_STORE_SIZE};

/// Mark 5, offset 5, stored length 4, raw length 4, kind 1.
const HELD: usize = 19;
const MARK_BITS: u32 = 40;
const OFFSET_BITS: u32 = 40;
/// Records in a bucket on average, as a power of two.
const RUN_BITS: u32 = 3;
const MOST_BUCKET_BITS: u32 = u64::BITS - MARK_BITS;

pub struct Play {
    header: super::Header,
    count: usize,
    bucket_bits: u32,
    /// The first record of each bucket, and the count behind the last.
    starts: Vec<u32>,
    held: Vec<u8>,
    /// Records whose bucket and mark another one shares: key, record.
    twins: Vec<(Key, u32)>,
    /// The manifest, for the checksums.
    file: Option<File>,
}

fn five(b: &[u8]) -> u64 {
    u64::from(u32_at(b, 0)) | u64::from(b[4]) << 32
}

impl Play {
    /// Reads the manifest `file` of `len` bytes with every check of
    /// [`super::Table::read`].
    pub fn open(file: File, len: u64) -> Result<Self, Refusal> {
        let mut play = Self::read(&file, len)?;
        play.file = Some(file);
        Ok(play)
    }

    fn read(from: impl Read, len: u64) -> Result<Self, Refusal> {
        let count = (len.saturating_sub(HEADER_LEN as u64) / REC as u64) as usize;
        let bucket_bits = (count >> RUN_BITS).checked_ilog2().unwrap_or(0).min(MOST_BUCKET_BITS);
        let mut held = Vec::with_capacity(count * HELD);
        let mut starts = Vec::with_capacity((1 << bucket_bits) + 1);
        let mut twins: Vec<(Key, u32)> = Vec::new();
        let mut before: Option<(u64, Key)> = None;
        let (mut at, mut fits) = (0u32, u32::try_from(count).is_ok());
        let head = scan(from, len, |filed, r| {
            let key = key_of(r);
            let (bucket, mark) = place_of(filed, bucket_bits);
            while starts.len() <= bucket {
                starts.push(at);
            }
            // The bits compared, all of them: equal neighbours are twins.
            let seen = filed >> (MOST_BUCKET_BITS - bucket_bits);
            if let Some((other, first)) = before.replace((seen, key))
                && other == seen
            {
                if twins.last().is_none_or(|t| t.0 != first) {
                    twins.push((first, at - 1));
                }
                twins.push((key, at));
            }
            let offset = u64_at(r, 16);
            fits &= offset >> OFFSET_BITS == 0;
            let mut kept = [0u8; HELD];
            kept[..5].copy_from_slice(&mark.to_le_bytes()[..5]);
            kept[5..10].copy_from_slice(&offset.to_le_bytes()[..5]);
            // Stored length, raw length, kind: as they lie in the record.
            kept[10..].copy_from_slice(&r[32..41]);
            held.extend_from_slice(&kept);
            at = at.wrapping_add(1);
        })?;
        if !fits {
            return Err(CACHE_STORE_SIZE);
        }
        starts.resize((1 << bucket_bits) + 1, at);
        let header = super::Header::parse(&head).ok_or(CACHE_STORE_CORRUPT)?;
        Ok(Self { header, count, bucket_bits, starts, held, twins, file: None })
    }

    pub fn header(&self) -> super::Header {
        self.header
    }

    pub fn len(&self) -> usize {
        self.count
    }

    fn rec(&self, at: usize) -> &[u8] {
        &self.held[at * HELD..(at + 1) * HELD]
    }

    fn find(&self, key: Key) -> Option<usize> {
        let (bucket, mark) = place_of(mix(key), self.bucket_bits);
        let run = self.starts[bucket] as usize..self.starts[bucket + 1] as usize;
        let at = run.start + self.held[run.start * HELD..run.end * HELD].chunks_exact(HELD).position(|r| five(r) == mark)?;
        if self.twins.is_empty() {
            return Some(at);
        }
        let twin = |t: &&(Key, u32)| {
            let r = self.rec(t.1 as usize);
            five(r) == mark && run.contains(&(t.1 as usize))
        };
        let mut twins = self.twins.iter().filter(twin).peekable();
        if twins.peek().is_none() { Some(at) } else { twins.find(|t| t.0 == key).map(|t| t.1 as usize) }
    }

    pub fn get(&self, key: Key) -> Option<Place> {
        let r = self.rec(self.find(key)?);
        Some(Place { offset: five(&r[5..]), stored_len: u32_at(r, 10), raw_len: u32_at(r, 14), kind: r[18] })
    }

    /// The payload checksum of `key`, from the manifest file: a disk read.
    pub fn checksum(&self, key: Key) -> Result<Option<u64>, Refusal> {
        let (Some(at), Some(file)) = (self.find(key), &self.file) else { return Ok(None) };
        let mut record = [0u8; REC];
        crate::store::read_exact_at(file, &mut record, (HEADER_LEN + at * REC) as u64).map_err(|_| CACHE_IO)?;
        let kept = &record[super::MIX_LEN..];
        Ok((key_of(kept) == key).then(|| u64_at(kept, 24)))
    }
}

/// The bucket and the mark of a mix.
fn place_of(mix: u64, bucket_bits: u32) -> (usize, u64) {
    let bucket = mix.checked_shr(u64::BITS - bucket_bits).unwrap_or(0) as usize;
    (bucket, mix >> (MOST_BUCKET_BITS - bucket_bits) & ((1 << MARK_BITS) - 1))
}

#[cfg(test)]
mod tests {
    use super::super::{Table, tests::{build_image, e, k}};
    use super::*;

    #[test]
    fn every_record_is_found_and_no_other() {
        for n in [0, 1, 7, 8, 9, 300, 40_000] {
            let image = build_image(n);
            let whole = Table::parse(&image).unwrap();
            let play = Play::read(&image[..], image.len() as u64).unwrap();
            assert_eq!((play.len(), play.header().data_len, play.header().final_), (n as usize, 12345, true));
            assert!(play.twins.is_empty());
            for i in 0..n {
                assert_eq!(play.get(k(i)), whole.get(k(i)).map(Place::from), "key {i} of {n}");
                assert_eq!(play.get(k(i)), Some(e(i).into()));
            }
            assert!((n..n + 5000).all(|i| play.get(k(i)).is_none()));
        }
    }

    /// Records of equal mark and bucket, which real keys meet once in
    /// hundreds of stores, are told apart by their whole key.
    #[test]
    fn twins_answer_by_their_whole_key() {
        let image = build_image(300);
        let mut play = Play::read(&image[..], image.len() as u64).unwrap();
        let bucket = (0..play.starts.len() - 1).find(|&b| play.starts[b + 1] - play.starts[b] >= 3).unwrap();
        let first = play.starts[bucket] as usize;
        let keys: Vec<Key> = Table::parse(&image).unwrap().iter().map(|(k, _)| k).collect();
        // The second takes the first one's mark: the look at a key of that
        // mark is what is tested, so the first one's key is asked.
        let mark: Vec<u8> = play.rec(first)[..5].to_vec();
        play.held[(first + 1) * HELD..(first + 1) * HELD + 5].copy_from_slice(&mark);
        play.twins = vec![(keys[first + 1], first as u32 + 1), (keys[first], first as u32)];
        assert_eq!(play.find(keys[first]), Some(first));
        play.twins.pop();
        assert_eq!(play.find(keys[first]), None, "neither twin has this key");
        assert_eq!(play.find(keys[first + 2]), Some(first + 2), "the others do not ask the list");
    }

    #[test]
    fn damage_is_refused_and_checksums_come_from_the_file() {
        let mut image = build_image(500);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("m");
        std::fs::write(&path, &image).unwrap();
        let play = Play::open(File::open(&path).unwrap(), image.len() as u64).unwrap();
        assert_eq!(play.checksum(k(77)).unwrap(), Some(e(77).checksum));
        assert_eq!(play.checksum(k(9999)).unwrap(), None);
        image[HEADER_LEN + 100] ^= 1;
        assert_eq!(Play::read(&image[..], image.len() as u64).err(), Some(CACHE_STORE_CORRUPT));
        assert_eq!(Play::read(&image[..90], 90).err(), Some(CACHE_STORE_CORRUPT));
    }
}
