//! The converted pieces of the archives on disk (geometry and everything else
//! that is no texture): conversion before play, facts, and the reads that
//! unpack on the GPU.

// VINT, 2026-12-30. Direct keeps only the archive facts on disk.
pub mod convert;
pub mod direct;
pub mod facts;
pub mod gpu;
pub(super) mod lz4;
pub mod pieces;
pub mod rpf9_keys;

#[cfg(test)]
mod tests_direct_oracle;
