//! Entry checksum: XXH3-64. Chosen over BLAKE3 because the cache is local and
//! the threat is bit rot / torn writes, not an adversary; XXH3 runs at memory
//! bandwidth (tens of GB/s with AVX2) so verifying a hit costs far less than
//! the read, while BLAKE3 is several times slower single-threaded.

#[inline]
pub fn checksum(bytes: &[u8]) -> u64 {
    xxhash_rust::xxh3::xxh3_64(bytes)
}
