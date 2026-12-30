//! The request identity: 16 bytes of fixed-size integers, no strings.

use std::hash::{Hash, Hasher};

use enginehook_contract::refusal::Refusal;

use crate::refusals::CACHE_KEY_RANGE;

const OFFSET_BITS: u32 = 56;
const OFFSET_MASK: u64 = (1 << OFFSET_BITS) - 1;

/// Archive file id (assigned once when the engine opens the archive), size,
/// and offset+codec packed in one word: `offset` in the low 56 bits, the codec
/// id in the top 8.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(C)]
pub struct Key {
    file: u32,
    size: u32,
    offset_codec: u64,
}

const _: () = assert!(size_of::<Key>() == 16);

impl Key {
    /// Packs the identity. An offset that needs more than 56 bits is refused.
    pub fn new(file: u32, offset: u64, size: u32, codec: u8) -> Result<Self, Refusal> {
        if offset > OFFSET_MASK {
            return Err(CACHE_KEY_RANGE);
        }
        Ok(Self { file, size, offset_codec: offset | (u64::from(codec) << OFFSET_BITS) })
    }

    /// A content identity: the first 128 bits of a strong hash of what the
    /// entry was derived from (a shader cache keys on the translator's own
    /// content key). The bits fill the whole key; [`Key::file`], [`Key::size`],
    /// [`Key::offset`] and [`Key::codec`] carry no meaning for such a key and
    /// a content cache never asks them.
    pub const fn from_content(hash: [u8; 16]) -> Self {
        let a = u64::from_le_bytes([
            hash[0], hash[1], hash[2], hash[3], hash[4], hash[5], hash[6], hash[7],
        ]);
        let b = u64::from_le_bytes([
            hash[8], hash[9], hash[10], hash[11], hash[12], hash[13], hash[14], hash[15],
        ]);
        Self::from_words(a, b)
    }

    pub const fn file(self) -> u32 {
        self.file
    }
    pub const fn size(self) -> u32 {
        self.size
    }
    pub const fn offset(self) -> u64 {
        self.offset_codec & OFFSET_MASK
    }
    pub const fn codec(self) -> u8 {
        (self.offset_codec >> OFFSET_BITS) as u8
    }

    /// The two words of the key, for the on-disk record.
    pub(crate) const fn words(self) -> (u64, u64) {
        (((self.size as u64) << 32) | self.file as u64, self.offset_codec)
    }

    pub(crate) const fn from_words(a: u64, b: u64) -> Self {
        Self { file: a as u32, size: (a >> 32) as u32, offset_codec: b }
    }
}

impl Hash for Key {
    /// Two integer writes; foldhash folds them in a few cycles.
    #[inline]
    fn hash<H: Hasher>(&self, state: &mut H) {
        let (a, b) = self.words();
        state.write_u64(a);
        state.write_u64(b);
    }
}

#[cfg(test)]
#[path = "key/tests.rs"]
mod tests;
