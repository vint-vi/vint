//! The codec contract. GDeflate arrives with the DirectStorage step; there is
//! no stored/uncompressed path and no fallback codec in this crate.

use enginehook_contract::refusal::Refusal;

use crate::key::Key;
use crate::refusals::CACHE_CODEC_MISMATCH;

pub trait Codec: Send + Sync {
    /// The id packed into [`Key::codec`] and checked on decode.
    fn id(&self) -> u8;
    /// Appends the compressed form of `raw` to `out`.
    fn compress(&self, raw: &[u8], out: &mut Vec<u8>) -> Result<(), Refusal>;
    /// Appends exactly `raw_len` decompressed bytes to `out` (CPU path; the
    /// production hit path decompresses on the GPU).
    fn decompress_cpu(&self, stored: &[u8], raw_len: usize, out: &mut Vec<u8>) -> Result<(), Refusal>;
}

/// Decodes `stored` with `codec` after checking it is the codec the key names.
pub fn decode(
    codec: &dyn Codec,
    key: Key,
    stored: &[u8],
    raw_len: usize,
    out: &mut Vec<u8>,
) -> Result<(), Refusal> {
    if codec.id() != key.codec() {
        return Err(CACHE_CODEC_MISMATCH);
    }
    codec.decompress_cpu(stored, raw_len, out)
}

#[cfg(test)]
pub(crate) mod test_codec {
    use super::*;

    /// Tests only: copies bytes through.
    pub struct Identity;

    impl Codec for Identity {
        fn id(&self) -> u8 {
            1
        }
        fn compress(&self, raw: &[u8], out: &mut Vec<u8>) -> Result<(), Refusal> {
            out.extend_from_slice(raw);
            Ok(())
        }
        fn decompress_cpu(&self, stored: &[u8], raw_len: usize, out: &mut Vec<u8>) -> Result<(), Refusal> {
            if stored.len() != raw_len {
                return Err(CACHE_CODEC_MISMATCH);
            }
            out.extend_from_slice(stored);
            Ok(())
        }
    }
}
