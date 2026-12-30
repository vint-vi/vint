//! How a pipeline is made: the title's create as a recipe, the root signature, the
//! state stream and its key, the driver object and the book of those that live.

pub(super) mod book;
pub(super) mod bounds;
pub(super) mod build;
pub(super) mod check;
pub(super) mod create;
pub mod depth_bias;
// The standard flavour leaves out its AGS table, not that table's imports.
#[cfg_attr(not(feature = "amd"), allow(unused_imports))]
pub(super) mod derived_root;
pub(super) mod driver_key;
pub(super) mod first_bind;
pub(super) mod ids;
pub(super) mod mesh_stream;
pub(super) mod objects;
pub(super) mod recipe;
pub(super) mod rect;
pub(super) mod root_layout;
pub(super) mod state;
pub(super) mod table_cbv_param;
#[cfg(test)]
#[path = "tests/rect.rs"]
mod rect_tests;
#[cfg(test)]
#[path = "tests/table_cbv_param.rs"]
mod table_cbv_param_tests;
#[cfg(test)]
#[path = "tests/xdxr.rs"]
mod xdxr_tests;
