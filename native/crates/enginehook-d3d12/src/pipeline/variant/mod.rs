//! The variants of a pipeline: masked, limited, and when each one is made.

pub(super) mod interface;
pub(super) mod limited;
pub(super) mod mask_param;
pub(super) mod masked;
pub(super) mod masked_job;
pub(super) mod mesh_limit_param;
pub(super) mod variants;
#[cfg(test)]
#[path = "tests/masked.rs"]
pub(crate) mod masked_tests;
