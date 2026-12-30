//! The table cipher that encrypts an RPF9 table of contents. Pure: every table and key
//! is title data the caller reads from the image ([`KeyMaterial`]); nothing
//! here is a title literal.
//!
//! - Block decrypt: 16 input encoding tables of 256 bytes, the round keys XORed in, 13
//!   rounds over 16 tables of 256 dwords, then 16 output byte tables of the key.
//! - CBC: one context per call, chained across every range it is given.
//! - Key blob: magic, 60 round-key dwords, 16 × 256 output bytes; looked up by
//!   `id << 32 | flag << 24`, `flag` = 2 for the algorithms 16..=21.

use super::Error;

/// Bytes of a key blob: magic, 60 round keys, 16 output tables.
pub const KEY_BLOB: usize = 4 + 60 * 4 + 16 * 256;

/// The title's cipher data, read from its image by the caller.
#[derive(Clone, Debug)]
pub struct KeyMaterial {
    /// 16 input encoding tables of 256 bytes (`image + 0x6036F30`).
    pub input: Vec<u8>,
    /// 16 round tables of 256 dwords.
    pub rounds: Vec<u32>,
    /// Algorithm per algorithm index.
    pub algorithms: Vec<u32>,
    /// The key store: `(lookup key, blob)`.
    pub keys: Vec<(u64, Vec<u8>)>,
    pub blob_magic: u32,
    /// Stage 1 (selector `+0x2E >> 1`): its selector, key id, algorithm index and
    /// IV.
    pub stage1_selector: u8,
    pub stage1_key_id: u32,
    pub stage1_algorithm_index: u16,
    pub stage1_iv: [u8; 16],
}

pub const BAD_TABLES: Error = Error("rpf9-cipher-tables");
pub const KEY_UNKNOWN: Error = Error("rpf9-key-unknown");
pub const KEY_BLOB_SHAPE: Error = Error("rpf9-key-blob");
pub const ALGORITHM_INDEX: Error = Error("rpf9-algorithm-index");
pub const RANGE: Error = Error("rpf9-cipher-range");

impl KeyMaterial {
    /// Checks the table sizes once.
    pub fn check(&self) -> Result<(), Error> {
        if self.input.len() != 16 * 256 || self.rounds.len() != 16 * 256 || self.algorithms.len() != 0x13 {
            return Err(BAD_TABLES);
        }
        Ok(())
    }

    /// The algorithm of `index` (past `0x12` the title answers 0).
    pub fn algorithm(&self, index: u16) -> Result<u32, Error> {
        self.algorithms.get(usize::from(index)).copied().ok_or(ALGORITHM_INDEX)
    }

    /// The key schedule of key `id` under algorithm `algorithm`.
    pub fn schedule(&self, id: u32, algorithm: u32) -> Result<Schedule, Error> {
        let flag: u64 = if (16..=21).contains(&algorithm) { 2 } else { 0 };
        let lookup = (u64::from(id) << 32) | (flag << 24);
        let blob = self.keys.iter().find(|(k, _)| *k == lookup).map(|(_, b)| b).ok_or(KEY_UNKNOWN)?;
        if blob.len() < KEY_BLOB || u32::from_le_bytes([blob[0], blob[1], blob[2], blob[3]]) != self.blob_magic {
            return Err(KEY_BLOB_SHAPE);
        }
        let mut round_keys = [0u32; 60];
        for (i, k) in round_keys.iter_mut().enumerate() {
            let at = 4 + 4 * i;
            *k = u32::from_le_bytes([blob[at], blob[at + 1], blob[at + 2], blob[at + 3]]);
        }
        let mut output = [[0u8; 256]; 16];
        for (i, table) in output.iter_mut().enumerate() {
            let at = 4 + 240 + 256 * i;
            table.copy_from_slice(&blob[at..at + 256]);
        }
        Ok(Schedule { round_keys, output })
    }
}

/// One key's round keys and output tables.
pub struct Schedule {
    round_keys: [u32; 60],
    output: [[u8; 256]; 16],
}

/// The decryption of one 16-byte block.
fn block(m: &KeyMaterial, k: &Schedule, b: &[u8; 16]) -> [u8; 16] {
    let it = |t: usize, v: u8| u32::from(m.input[256 * t + usize::from(v)]);
    let t = |table: usize, v: u32| m.rounds[256 * table + (v & 0xFF) as usize];
    let mut s = [0u32; 4];
    for (w, word) in s.iter_mut().enumerate() {
        let x = (it(4 * w, b[4 * w]) << 24) ^ (it(4 * w + 1, b[4 * w + 1]) << 16) ^ (it(4 * w + 2, b[4 * w + 2]) << 8) ^ it(4 * w + 3, b[4 * w + 3]);
        *word = x ^ k.round_keys[w];
    }
    let [mut s0, mut s1, mut s2, mut s3] = s;
    let mut r = 4;
    for _ in 0..13 {
        let rk = &k.round_keys[r..r + 4];
        let n0 = rk[0] ^ t(7, s1) ^ t(0, s0 >> 24) ^ t(13, s3 >> 16) ^ t(10, s2 >> 8);
        let n1 = rk[1] ^ t(11, s2) ^ t(4, s1 >> 24) ^ t(14, s3 >> 8) ^ t(1, s0 >> 16);
        let n2 = rk[2] ^ t(15, s3) ^ t(8, s2 >> 24) ^ t(2, s0 >> 8) ^ t(5, s1 >> 16);
        let n3 = rk[3] ^ t(3, s0) ^ t(12, s3 >> 24) ^ t(6, s1 >> 8) ^ t(9, s2 >> 16);
        (s0, s1, s2, s3) = (n0, n1, n2, n3);
        r += 4;
    }
    let o = |table: usize, v: u32| k.output[table][(v & 0xFF) as usize];
    [
        o(0, s0 >> 24),
        o(1, s3 >> 16),
        o(2, s2 >> 8),
        o(3, s1),
        o(4, s1 >> 24),
        o(5, s0 >> 16),
        o(6, s3 >> 8),
        o(7, s2),
        o(8, s2 >> 24),
        o(9, s1 >> 16),
        o(10, s0 >> 8),
        o(11, s3),
        o(12, s3 >> 24),
        o(13, s2 >> 16),
        o(14, s1 >> 8),
        o(15, s0),
    ]
}

/// CBC-decrypts `ranges` of `buf` in place with one context: the chain runs
/// on from one range to the next. Every range is whole blocks inside `buf`.
pub fn cbc_decrypt(m: &KeyMaterial, k: &Schedule, iv: &[u8; 16], buf: &mut [u8], ranges: &[(usize, usize)]) -> Result<(), Error> {
    let mut previous = *iv;
    for &(at, len) in ranges {
        if len % 16 != 0 || at.checked_add(len).is_none_or(|end| end > buf.len()) {
            return Err(RANGE);
        }
        for chunk in buf[at..at + len].chunks_exact_mut(16) {
            let cipher: [u8; 16] = chunk.try_into().map_err(|_| RANGE)?;
            let plain = block(m, k, &cipher);
            for (i, byte) in chunk.iter_mut().enumerate() {
                *byte = plain[i] ^ previous[i];
            }
            previous = cipher;
        }
    }
    Ok(())
}
