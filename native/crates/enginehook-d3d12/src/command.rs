//! Command allocators and command lists, built here and submitted through the
//! queue.
//!
//! An [`Allocator`] and a [`List`] share one kind, carried in the type: an
//! [`Allocator<Direct>`] only ever backs a [`List<Direct>`](List), so a copy
//! list can never be recorded against a direct allocator. `List::create` takes
//! `&Allocator<K>` and `List::reset` takes `&Allocator<K>`, so the kind is
//! matched by the compiler, not taken from a caller argument. A list created
//! for the title uses [`List::create_on`]/[`List::reset_on`] with an
//! [`AllocatorRef`]: the console device created that allocator at slot `0x48`
//! and the title owns it, so the list borrows it and owns no reference.
//!
//! A list that exists is **closed**. [`List::create`] closes it before
//! returning, because D3D12 only executes closed lists, and the queue is the
//! only submission path: [`Queue::execute`](crate::queue::Queue::execute)
//! takes the `Option` slice the host call takes, so the caller forms it from
//! [`List::raw`]. There is no second submission path here.
//!
//! # What this layer enforces, and what it cannot
//!
//! - Creation, reset and close each answer a named [`Error`]. Nothing is
//!   retried, nothing is quietly left open.
//! - D3D12 requires an allocator to be reset only after the GPU has finished
//!   the work recorded from it. No host call reports that fact, so
//!   [`Allocator::reset`] cannot enforce it: the caller resets after the fence
//!   that proves the work finished. [`List::reset`] likewise returns with the
//!   list open, and the caller closes it before executing.
//! - A list is not thread-safe. [`Allocator`] and [`List`] are deliberately
//!   neither `Send` nor `Sync` (each holds an `Rc`), so a recording cannot be
//!   shared across threads by accident. The queues stay thread-safe; only
//!   recording is single-threaded.
//! - D3D12 does not report an allocator's command list type back to the host,
//!   so a host-created allocator of the wrong type is caught by the host's own
//!   create call, not here. The wrappers always create it with their own
//!   kind.
//!
//! # The graphics recording surface
//!
//! A native wrapper for the console's command-list object records through the
//! same list, so the list carries the D3D12 recording calls that wrapper
//! makes: pipeline and root signature binding, descriptor heaps and root
//! parameters, input assembly, draws, dispatches, render targets, barriers and
//! copies. Each call is one host call with the arguments the host takes, so a
//! caller that already holds the D3D12 view, handle or struct records exactly
//! it.
//!
//! The calls are plain recording: they keep no state, cache nothing, own no
//! heap or table and do not decide a pipeline or a resource. The list records
//! into its allocator and the caller closes it before
//! [`Queue::execute`](crate::queue::Queue::execute); submission is unchanged.
//!
//! # What a call refuses, and what it cannot
//!
//! A call refuses a request D3D12 itself would reject or treat as an error at
//! a later close: no descriptor heap or more heaps than D3D12 binds, a heap
//! with no host handle, a size with no view, zero root constants, no target at
//! all, more render targets than a blend state covers, a null target handle,
//! more vertex buffers than the input-assembler slots, a vertex or index view
//! with no address, no size or a bad stride or index alignment, a barrier of
//! unknown type with no resource behind it, and a zero address where the root
//! parameter is bound directly (that zero is exactly how a console list means
//! "unbind"). Each refusal is a named [`Error::Unsupported`] raised before the
//! host call, so nothing is recorded for it.
//!
//! An empty vertex-buffer slice is refused, not recorded: D3D12's
//! `IASetVertexBuffers` with no view is a no-op, so it cannot mean "unbind",
//! and this layer never claims a clear that does not happen.
//!
//! A call cannot check the root parameter against the bound root signature:
//! D3D12 answers a parameter the signature does not declare with a host error
//! at the call, and the list is not obliged to hold the signature the call is
//! meant for. The host call still records the parameter; the list does not
//! inspect a signature to choose a case.
//!
//! # What is deliberately absent
//!
//! `CopyBufferRegion`, `CopyTextureRegion` and `ResolveSubresource` are not
//! expressed here. A buffer copy is offsets and a byte count; a texture copy
//! and a resolve are a subresource, a footprint, a box and a format. Those
//! values come from the resource's own description (footprint, format, extent,
//! sample counts) and from where the source content sits, and the native
//! resource path owns that description. A command-list call that took raw
//! boxes and footprints would make the caller re-guess a title shape above the
//! seam; they land with the copy seam that decodes it once, not with the list.
//! `CopyResource` stays because an identical whole-resource copy has no shape
//! to decode.

use std::ffi::c_void;
use std::marker::PhantomData;
use std::rc::Rc;

use windows::Win32::Foundation::RECT as D3D12_RECT;
use windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY as D3D12_PRIMITIVE_TOPOLOGY;
use windows::Win32::Graphics::Direct3D12::{
    ID3D12CommandAllocator, ID3D12CommandSignature, ID3D12DescriptorHeap, ID3D12Device,
    ID3D12Device4, D3D12_COMMAND_LIST_FLAG_NONE,
    ID3D12GraphicsCommandList, ID3D12GraphicsCommandList2, ID3D12QueryHeap, ID3D12Resource,
    D3D12_CLEAR_FLAGS, D3D12_WRITEBUFFERIMMEDIATE_MODE_DEFAULT,
    D3D12_WRITEBUFFERIMMEDIATE_PARAMETER,
    D3D12_CPU_DESCRIPTOR_HANDLE, D3D12_GPU_DESCRIPTOR_HANDLE, D3D12_INDEX_BUFFER_VIEW,
    D3D12_QUERY_TYPE, D3D12_RESOURCE_BARRIER, D3D12_RESOURCE_BARRIER_FLAGS,
    D3D12_RESOURCE_BARRIER_FLAG_BEGIN_ONLY, D3D12_RESOURCE_BARRIER_FLAG_END_ONLY,
    D3D12_RESOURCE_BARRIER_TYPE_ALIASING, D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
    D3D12_RESOURCE_BARRIER_TYPE_UAV, D3D12_VERTEX_BUFFER_VIEW, D3D12_VIEWPORT,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R16_UINT, DXGI_FORMAT_R32_UINT};
use windows::core::Interface;

use crate::descriptor::DescriptorHeap;
use crate::error::{hr, Error, Result, Step};
use crate::pipeline::{Pipeline, RootSignature};
use crate::queue::{Compute, Copy, Direct, QueueKind, QueueKindTag};

/// A GPU virtual address, as the host API names the argument of a root
/// parameter bound directly.
///
/// The `windows` crate does not generate this C alias, while it does generate
/// the `u64` field the root calls take; the two are the same value. The name
/// is the host API's, so it keeps the host's spelling.
#[allow(non_camel_case_types)]
pub type D3D12_GPU_VIRTUAL_ADDRESS = u64;

/// A refusal raised before a host call: `shape` says what was missing.
fn refusal(shape: &'static str) -> Error {
    Error::Unsupported {
        step: Step::CommandListRecording,
        shape,
    }
}

/// The direct allocator.
pub type DirectAllocator = Allocator<Direct>;
/// The copy allocator.
pub type CopyAllocator = Allocator<Copy>;

/// The direct command list: graphics and compute recording.
pub type DirectList = List<Direct>;
/// The async compute command list: dispatch and compute-root recording.
pub type ComputeList = List<Compute>;
/// The copy command list: transfer recording.
pub type CopyList = List<Copy>;

/// A command allocator of one queue kind.
///
/// It owns the host memory the lists of its kind record into. D3D12 allows one
/// allocator to back any number of lists of its own type, but not two
/// concurrently recording lists of that type; the caller schedules allocations
/// as it schedules the work, and resets one only after the GPU finished the
/// work recorded from it.
pub struct Allocator<K: QueueKindTag> {
    allocator: ID3D12CommandAllocator,
    /// Keeps the value neither `Send` nor `Sync`: recording is single-threaded.
    _single_threaded: Rc<()>,
    _kind: PhantomData<K>,
}

impl<K: QueueKindTag> Allocator<K> {
    /// Creates the allocator on `device` with the kind's command list type.
    pub fn create(device: &ID3D12Device) -> Result<Self> {
        let _doing = enginehook_telemetry::doing::command();
        let allocator: ID3D12CommandAllocator = hr(Step::AllocatorCreation, unsafe {
            device.CreateCommandAllocator(K::KIND.command_list_type())
        })?;
        Ok(Allocator {
            allocator,
            _single_threaded: Rc::new(()),
            _kind: PhantomData,
        })
    }

    /// The allocator's kind.
    pub const fn kind(&self) -> QueueKind {
        K::KIND
    }

    /// The host allocator handle, for a host API that takes one.
    pub fn raw(&self) -> &ID3D12CommandAllocator {
        &self.allocator
    }

    /// Releases the allocator's memory back to the host for the next list.
    ///
    /// The caller resets only after the fence that proves the GPU finished the
    /// work recorded from this allocator: no host call answers that fact, so
    /// this layer cannot check it, and resetting too early would overwrite
    /// commands the GPU is still running.
    pub fn reset(&mut self) -> Result<()> {
        hr(Step::AllocatorReset, unsafe { self.allocator.Reset() })
    }
}

/// A borrowed host command allocator: the title's own object, not this crate's.
///
/// The console device's `CreateCommandAllocator` slot (`0x48`) creates the host
/// allocator and publishes that one interface pointer to the title, which owns
/// the create's reference and releases it at teardown. A console list records
/// into the same object through this borrow: it never adds and never releases a
/// reference, so releasing the list cannot release the title's allocator. The
/// console device keeps the second reference that keeps the object alive for
/// the lists that borrow it.
#[derive(Clone, Copy, Debug)]
pub struct AllocatorRef {
    raw: *mut c_void,
}

impl AllocatorRef {
    /// Borrows the live host allocator `raw` without taking a reference.
    ///
    /// # Safety
    /// `raw` must address a live `ID3D12CommandAllocator` for as long as this
    /// value and every list created from it are used. The console device's
    /// allocator registry owns the reference that keeps it alive.
    pub unsafe fn from_raw(raw: *mut c_void) -> Self {
        Self { raw }
    }

    /// Whether the borrow names no allocator. [`List::create_on`] and
    /// [`List::reset_on`] refuse it by name; nothing dereferences it.
    pub fn is_null(&self) -> bool {
        self.raw.is_null()
    }

    /// The borrowed host allocator, for a host call.
    ///
    /// `from_raw_borrowed` associates the borrow's lifetime with `self` and
    /// takes no reference, so the value must not outlive the registry's own.
    pub fn raw(&self) -> Option<&ID3D12CommandAllocator> {
        // SAFETY: `from_raw` requires a live interface pointer; the registry
        // owns a reference for as long as any list borrows it.
        unsafe { ID3D12CommandAllocator::from_raw_borrowed(&self.raw) }
    }

    /// Releases the allocator's memory back to the host for the next list.
    ///
    /// The caller resets only after the fence that proves the GPU finished the
    /// work recorded from this allocator (the frame begin's reopen is that
    /// caller). The title itself never calls `Reset`; the object is only
    /// created, handed to the list and released at teardown.
    pub fn reset(&self) -> Result<()> {
        let Some(allocator) = self.raw() else {
            return Err(Error::NullResource {
                step: Step::AllocatorReset,
                shape: "allocator",
            });
        };
        hr(Step::AllocatorReset, unsafe { allocator.Reset() })
    }
}

/// A command list of one queue kind, closed whenever it is inside this value.
///
/// [`List::create`] closes the list before returning. [`List::reset`] reopens
/// it, and the caller closes it with [`List::close`] before submitting it.
pub struct List<K: QueueKindTag> {
    /// Created as `ID3D12GraphicsCommandList2` (every D3D12 runtime the device
    /// seam accepts has it) so `List::write_marks` needs no cast per call.
    list: ID3D12GraphicsCommandList2,
    /// Keeps the value neither `Send` nor `Sync`: recording is single-threaded.
    _single_threaded: Rc<()>,
    _kind: PhantomData<K>,
}

impl<K: QueueKindTag> List<K> {
    /// Creates a list of kind `K` on `device`, recording into `allocator`, with
    /// no initial pipeline state, and closes it.
    ///
    /// The close is the object's creation state, not the title's creation seal:
    /// the title's one `Close` at creation is answered by the console list object
    /// and the first record follows it. [`List::reset`] (or the console list's
    /// `new`) reopens this list before the title records.
    pub fn create(device: &ID3D12Device, allocator: &Allocator<K>) -> Result<Self> {
        let _doing = enginehook_telemetry::doing::command();
        let list: ID3D12GraphicsCommandList2 = hr(Step::CommandListCreation, unsafe {
            device.CreateCommandList(0, K::KIND.command_list_type(), allocator.raw(), None)
        })?;
        #[cfg(feature = "diagnostics")]
        crate::measure::debug_name::set(&list, format_args!("{} list", K::KIND.name()));
        let mut list = List {
            list,
            _single_threaded: Rc::new(()),
            _kind: PhantomData,
        };
        list.close()?;
        Ok(list)
    }

    /// Creates a list of kind `K` on `device` recording into the title's
    /// borrowed allocator, with no initial pipeline state, and closes it.
    ///
    /// This is [`List::create`] for the console list: the allocator belongs to
    /// the title (created at device slot `0x48`), the list borrows it and owns
    /// no reference, and the creation close is the same object state as
    /// [`List::create`] documents.
    pub fn create_on(device: &ID3D12Device, allocator: &AllocatorRef) -> Result<Self> {
        let Some(allocator) = allocator.raw() else {
            return Err(Error::NullResource {
                step: Step::CommandListCreation,
                shape: "allocator",
            });
        };
        let _doing = enginehook_telemetry::doing::command();
        let list: ID3D12GraphicsCommandList2 = hr(Step::CommandListCreation, unsafe {
            device.CreateCommandList(0, K::KIND.command_list_type(), allocator, None)
        })?;
        #[cfg(feature = "diagnostics")]
        crate::measure::debug_name::set(&list, format_args!("{} list", K::KIND.name()));
        let mut list = List {
            list,
            _single_threaded: Rc::new(()),
            _kind: PhantomData,
        };
        list.close()?;
        Ok(list)
    }

    /// Creates a list of kind `K` with `ID3D12Device4::CreateCommandList1`: the
    /// list is born **closed** and bound to no allocator. The allocator is
    /// bound at the list's first [`List::reset_on`]. This is the native answer
    /// for a pool of lists that outlives the allocator they were created
    /// beside (the console's `CreateCommandListX` with desc flags 6).
    pub fn create_closed(device: &ID3D12Device) -> Result<Self> {
        let device4: ID3D12Device4 = hr(Step::CommandListCreation, device.cast())?;
        // SAFETY: `device4` is a live device; the call takes no pointers.
        let _doing = enginehook_telemetry::doing::command();
        let list: ID3D12GraphicsCommandList2 = hr(Step::CommandListCreation, unsafe {
            device4.CreateCommandList1(0, K::KIND.command_list_type(), D3D12_COMMAND_LIST_FLAG_NONE)
        })?;
        #[cfg(feature = "diagnostics")]
        crate::measure::debug_name::set(&list, format_args!("{} list", K::KIND.name()));
        Ok(List {
            list,
            _single_threaded: Rc::new(()),
            _kind: PhantomData,
        })
    }

    /// The list's kind.
    pub const fn kind(&self) -> QueueKind {
        K::KIND
    }

    /// The host list handle, for a recording step and for the `Option` slice
    /// [`Queue::execute`](crate::queue::Queue::execute) takes.
    ///
    /// The caller closes the list before submitting it; a list handed to a
    /// queue open is a plan fault the host layer does not repair.
    pub fn raw(&self) -> &ID3D12GraphicsCommandList {
        &self.list
    }

    /// The present writes of `marks`, in order, in one `WriteBufferImmediate`:
    /// `MARKER_OUT` lands once the work recorded before it has finished,
    /// `MARKER_IN` once that work has started. Every address is inside a
    /// booked buffer in `COPY_DEST` (a readback buffer's permanent state),
    /// 4-byte aligned; the caller resolved it. None present: no host call.
    pub(crate) fn write_marks(&self, marks: &[Option<crate::measure::gpu_trail::Write>; 3]) {
        let mut parameters = [D3D12_WRITEBUFFERIMMEDIATE_PARAMETER::default(); 3];
        let mut modes = [D3D12_WRITEBUFFERIMMEDIATE_MODE_DEFAULT; 3];
        let mut count = 0;
        for (parameter, mode) in marks.iter().flatten() {
            parameters[count] = *parameter;
            modes[count] = *mode;
            count += 1;
        }
        if count != 0 {
            // SAFETY: `self.list` is a live open list; both arrays hold
            // `count` elements and outlive the call.
            unsafe { self.list.WriteBufferImmediate(count as u32, parameters.as_ptr(), Some(modes.as_ptr())) };
        }
    }

    /// Reopens the list onto `allocator`, with no initial pipeline state.
    ///
    /// The list is left open and must be closed before it is executed; the
    /// allocator's memory is the caller's to have reset after the work
    /// recorded from it finished.
    pub fn reset(&mut self, allocator: &Allocator<K>) -> Result<()> {
        let _doing = enginehook_telemetry::doing::command();
        hr(Step::CommandListReset, unsafe {
            self.list.Reset(allocator.raw(), None)
        })
    }

    /// Reopens the list onto the title's borrowed allocator, with no initial
    /// pipeline state.
    ///
    /// The borrow is not owned: this call adds no reference to the allocator
    /// and dropping the list releases none of the title's.
    pub fn reset_on(&mut self, allocator: &AllocatorRef) -> Result<()> {
        let Some(allocator) = allocator.raw() else {
            return Err(Error::NullResource {
                step: Step::CommandListReset,
                shape: "allocator",
            });
        };
        let _doing = enginehook_telemetry::doing::command();
        hr(Step::CommandListReset, unsafe {
            self.list.Reset(allocator, None)
        })
    }

    /// Closes the list, so a queue can execute it.
    ///
    /// A host close that fails is reported at [`Step::CommandListClose`];
    /// nothing is replayed as if it had closed.
    pub fn close(&mut self) -> Result<()> {
        #[cfg(test)]
        crate::measure::gpu_events::seen::closing(&self.list);
        enginehook_telemetry::by_role!(ListClose);
        let _doing = enginehook_telemetry::doing::command();
        hr(Step::CommandListClose, unsafe { self.list.Close() })
    }

    /// Copies the whole contents of `src` to `dst`.
    ///
    /// A transfer is legal on a direct and on a copy list, so this sits on the
    /// common surface: [`List<Copy>`] and [`List<Direct>`] both record it with
    /// the one host call. An identical whole-resource copy has no shape to
    /// decode, which is why the copy regions the resource path owns are not
    /// expressed here.
    pub fn copy_resource(&self, dst: &ID3D12Resource, src: &ID3D12Resource) {
        // SAFETY: `self.list` is a live command list and both resources are
        // live; the list holds references for the duration of the call.
        unsafe { self.list.CopyResource(dst, src) };
    }
}

mod direct;
mod compute;
mod check;
use check::*;
#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Direct3D12::{
        D3D12_RESOURCE_ALIASING_BARRIER, D3D12_RESOURCE_BARRIER_0, D3D12_RESOURCE_BARRIER_FLAG_NONE,
        D3D12_RESOURCE_BARRIER_TYPE, D3D12_RESOURCE_STATE_COMMON, D3D12_RESOURCE_STATE_COPY_DEST,
        D3D12_RESOURCE_TRANSITION_BARRIER, D3D12_RESOURCE_UAV_BARRIER,
    };
    use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_FORMAT_UNKNOWN};

    fn shape(error: Error) -> &'static str {
        match error {
            Error::Unsupported { step, shape } => {
                assert_eq!(step, Step::CommandListRecording);
                assert_eq!(step.name(), "command-list-recording");
                shape
            }
            other => panic!("expected Unsupported, got {other:?}"),
        }
    }

    #[test]
    fn set_descriptor_heaps_refuses_an_empty_set() {
        assert_eq!(
            shape(check_descriptor_heaps(0).unwrap_err()),
            "command-descriptor-heaps-empty"
        );
        assert!(check_descriptor_heaps(1).is_ok());
        assert!(check_descriptor_heaps(2).is_ok());
    }

    #[test]
    fn set_descriptor_heaps_refuses_a_third_heap() {
        assert_eq!(
            shape(check_descriptor_heaps(3).unwrap_err()),
            "command-descriptor-heaps-excess"
        );
        assert_eq!(
            shape(check_descriptor_heaps(MAX_DESCRIPTOR_HEAPS + 1).unwrap_err()),
            "command-descriptor-heaps-excess"
        );
    }

    #[test]
    fn a_null_allocator_borrow_is_refused_by_name() {
        let borrow = unsafe { AllocatorRef::from_raw(std::ptr::null_mut()) };
        assert!(borrow.is_null());
        assert!(borrow.raw().is_none(), "a null borrow dereferences nothing");
        let error = borrow.reset().unwrap_err();
        assert_eq!(error.name(), "null-resource");
        assert_eq!(error.step(), Step::AllocatorReset);
    }

    #[test]
    fn a_copy_list_exposes_copy_resource() {
        // The compile-time half of the surface: both kinds take the call,
        // proved by the fn-pointer coercions, with no device and no host call.
        let _: fn(&List<Direct>, &ID3D12Resource, &ID3D12Resource) =
            List::<Direct>::copy_resource;
        let _: fn(&List<Copy>, &ID3D12Resource, &ID3D12Resource) = List::<Copy>::copy_resource;
    }

    #[test]
    fn a_null_constant_buffer_view_is_refused_by_name() {
        assert_eq!(
            shape(check_root_cbv(0).unwrap_err()),
            "command-root-cbv-null"
        );
        assert!(check_root_cbv(1).is_ok());
        assert!(check_root_cbv(u64::MAX).is_ok());
    }

    #[test]
    fn a_null_root_view_is_refused_by_name() {
        assert_eq!(
            shape(check_root_view(0).unwrap_err()),
            "command-root-view-null"
        );
        assert!(check_root_view(1).is_ok());
        assert!(check_root_view(u64::MAX).is_ok());
    }

    #[test]
    fn root_constants_refuse_an_empty_write() {
        assert_eq!(
            shape(check_root_constants(0).unwrap_err()),
            "command-root-constants-empty"
        );
        assert!(check_root_constants(1).is_ok());
    }

    fn rtv(ptr: usize) -> D3D12_CPU_DESCRIPTOR_HANDLE {
        D3D12_CPU_DESCRIPTOR_HANDLE { ptr }
    }

    fn rtv_set(count: usize) -> Vec<D3D12_CPU_DESCRIPTOR_HANDLE> {
        (0..count).map(|index| rtv(0x1000 + index * 32)).collect()
    }

    #[test]
    fn render_targets_refuse_no_target_at_all() {
        assert_eq!(
            shape(check_render_targets(&[], None).unwrap_err()),
            "command-render-targets-empty"
        );
        assert!(check_render_targets(&rtv_set(1), None).is_ok());
        assert!(check_render_targets(&[], Some(rtv(0x2000))).is_ok());
        assert!(check_render_targets(&rtv_set(MAX_RENDER_TARGETS), Some(rtv(0x2000))).is_ok());
    }

    #[test]
    fn render_targets_refuse_more_than_eight() {
        assert_eq!(
            shape(check_render_targets(&rtv_set(MAX_RENDER_TARGETS + 1), None).unwrap_err()),
            "command-render-targets-excess"
        );
        assert!(check_render_targets(&rtv_set(MAX_RENDER_TARGETS), None).is_ok());
    }

    #[test]
    fn render_targets_refuse_a_null_handle() {
        let mut targets = rtv_set(2);
        targets[1] = rtv(0);
        assert_eq!(
            shape(check_render_targets(&targets, None).unwrap_err()),
            "command-render-target-null"
        );
        assert_eq!(
            shape(check_render_targets(&rtv_set(1), Some(rtv(0))).unwrap_err()),
            "command-depth-stencil-null"
        );
    }

    #[test]
    fn viewports_refuse_an_empty_set() {
        assert_eq!(
            shape(check_viewports(0).unwrap_err()),
            "command-viewports-empty"
        );
        assert!(check_viewports(1).is_ok());
        assert!(check_viewports(16).is_ok());
    }

    #[test]
    fn scissors_refuse_an_empty_set() {
        assert_eq!(shape(check_scissors(0).unwrap_err()), "command-scissors-empty");
        assert!(check_scissors(1).is_ok());
        assert!(check_scissors(16).is_ok());
    }

    fn vertex_view(location: u64, size: u32, stride: u32) -> D3D12_VERTEX_BUFFER_VIEW {
        D3D12_VERTEX_BUFFER_VIEW {
            BufferLocation: location,
            SizeInBytes: size,
            StrideInBytes: stride,
        }
    }

    #[test]
    fn an_empty_vertex_buffer_set_is_refused_not_recorded_as_a_clear() {
        // `IASetVertexBuffers(0, 0)` is a no-op in D3D12, so it cannot unbind
        // the slots: the clear shape has no host call and is named instead.
        assert_eq!(
            shape(check_vertex_buffers(0, &[]).unwrap_err()),
            "command-vertex-buffers-empty"
        );
        assert!(check_vertex_buffers(0, &[vertex_view(0x1000, 64, 16)]).is_ok());
    }

    #[test]
    fn more_vertex_buffers_than_slots_are_refused() {
        let views: Vec<D3D12_VERTEX_BUFFER_VIEW> = (0..MAX_VERTEX_BUFFER_SLOTS + 1)
            .map(|index| vertex_view(0x1000 + index as u64 * 64, 64, 16))
            .collect();
        assert_eq!(
            shape(check_vertex_buffers(0, &views).unwrap_err()),
            "command-vertex-buffers-excess"
        );
        assert!(check_vertex_buffers(0, &views[..MAX_VERTEX_BUFFER_SLOTS]).is_ok());
    }

    #[test]
    fn a_start_slot_is_bounded_by_start_plus_count() {
        let views = [vertex_view(0x1000, 64, 16), vertex_view(0x2000, 64, 16)];
        assert!(check_vertex_buffers(30, &views).is_ok());
        assert_eq!(
            shape(check_vertex_buffers(31, &views).unwrap_err()),
            "command-vertex-buffers-excess"
        );
        assert_eq!(
            shape(check_vertex_buffers(u32::MAX, &views).unwrap_err()),
            "command-vertex-buffers-excess"
        );
    }

    #[test]
    fn null_location_and_zero_stride_are_valid_d3d12_and_not_refused() {
        // A null address unbinds the slot, whatever size and stride say.
        assert!(check_vertex_buffers(0, &[vertex_view(0, 0, 0)]).is_ok());
        assert!(check_vertex_buffers(0, &[vertex_view(0, 64, 16)]).is_ok());
        // A zero stride on a bound view is valid.
        assert!(check_vertex_buffers(0, &[vertex_view(0x1000, 64, 0)]).is_ok());
    }

    #[test]
    fn a_malformed_bound_vertex_buffer_view_is_refused_by_name() {
        assert_eq!(
            shape(check_vertex_buffers(0, &[vertex_view(0x1000, 0, 16)]).unwrap_err()),
            "command-vertex-buffer-size-zero"
        );
        assert!(check_vertex_buffers(0, &[vertex_view(0x1000, 64, MAX_VERTEX_STRIDE)]).is_ok());
        assert_eq!(
            shape(
                check_vertex_buffers(0, &[vertex_view(0x1000, 64, MAX_VERTEX_STRIDE + 1)])
                    .unwrap_err()
            ),
            "command-vertex-buffer-stride-excess"
        );
    }

    fn index_view(location: u64, size: u32, format: DXGI_FORMAT) -> D3D12_INDEX_BUFFER_VIEW {
        D3D12_INDEX_BUFFER_VIEW {
            BufferLocation: location,
            SizeInBytes: size,
            Format: format,
        }
    }

    #[test]
    fn a_well_formed_index_buffer_is_accepted() {
        assert!(check_index_buffer(&index_view(0x1000, 6, DXGI_FORMAT_R16_UINT)).is_ok());
        assert!(check_index_buffer(&index_view(0x1000, 12, DXGI_FORMAT_R32_UINT)).is_ok());
    }

    #[test]
    fn a_malformed_index_buffer_is_refused_by_name() {
        assert_eq!(
            shape(check_index_buffer(&index_view(0, 6, DXGI_FORMAT_R16_UINT)).unwrap_err()),
            "command-index-buffer-location-null"
        );
        assert_eq!(
            shape(check_index_buffer(&index_view(0x1000, 6, DXGI_FORMAT_UNKNOWN)).unwrap_err()),
            "command-index-format-unknown"
        );
        assert_eq!(
            shape(check_index_buffer(&index_view(0x1000, 0, DXGI_FORMAT_R16_UINT)).unwrap_err()),
            "command-index-buffer-size-zero"
        );
        assert_eq!(
            shape(check_index_buffer(&index_view(0x1000, 5, DXGI_FORMAT_R16_UINT)).unwrap_err()),
            "command-index-buffer-size-misaligned"
        );
        assert_eq!(
            shape(check_index_buffer(&index_view(0x1002, 4, DXGI_FORMAT_R32_UINT)).unwrap_err()),
            "command-index-buffer-location-misaligned"
        );
    }

    fn uav_barrier() -> D3D12_RESOURCE_BARRIER {
        // A null resource means every UAV access: D3D12's own shape, and the
        // one valid barrier this device-free test can build.
        D3D12_RESOURCE_BARRIER {
            Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
            Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
            Anonymous: D3D12_RESOURCE_BARRIER_0 {
                UAV: std::mem::ManuallyDrop::new(D3D12_RESOURCE_UAV_BARRIER {
                    pResource: std::mem::ManuallyDrop::new(None),
                }),
            },
        }
    }

    fn transition_barrier() -> D3D12_RESOURCE_BARRIER {
        D3D12_RESOURCE_BARRIER {
            Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
            Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
            Anonymous: D3D12_RESOURCE_BARRIER_0 {
                Transition: std::mem::ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                    pResource: std::mem::ManuallyDrop::new(None),
                    Subresource: 0,
                    StateBefore: D3D12_RESOURCE_STATE_COMMON,
                    StateAfter: D3D12_RESOURCE_STATE_COPY_DEST,
                }),
            },
        }
    }

    fn aliasing_barrier() -> D3D12_RESOURCE_BARRIER {
        D3D12_RESOURCE_BARRIER {
            Type: D3D12_RESOURCE_BARRIER_TYPE_ALIASING,
            Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
            Anonymous: D3D12_RESOURCE_BARRIER_0 {
                Aliasing: std::mem::ManuallyDrop::new(D3D12_RESOURCE_ALIASING_BARRIER {
                    pResourceBefore: std::mem::ManuallyDrop::new(None),
                    pResourceAfter: std::mem::ManuallyDrop::new(None),
                }),
            },
        }
    }

    #[test]
    fn an_empty_barrier_list_is_a_documented_no_op() {
        assert!(check_barriers(&[]).is_ok());
    }

    #[test]
    fn a_barrier_list_of_legal_shape_passes() {
        assert!(check_barriers(&[uav_barrier(), uav_barrier()]).is_ok());
    }

    #[test]
    fn a_transition_without_a_resource_is_refused_by_name() {
        assert_eq!(
            shape(check_barriers(&[transition_barrier()]).unwrap_err()),
            "command-barrier-resource-null"
        );
    }

    #[test]
    fn a_transition_to_the_same_state_is_refused_by_name() {
        // D3D12 rejects a transition whose before and after states are equal,
        // so the plan fault is named here rather than at execute. The state
        // pair is the caller's fact; only the equality is refused. The helper's
        // resource is null, so this also pins the order: the state pair is read
        // before the resource, and a same-state transition is named as such.
        let mut barrier = transition_barrier();
        // SAFETY: `Type` names the transition member, which this test filled.
        let transition = unsafe { &mut *barrier.Anonymous.Transition };
        transition.StateAfter = transition.StateBefore;
        assert_eq!(
            shape(check_barriers(&[barrier]).unwrap_err()),
            "command-barrier-same-state"
        );
    }

    #[test]
    fn an_aliasing_barrier_without_a_destination_is_refused_by_name() {
        assert_eq!(
            shape(check_barriers(&[aliasing_barrier()]).unwrap_err()),
            "command-barrier-alias-destination-null"
        );
    }

    #[test]
    fn a_barrier_of_unknown_type_or_flags_is_refused_by_name() {
        let mut unknown_type = uav_barrier();
        unknown_type.Type = D3D12_RESOURCE_BARRIER_TYPE(7);
        assert_eq!(
            shape(check_barrier(&unknown_type).unwrap_err()),
            "command-barrier-type-unknown"
        );

        let mut mixed_flags = uav_barrier();
        mixed_flags.Flags = D3D12_RESOURCE_BARRIER_FLAGS(
            D3D12_RESOURCE_BARRIER_FLAG_BEGIN_ONLY.0 | D3D12_RESOURCE_BARRIER_FLAG_END_ONLY.0,
        );
        assert_eq!(
            shape(check_barrier(&mixed_flags).unwrap_err()),
            "command-barrier-flags-conflict"
        );

        let mut unknown_flags = uav_barrier();
        unknown_flags.Flags = D3D12_RESOURCE_BARRIER_FLAGS(0x10);
        assert_eq!(
            shape(check_barrier(&unknown_flags).unwrap_err()),
            "command-barrier-flags-unknown"
        );
    }

    #[test]
    fn a_refusal_names_the_recording_step_and_its_shape() {
        let error = check_render_targets(&[], None).unwrap_err();
        assert_eq!(error.name(), "unsupported-shape");
        assert_eq!(error.step(), Step::CommandListRecording);
        assert_eq!(
            error.to_string(),
            "command-list-recording: unsupported shape command-render-targets-empty"
        );
    }
}
