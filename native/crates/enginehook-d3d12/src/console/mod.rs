//! The console objects the title's device wrapper hands out, stood in place of
//! the host's own, each on the [`object`](crate::object) base.
//!
//! One module per console object. [`device`] is the device itself
//! (`ID3D12Device11` in the title's IID), the object `create/device` answers;
//! it makes the console queue at slot `0x40`, the console lists at slot
//! `0x248` and the console fence at slot `0x120`. [`queue`] is the command queue (`ID3D12CommandQueue`), built on the
//! native [`queue::DirectQueue`](crate::queue::DirectQueue) and the one frame
//! host's fence order: it closes the submitted lists and executes them.
//! [`list`] is the command list (`ID3D12GraphicsCommandList6` in the console's
//! newer table), built on the native [`command::List`](crate::command::List).
//! [`pipeline_stream`] decodes the console `0x2B0` graphics stream once, at the
//! stream create seam, into the plan fields the host pipeline takes.

pub mod allocator;
pub mod allocator_data;
pub mod allocator_registry;
pub mod device;
pub mod fence;
pub mod labels;
pub mod list;
pub mod native_allocators;
pub mod pipeline_stream;
pub mod queue;
pub mod site;
pub mod update;
