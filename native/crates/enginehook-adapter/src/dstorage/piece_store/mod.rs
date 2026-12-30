//! The converted pieces of the archives on disk (geometry and everything else
//! that is no texture): conversion before play, facts, and the reads that
//! unpack on the GPU.

pub mod convert;
pub mod facts;
pub mod gpu;
pub(super) mod lz4;
pub mod pieces;
pub mod rpf9_keys;
