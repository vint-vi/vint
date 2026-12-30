//! The stages of a pipeline: a console shader translated or replaced, once, and
//! kept in memory and on disk.

pub(super) mod emit_panic;
pub(super) mod inflight;
pub(super) mod mesh_memo;
pub(super) mod own_rows;
pub(super) mod replace;
pub(super) mod replace_interface;
pub(super) mod savings;
pub(super) mod stage_key;
pub(super) mod stage_refusal;
pub(super) mod stage_store;
pub(super) mod stages;
pub(super) mod translate;
pub(super) mod translator;
#[cfg(test)]
#[path = "tests/replace.rs"]
mod replace_tests;
