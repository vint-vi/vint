//! The portable resource book: one owner for every host resource a graphics
//! backend can bind, keyed by generation, with no knowledge of the engine, of
//! D3D12 or of any title address.
//!
//! - [`resources`]: the [`resources::ResourceBook`]. A PC title's resource
//!   manager: create from a plan, hand back what the engine needs, take
//!   content, know when it is ready, destroy after the GPU is done.
//! - [`budget`]: the GPU memory gauge the backend publishes once per frame
//!   and the engine's streaming getters read.
//! - [`pipelines`]: what names a pipeline: the [`pipelines::Recipe`] of what
//!   the engine asked for and the [`pipelines::Form`] the backend makes of it.
//! - [`timeline`]: the order in which the work of several queues is handed to
//!   the host, with the title's labels as points on the queues' clocks.
//!
//! The types here carry no engine, D3D12 or HLE name: another backend
//! writes only its own adapter.

#![deny(clippy::undocumented_unsafe_blocks)]
#![deny(unsafe_op_in_unsafe_fn)]

pub mod budget;
pub mod pipelines;
pub mod point;
pub mod resources;
pub mod timeline;
