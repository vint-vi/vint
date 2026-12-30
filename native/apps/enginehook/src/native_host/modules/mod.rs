//! Module namespace of the host-served console texture library (`xg`),
//! ray-tracing builder (`xbvh`) and the console allocator's CPU-only pair
//! (`cpu_alloc_export`).
//!
//! Everything here is Win32 native code; nothing is a re-export of the HLE
//! crate.

pub mod cpu_alloc_export;
pub mod d3d12_pure;
pub mod xg;
pub mod xbvh;
