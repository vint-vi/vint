//! The console fence: the title's `ID3D12Fence` object, answered from the
//! clock of the queue that signals it ([`clock`]).
//!
//! `CreateFence(0, 1, IID, &out)` through device `+0x120`; the queue
//! `+0x80 Signal` takes the fence. Of the fence's own methods the title calls
//! `+0x40 GetCompletedValue`; `+0x48 SetEventOnCompletion` and `+0x50 Signal`
//! have no user and stop by name with the other unported slots.
//!
//! - **Object**: one [`ConsoleFence`]: the [`Object`] base over the signalled
//!   values. No `ID3D12Fence` of its own.
//! - **Allocation**: the fence box, held by the title; the queue does not own a
//!   reference.
//! - **Completion**: the queue's clock reaching the value it had promised when
//!   the title signalled.
//! - **Retirement**: COM refcount only; slot `0x10` is the boxed release.
//! - **Failure**: a null/foreign fence is the named `console-fence`; a value
//!   that does not rise or fit `title-fence-value`; a second queue
//!   `title-fence-queue`. It never synthesises a completed value.

use windows::Win32::Graphics::Direct3D12::ID3D12Device;

use enginehook_core::point::QueueId;

use crate::console::queue::EngineTimeline;
use crate::error::{Error, Result, Step};
use crate::object::{self, Iid, Object, Table, This, HRESULT};

mod clock;
pub use clock::COUNTERS;
pub(crate) use clock::ClockEnd;

pub const FENCE_IID: Iid = object::guid(
    0x0a753dcf,
    0xc4d8,
    0x4b91,
    [0xad, 0xf6, 0xbe, 0x5a, 0x60, 0xd9, 0x5a, 0x76],
);

/// The interfaces this object serves: the fence only.
pub const FENCE_IIDS: [Iid; 1] = [FENCE_IID];

pub mod slot {
    /// `IUnknown::Release`.
    pub const RELEASE: usize = 0x10;
    /// `GetCompletedValue()`.
    pub const GET_COMPLETED_VALUE: usize = 0x40;
}

/// The table length: the ported slots end at `0x40`. Every slot through `0x78`
/// is present so any other call reaches a named unported stop instead of
/// reading past the table.
const FENCE_SLOTS: usize = 0x80 / 8;

/// The table index of the byte `offset`.
const fn at(offset: usize) -> usize {
    offset / 8
}

/// The names a fence refusal carries, as the census prints them.
pub const REFUSALS: [&str; 3] = ["console-fence", clock::VALUE, clock::QUEUE];

/// The console fence object the title holds.
#[repr(C)]
pub struct ConsoleFence {
    object: Object,
    clock: clock::Clocked,
}

// The object base must be the box's first field: `release_boxed` forms the box
// from the header's address, and `fence_ref` reads the table word at zero.
const _: () = assert!(std::mem::offset_of!(ConsoleFence, object) == 0);

/// The one table every console fence answers with: the object methods the
/// title may call, and the base's `E_NOTIMPL` for the rest.
pub static TABLE: Table<FENCE_SLOTS> = Table(console_table());

const fn console_table() -> [*const (); FENCE_SLOTS] {
    let mut table = object::missing_table::<0, FENCE_SLOTS>();
    table[0] = query_interface as *const ();
    table[at(slot::RELEASE)] = object::release_boxed::<ConsoleFence> as *const ();
    table[at(slot::GET_COMPLETED_VALUE)] = get_completed_value as *const ();
    table
}

/// A named stop through the central path: the line is written and flushed,
/// a test reads it through `catch_unwind`, the product aborts.
#[cold]
#[inline(never)]
#[track_caller]
fn stop(shape: &'static str) -> ! {
    enginehook_contract::refusal::stop("console/fence", enginehook_contract::refusal::Refusal::new(shape))
}

/// The fence behind `this`, or `None` when the pointer is null or not this
/// object's table. A foreign `ID3D12Fence` is never read as this wrapper.
pub(crate) fn fence_ref(this: This) -> Option<&'static ConsoleFence> {
    if this.is_null() {
        return None;
    }
    // SAFETY: the first word of every object base is its table pointer; the
    // comparison is against the one static table, so a foreign pointer is
    // rejected before any field is read.
    let table = unsafe { *(this as *const *const *const ()) };
    if table != TABLE.0.as_ptr() {
        return None;
    }
    unsafe { this.cast::<ConsoleFence>().as_ref() }
}

/// Creates the one console fence, starting at `initial` ([`create_shape`]: 0).
pub fn create(device: &ID3D12Device, initial: u64) -> Result<*mut ConsoleFence> {
    create_shape(initial, 1)?;
    let fence = ConsoleFence { object: Object::new(&TABLE), clock: clock::Clocked::new(device) };
    let handle: This = object::boxed(fence);
    object::add_ref(handle);
    Ok(handle.cast_mut().cast::<ConsoleFence>())
}

/// The documented `0x120 CreateFence` arguments: initial 0 and flags 1. A
/// different value is a named refusal; the slot does not create a fence with
/// another meaning.
pub fn create_shape(initial: u64, flags: u32) -> Result<()> {
    if initial != 0 {
        return Err(Error::Unsupported {
            step: Step::FenceCreation,
            shape: "fence-initial",
        });
    }
    if flags != 1 {
        return Err(Error::Unsupported {
            step: Step::FenceCreation,
            shape: "fence-flags",
        });
    }
    Ok(())
}

/// The title's `Signal(fence, value)` on `queue`, behind all the queue was
/// given. A null or foreign fence is `console-fence`.
pub(crate) fn signalled_on(fence: This, queues: &EngineTimeline, queue: QueueId, value: u64) -> Result<()> {
    let fence = fence_ref(fence).ok_or(Error::Unsupported { step: Step::FenceSignal, shape: "console-fence" })?;
    fence.clock.signal(value, queues.end_of(queue)?)
}

/// The bits of a fence value the title compares: the engine masks the value to
/// 56 bits (`bzhi rdx, rdx, 56`) and the wait compares `completed - value` on
/// bit 55; the top byte of the engine's token is the queue index, never part of
/// the value. Below them `>=` is that compare.
pub const VALUE_BITS: u32 = 56;

/// How a CPU wait ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Waited {
    /// The completed value had already reached the value: no wait.
    Complete,
    /// The thread was blocked until the value completed.
    Blocked,
}

/// Why a CPU wait stops by name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WaitStop {
    /// A null or foreign fence: `console-fence`.
    Foreign,
    /// The device was removed (completed `UINT64_MAX`), with the device's
    /// `GetDeviceRemovedReason` (0 when the reason itself is unreadable).
    Removed { reason: i32 },
    /// The blocking `SetEventOnCompletion(value, NULL)` failed.
    Event { hr: i32 },
    /// The blocking wait returned before the value completed.
    Early { completed: u64 },
}

impl WaitStop {
    /// The refusal name the stop line carries.
    pub const fn name(self) -> &'static str {
        match self {
            WaitStop::Foreign => "console-fence",
            WaitStop::Removed { .. } => "fence-wait-device-removed",
            WaitStop::Event { .. } => "fence-wait-event",
            WaitStop::Early { .. } => "fence-wait-early",
        }
    }
}

/// The CPU waits on the console fence until `value` completes, blocked and not
/// spinning. `value` is the title's masked 56-bit value.
pub fn wait_cpu(this: This, value: u64) -> core::result::Result<Waited, WaitStop> {
    let clock = &fence_ref(this).ok_or(WaitStop::Foreign)?.clock;
    clock.wait(value).map_err(|stop| match stop {
        WaitStop::Removed { .. } => WaitStop::Removed { reason: clock.removal() },
        other => other,
    })
}

/// `IUnknown::QueryInterface`: serves the fence and `IUnknown`.
extern "system" fn query_interface(this: This, iid: *const Iid, out: *mut This) -> HRESULT {
    object::query(this, iid, object::is(iid, &FENCE_IIDS).then_some(this), out)
}

/// `GetCompletedValue()`: the highest value reached. A removed device answers
/// the host's `UINT64_MAX`; it is never replaced by a value a wait could pass.
extern "system" fn get_completed_value(this: This) -> u64 {
    let Some(fence) = fence_ref(this) else {
        stop("console-fence");
    };
    fence.clock.completed()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(offset: usize) -> *const () {
        TABLE.0[offset / 8]
    }

    #[test]
    fn the_fence_iid_is_the_titles_bytes() {
        assert_eq!(
            FENCE_IID,
            [
                0xcf, 0x3d, 0x75, 0x0a, 0xd8, 0xc4, 0x91, 0x4b, 0xad, 0xf6, 0xbe, 0x5a, 0x60, 0xd9,
                0x5a, 0x76
            ]
        );
        assert_eq!(
            object::guid_text(&FENCE_IID),
            "0a753dcf-c4d8-4b91-adf6-be5a60d95a76"
        );
    }

    #[test]
    fn the_fence_table_is_the_confirmed_layout() {
        assert_eq!(object::slots(&TABLE), FENCE_SLOTS);
        assert_eq!(slot::GET_COMPLETED_VALUE, 0x40);
        assert_eq!(
            entry(slot::GET_COMPLETED_VALUE),
            get_completed_value as *const ()
        );
        // Without a user: the base's named unported stop.
        let unported = object::missing_table::<0, FENCE_SLOTS>();
        assert_eq!([entry(0x48), entry(0x50)], [unported[at(0x48)], unported[at(0x50)]]);
        assert_eq!(
            entry(slot::RELEASE),
            object::release_boxed::<ConsoleFence> as *const ()
        );
    }

    #[test]
    fn query_interface_serves_the_fence_and_iunknown_only() {
        let foreign = object::guid(0, 1, 2, [3; 8]);
        let mut out: This = std::ptr::null();
        // `query_interface` is `extern "system"`: a stop cannot unwind out of
        // it, so the test drives the `object::query` it calls.
        assert!(!object::is(&foreign, &FENCE_IIDS));
        let text = object::stop_text(|| object::query(std::ptr::null(), &foreign, None, &mut out));
        assert!(text.contains("object-interface-unported"), "{text}");
        assert!(out.is_null());
        assert!(object::is(&FENCE_IID, &FENCE_IIDS));
        assert!(object::is(&object::IUNKNOWN, &FENCE_IIDS));
    }

    #[test]
    fn a_foreign_or_null_pointer_is_not_the_console_fence() {
        assert!(fence_ref(std::ptr::null()).is_none());
        static FOREIGN: Table<3> = Table(object::missing_table::<0, 3>());
        let foreign: This = Box::into_raw(Box::new(Object::new(&FOREIGN))).cast();
        assert!(fence_ref(foreign).is_none());
        drop(unsafe { Box::from_raw(foreign as *mut Object) });
    }

    #[test]
    fn a_wait_on_a_foreign_or_null_fence_is_refused() {
        assert_eq!(wait_cpu(std::ptr::null(), 1), Err(WaitStop::Foreign));
        static FOREIGN: Table<3> = Table(object::missing_table::<0, 3>());
        let foreign: This = Box::into_raw(Box::new(Object::new(&FOREIGN))).cast();
        assert_eq!(wait_cpu(foreign, 1), Err(WaitStop::Foreign));
        drop(unsafe { Box::from_raw(foreign as *mut Object) });
    }

    #[test]
    fn the_create_shape_is_the_confirmed_arguments() {
        assert!(create_shape(0, 1).is_ok());
        assert_eq!(
            match create_shape(1, 1).unwrap_err() {
                Error::Unsupported { shape, .. } => shape,
                other => panic!("unexpected {other:?}"),
            },
            "fence-initial"
        );
        assert_eq!(
            match create_shape(0, 0).unwrap_err() {
                Error::Unsupported { shape, .. } => shape,
                other => panic!("unexpected {other:?}"),
            },
            "fence-flags"
        );
    }
}
