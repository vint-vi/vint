//! Shader capture: the inputs of chosen programs, taken from the running
//! title, so one program can be measured alone.
//! A diagnostic build only (feature `shader-capture`); nothing here exists in
//! the product.
//!
//! How one call is taken:
//!
//! - **Creates** note what they were made from: resources, descriptors, root
//!   signatures, the pipelines of listed programs ([`registry`],
//!   [`programs`]). Nothing the title asked for changes.
//! - **Record** (`console/list/captured.rs`): a listed program's call is put
//!   in a native list part of its own. The title's recording is complete and
//!   in order whether or not a capture follows.
//! - **Submit** ([`run`]): at that part, the queue runs our list in its place:
//!   the same call under the same state with the instrumented program
//!   ([`instrument`]), which computes the same results and also records every
//!   descriptor it read through. That record, not a guess, bounds the inputs.
//!   Copies before and after the call go to memory the CPU reads.
//! - What the record names and the copies did not cover is copied right after
//!   when the call cannot have written it, else the next call is taken with
//!   the wider set. A call whose inputs cannot be bounded is not taken, with
//!   the reason in the log; after [`run::TRIES`] such calls the program is
//!   refused by name.

pub mod bound;
pub mod copies;
pub mod dxc;
pub mod extent;
pub mod file;
pub mod instrument;
pub mod programs;
pub mod registry;
pub mod replay;
pub mod roots;
pub mod run;
pub mod scene;

pub use programs::{Config, begin_call, configure, end_call, note_pipeline, note_root, note_signature, signature, wanted};
pub use registry::{note_barriers, note_copy, note_cbv, note_dsv, note_resource, note_rtv, note_sampler, note_srv, note_uav};
pub use run::execute;

/// A native list starts a new recording: what it recorded before is void.
pub fn list_reset(list: usize) {
    registry::forget_list(list);
    programs::forget_list(list);
}

#[cfg(test)]
mod tests;
