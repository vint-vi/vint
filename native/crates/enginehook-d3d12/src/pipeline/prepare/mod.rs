//! What is done ahead of the title: which pipelines are listed, the files that
//! remember them, the order of the work and who carries it out.

pub(super) mod burst;
pub mod compile_progress;
pub(crate) mod compile_stack;
pub(super) mod compiling;
pub mod deferred;
pub(super) mod disk;
pub(super) mod driver_files;
pub(super) mod driver_held;
pub(super) mod epoch;
pub(super) mod marks;
pub(super) mod old_places;
pub(super) mod old_sets;
pub(super) mod precompile;
pub(super) mod precreate;
pub(super) mod preparation;
pub(super) mod prewarm;
pub(super) mod remainder;
pub(super) mod scheduler;
pub(super) mod sessions;
pub(super) mod used_before;
pub(super) mod used_first;
#[cfg(test)]
#[path = "tests/disk.rs"]
mod disk_tests;
#[cfg(test)]
#[path = "tests/precreate.rs"]
mod precreate_tests;
