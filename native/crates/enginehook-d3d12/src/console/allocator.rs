//! The console command allocator: the object device slot `0x48`
//! `CreateCommandAllocator(type, iid, out)` answers, with the console table in
//! front of the native allocators its lists share with the lists of others
//! ([`super::native_allocators`]).
//!
//! # The console table
//!
//! The console lays the allocator's table out as `GraphicsUnknown` (`+0x00`
//! QueryInterface, `+0x08` AddRef, `+0x10` Release), `D3D12Object` (`+0x18`
//! GetPrivateData, `+0x20` SetPrivateData, `+0x28` SetPrivateDataInterface,
//! `+0x30` SetName), `D3D12DeviceChild` (`+0x38` GetDevice), `D3D12Pageable`
//! (no entry), then the allocator's own two: **`+0x40` `Reset()`** and
//! **`+0x48` `SetAllocatorCallbackX(callback, context)`**, ten slots
//! ([`object::console_slots::ALLOCATOR`]). The desktop table has the same first
//! nine entries and ends at `Reset`: it has no `+0x48`, which is why a native
//! allocator handed to the title crashed.
//!
//! # The contract
//!
//! - **Result**: the title's allocator object answers the two slots the
//!   engine calls, on the native allocators behind it.
//! - **Object**: one `#[repr(C)]` [`ConsoleAllocator`]: the [`Object`] base,
//!   the native allocators of its type and the type the title asked for
//!   (`0` direct, `2` compute).
//! - **Allocation**: the box [`create`] makes, with the create's one
//!   reference, which becomes the title's. A list holds one more only while it
//!   records ([`Lease`]); the device's registry holds none
//!   ([`super::allocator_registry`]). Slot `0x10` is [`object::release_boxed`],
//!   which frees the box on its final release. The native allocators belong to
//!   the device's [`NativeAllocators`].
//! - **Completion**: `Reset`, called by the engine's own rotation after its own
//!   fence, frees the data its lists placed. The native allocators are reset
//!   by the completion of the lists themselves. A list still recording on
//!   this object is the named stop `allocator-reset`.
//!   `SetAllocatorCallbackX` registers the title's command-memory provider: the
//!   console runtime calls it when the allocator needs memory for a list's
//!   commands. A PC allocator owns its command memory (the driver allocates
//!   it), so the provider is never needed and the slot performs no host
//!   operation; it records nothing and keeps no state.
//! - **Retirement**: the box and its data go with the title's release (13 at
//!   its start, the rest at teardown), or with the close of the last list that
//!   records on it. The native allocators go with the device and the last box.
//! - **Failure**: every other slot is the object base's named unported stop;
//!   a null `this` is `console-allocator`.

use std::ffi::c_void;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, PoisonError};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_RESOURCE_BARRIER, D3D12_RESOURCE_BARRIER_TYPE_UAV, ID3D12Device, ID3D12GraphicsCommandList4,
};

use crate::command::AllocatorRef;
use crate::console::allocator_data::AllocatorData;
use crate::console::allocator_registry::Registry;
use crate::console::device::ALLOCATOR_IID;
use crate::console::native_allocators::NativeAllocators;
use crate::console::queue::{EngineClocks, EngineTimeline};
use crate::error::{Error, Result, Step};
use crate::object::{self, Iid, Object, Table, This, HRESULT, S_OK};
use crate::resource::alloc::Allocator as Memory;

/// The interfaces this object serves; `IUnknown` is [`object::is`]'s.
pub const ALLOCATOR_IIDS: [Iid; 1] = [ALLOCATOR_IID];

/// The allocator's table length (ten slots, `+0x00..=+0x48`).
const ALLOCATOR_SLOTS: usize = object::console_slots::ALLOCATOR;

/// The allocator's byte offsets.
pub mod slot {
    /// `IUnknown::Release`.
    pub const RELEASE: usize = 0x10;
    /// `Reset()`.
    pub const RESET: usize = 0x40;
    /// `SetAllocatorCallbackX(callback, context)`.
    pub const SET_CALLBACK_X: usize = 0x48;
}

const _: () = assert!(slot::SET_CALLBACK_X / 8 + 1 == ALLOCATOR_SLOTS);

/// The console allocator object the title holds.
#[repr(C)]
pub struct ConsoleAllocator {
    object: Object,
    /// The native allocators of this type, shared by the title's.
    natives: Arc<NativeAllocators>,
    /// Where the device finds it; it leaves when it is dropped.
    live: Arc<Registry>,
    /// Its lists open now.
    open: AtomicU32,
    /// Recordings started on it, each one's number ([`Lease::recording`]).
    recordings: AtomicU64,
    /// The console type the title asked for: `0` direct, `2` compute.
    list_type: u32,
    /// The GPU-read inputs lists recorded on this allocator place by GPU
    /// address ([`AllocatorData`]); rewound by [`reset`] only.
    data: crate::locks::TimedMutex<AllocatorData>,
}

impl Drop for ConsoleAllocator {
    fn drop(&mut self) {
        self.live.leave(self as *const Self as usize);
    }
}

/// One recording's use of a native allocator, from the list's `ResetX` to its
/// submission. A list dropped while it records keeps the native allocator from
/// every other list: only [`Self::closed`] opens it to them.
pub struct Lease {
    /// The [`ConsoleAllocator`] box, with a reference on it until the close.
    owner: Option<usize>,
    natives: Arc<NativeAllocators>,
    index: usize,
    native: AllocatorRef,
    recording: u64,
}

impl Lease {
    /// The native allocator, borrowed without a reference.
    pub fn native(&self) -> AllocatorRef {
        self.native
    }

    /// The recording's number on its console allocator, from 1.
    pub fn recording(&self) -> u64 {
        self.recording
    }

    /// The order of the engine queues the recording goes to.
    pub(super) fn engine(&self) -> &EngineTimeline {
        self.natives.engine()
    }

    /// The list closed its `lists` native lists (one, and one per cut) with
    /// `work` draws, dispatches and copies.
    pub fn closed(&mut self, lists: u32, work: u32) {
        self.natives.shares().closed(self.index, lists, work);
        self.let_go();
    }

    /// The end of the recording on the title's allocator.
    fn let_go(&mut self) {
        if let Some(owner) = self.owner.take() {
            // SAFETY: the box that made this lease, kept by its reference.
            unsafe { &*(owner as *const ConsoleAllocator) }.open.fetch_sub(1, Ordering::Release);
            object::release_boxed::<ConsoleAllocator>(owner as This);
        }
    }

    /// The list runs again every frame: its commands stay for good.
    pub fn keep(&self) {
        self.natives.shares().keep(self.index);
    }

    /// The recording was submitted on engine queue `clock` at `value`.
    pub fn submitted(self, clock: usize, value: u64) {
        self.natives.shares().submitted(self.index, clock, value);
    }

    /// The recording is gone without a submission.
    pub fn given_up(self) {
        self.natives.shares().given_up(self.index);
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        self.let_go();
    }
}

// `release_boxed` forms the box from the header's address.
const _: () = assert!(std::mem::offset_of!(ConsoleAllocator, object) == 0);

impl ConsoleAllocator {
    /// The console type the title created this allocator with.
    pub fn list_type(&self) -> u32 {
        self.list_type
    }

    /// A native allocator for one list's recording. The error names a stop.
    pub fn lease(&self) -> std::result::Result<Lease, &'static str> {
        let (index, native) = self.natives.lease()?;
        self.open.fetch_add(1, Ordering::Relaxed);
        let this = self as *const Self;
        object::add_ref(this.cast());
        let recording = self.recordings.fetch_add(1, Ordering::Relaxed) + 1;
        Ok(Lease { owner: Some(this as usize), natives: Arc::clone(&self.natives), index, native, recording })
    }

    /// Copies `bytes` (aligned to `align`) into this allocator's upload data
    /// and answers its GPU address, valid until the engine's next `Reset` of
    /// this allocator ([`crate::console::allocator_data`]).
    pub fn place(&self, bytes: &[u8], align: u64) -> std::result::Result<u64, &'static str> {
        self.data.lock().unwrap_or_else(PoisonError::into_inner).place(bytes, align)
    }

    /// Before a batch of builds of `recording` ([`Lease::recording`]) on
    /// `list`: when it took enough outputs or scratch, it writes its own again
    /// from here on, after a barrier that waits for the builds that used them.
    /// The caller's decode outputs are back in `UNORDERED_ACCESS`
    /// (`Decoder::finish`): that transition waited for the builds reading them.
    pub fn start_again(&self, recording: u64, list: &ID3D12GraphicsCommandList4) {
        if !self.data.lock().unwrap_or_else(PoisonError::into_inner).start_again(recording) {
            return;
        }
        // Every UAV access, as the title's own barrier when its scratch is full.
        let all = D3D12_RESOURCE_BARRIER { Type: D3D12_RESOURCE_BARRIER_TYPE_UAV, ..Default::default() };
        // SAFETY: a list open for recording; a barrier that names no resource.
        unsafe { list.ResourceBarrier(&[all]) };
    }

    /// Reserves `len` bytes of GPU-only output (default heap, UAV) aligned to
    /// `align` for `recording`, valid until it starts again
    /// ([`Self::start_again`]) or the engine's next `Reset` of this allocator
    /// ([`crate::console::allocator_data`], "GPU-written outputs").
    pub fn reserve(
        &self,
        recording: u64,
        len: u64,
        align: u64,
    ) -> std::result::Result<crate::console::allocator_data::Reserved, &'static str> {
        let mut data = self.data.lock().unwrap_or_else(PoisonError::into_inner);
        data.records(recording);
        data.reserve(len, align)
    }

    /// Reserves `len` bytes of build scratch (default heap, UAV, never a
    /// decode-output block) aligned to `align`, valid as [`Self::reserve`]'s.
    pub fn reserve_scratch(
        &self,
        recording: u64,
        len: u64,
        align: u64,
    ) -> std::result::Result<crate::console::allocator_data::Reserved, &'static str> {
        let mut data = self.data.lock().unwrap_or_else(PoisonError::into_inner);
        data.records(recording);
        data.reserve_scratch(len, align)
    }

    /// One indirect-argument record under one lock: `tail` in upload data
    /// (the record's constant words, copy source; the same words are placed
    /// once per `Reset`, [`AllocatorData::place_same`]) and `len` bytes of
    /// argument output aligned to `align` (copy destination, then the
    /// `ExecuteIndirect` arguments); both valid until the engine's next
    /// `Reset` of this allocator.
    pub fn argument_record(
        &self,
        tail: &[u8; crate::console::allocator_data::SAME_BYTES],
        len: u64,
        align: u64,
    ) -> std::result::Result<
        (crate::console::allocator_data::Located, crate::console::allocator_data::Reserved),
        &'static str,
    > {
        let mut data = self.data.lock().unwrap_or_else(PoisonError::into_inner);
        let source = data.place_same(tail, 4)?;
        let record = data.reserve_arguments(len, align)?;
        Ok((source, record))
    }

    /// The bytes of upload data this allocator holds.
    pub fn data_committed(&self) -> u64 {
        self.data.lock().unwrap_or_else(PoisonError::into_inner).committed()
    }
}

/// `Release`: the boxed release (the final one frees the box).
extern "system" fn release(this: This) -> u32 {
    object::release_boxed::<ConsoleAllocator>(this)
}

/// The one table every console allocator answers with.
pub static TABLE: Table<ALLOCATOR_SLOTS> = Table(console_table());

const fn console_table() -> [*const (); ALLOCATOR_SLOTS] {
    let mut table = object::missing_table::<{ object::console_slots::ALLOCATOR }, ALLOCATOR_SLOTS>();
    table[0] = query_interface as *const ();
    table[slot::RELEASE / 8] = release as *const ();
    table[slot::RESET / 8] = reset as *const ();
    table[slot::SET_CALLBACK_X / 8] = set_allocator_callback_x as *const ();
    table
}

/// The native allocators behind the title's, per type; one set per device.
#[derive(Clone)]
pub struct Natives {
    direct: Arc<NativeAllocators>,
    compute: Arc<NativeAllocators>,
}

impl Natives {
    /// None is made yet.
    pub fn new(device: &ID3D12Device, clocks: &Arc<EngineClocks>) -> Self {
        let of = |list_type| Arc::new(NativeAllocators::new(device, clocks, list_type).expect("a type of the title"));
        Self { direct: of(0), compute: of(2) }
    }
}

/// Creates one console allocator of the title's `list_type` (`0` direct, `2`
/// compute), with one reference, and enters it in `live`; its lists record on
/// `natives` and its data blocks are placed by `memory`. Another type is the
/// named `allocator-type`.
pub fn create(natives: &Natives, memory: &Arc<Memory>, live: &Arc<Registry>, list_type: u32) -> Result<*mut ConsoleAllocator> {
    let natives = match list_type {
        0 => Arc::clone(&natives.direct),
        2 => Arc::clone(&natives.compute),
        _ => {
            return Err(Error::Unsupported { step: Step::AllocatorCreation, shape: "allocator-type" })
        }
    };
    let console = ConsoleAllocator {
        object: Object::new(&TABLE),
        natives,
        live: Arc::clone(live),
        open: AtomicU32::new(0),
        recordings: AtomicU64::new(0),
        list_type,
        data: crate::locks::TimedMutex::new(&crate::locks::CONSOLE_ALLOCATOR_DATA, AllocatorData::new(Arc::clone(memory))),
    };
    let handle: This = object::boxed(console);
    live.enter(handle as usize, list_type);
    object::add_ref(handle);
    Ok(handle.cast_mut().cast())
}

/// The console allocator `this` names, or `None` for a null pointer or an
/// object that does not answer with this table.
pub fn console_allocator(this: This) -> Option<&'static ConsoleAllocator> {
    if this.is_null() {
        return None;
    }
    // SAFETY: a live object's first word is its table pointer.
    let table = unsafe { *this.cast::<*const *const ()>() };
    if table != TABLE.0.as_ptr() {
        return None;
    }
    // SAFETY: this table is only published by `create`'s box, which lives
    // until its final release.
    unsafe { this.cast::<ConsoleAllocator>().as_ref() }
}

/// A shape this object does not port: the central named stop.
#[cold]
#[inline(never)]
#[track_caller]
fn stop(shape: &'static str) -> ! {
    enginehook_contract::refusal::stop("console/allocator", enginehook_contract::refusal::Refusal::new(shape))
}

/// [`stop`] with the context that explains it.
#[cold]
#[inline(never)]
#[track_caller]
fn stop_with(shape: &'static str, fields: &[enginehook_contract::refusal::Field<'_>]) -> ! {
    enginehook_contract::refusal::stop_with(
        "console/allocator",
        enginehook_contract::refusal::Refusal::new(shape),
        fields,
    )
}

/// `IUnknown::QueryInterface`: serves the allocator and `IUnknown`.
extern "system" fn query_interface(this: This, iid: *const Iid, out: *mut This) -> HRESULT {
    object::query(this, iid, object::is(iid, &ALLOCATOR_IIDS).then_some(this), out)
}

extern "system" fn reset(this: This) -> HRESULT {
    match reset_body(this) {
        Ok(()) => S_OK,
        Err(shape) => stop_with(shape, &[("this", enginehook_contract::refusal::hex(this as u64))]),
    }
}

/// [`reset`]'s body, safe for a test.
pub(crate) fn reset_body(this: This) -> std::result::Result<(), &'static str> {
    let Some(allocator) = console_allocator(this) else {
        return Err("console-allocator");
    };
    if allocator.open.load(Ordering::Acquire) != 0 {
        return Err("allocator-reset");
    }
    // The engine's fence passed every list recorded on this allocator: their
    // upload data is free again.
    allocator.data.lock().unwrap_or_else(PoisonError::into_inner).rewind();
    Ok(())
}

/// `SetAllocatorCallbackX(callback, context)` (`+0x48`): the title's
/// command-memory provider. A PC allocator allocates its own command memory,
/// so the provider is never called and nothing is recorded (see the module
/// contract). A null `this` is `console-allocator`.
extern "system" fn set_allocator_callback_x(this: This, _callback: *const c_void, _context: u64) {
    if console_allocator(this).is_none() {
        stop("console-allocator");
    }
}

#[cfg(test)]
#[path = "allocator_tests.rs"]
mod tests;
