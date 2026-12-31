//! The two hooks of the title's DirectStorage use.
//!
//! - **`create/dstorage-factory`** (the engine's only call of `DStorageGetFactory`):
//!   redirected to [`factory_get`], which hands the engine the console-ABI factory of
//!   [`com`](super::com). The import itself stays unbound.
//! - **`content/dstorage-read`**: the seven calls of an engine function and the one call of
//!   the streaming device's locked page-list read (the compressed-range fiDevice read). The
//!   caller knows the destination kind (site field `destination`):
//!   - `cpu`: [`read_cpu`] / [`read_cpu_device`] / [`read_cpu_header`] /
//!     [`read_cpu_pages`] mark the thread and run the
//!     engine's own function, whose request builder enqueues on our queue; the
//!     queue serves a request only under that mark;
//!   - `texture`: [`read_texture`] stops with
//!     `dstorage-texture-destination-unported`: unreachable once the
//!     texture-stream seam ([`block`](crate::dstorage::textures::block)) replaces their block.

use std::cell::Cell;
use std::ffi::c_void;
use std::sync::atomic::{AtomicUsize, Ordering};

use enginehook_contract::refusal::{Field, Refusal, Value, hex};
use enginehook_telemetry::count;

use super::com;
use crate::dstorage::piece_store::pieces;
use crate::dstorage::{SEAM_FACTORY, SEAM_READ, refuse_with};

pub const TEXTURE_DESTINATION_UNPORTED: Refusal = Refusal::new("dstorage-texture-destination-unported");
const FACTORY_IID: Refusal = Refusal::new("dstorage-factory-iid");
const READ_UNRESOLVED: Refusal = Refusal::new("dstorage-read-unresolved");

/// Redirect of `call DStorageGetFactory(iid, out)`.
pub extern "system" fn factory_get(iid: *const com::Guid, out: *mut *mut c_void) -> i32 {
    // SAFETY: the engine passes its IID.
    if iid.is_null() || out.is_null() || unsafe { *iid } != com::FACTORY_X2 {
        // SAFETY: read only when non-null: the engine's 16-byte IID.
        let shown = if iid.is_null() { "null".to_owned() } else { format!("{:?}", unsafe { *iid }) };
        refuse_with(
            SEAM_FACTORY,
            FACTORY_IID,
            &[("iid", Value::Show(&shown)), ("iid_ptr", hex(iid as u64)), ("out", hex(out as u64))],
        );
    }
    // SAFETY: the engine's out pointer.
    unsafe { out.write(com::factory()) };
    com::S_OK
}

// ------------------------------------------------------------ read hooks

thread_local! {
    /// Depth of `cpu` call sites on this thread.
    static CPU_SITE: Cell<u32> = const { Cell::new(0) };
}

/// Whether the current thread is inside a `cpu` call site.
pub(super) fn cpu_destination() -> bool {
    CPU_SITE.with(|depth| depth.get() > 0)
}

/// Runs `body` as a `cpu` call site (tests and [`read_cpu`]).
pub(crate) fn as_cpu_site<R>(body: impl FnOnce() -> R) -> R {
    struct Leave;
    impl Drop for Leave {
        fn drop(&mut self) {
            CPU_SITE.with(|depth| depth.set(depth.get() - 1));
        }
    }
    CPU_SITE.with(|depth| depth.set(depth.get() + 1));
    let _leave = Leave;
    body()
}

/// Address of the engine's function, decoded from the verified rows before any
/// byte is patched.
static SUBMIT: AtomicUsize = AtomicUsize::new(0);

pub(super) fn set_submit(address: usize) {
    SUBMIT.store(address, Ordering::Release);
}

pub(super) fn submit_address() -> usize {
    SUBMIT.load(Ordering::Acquire)
}

type Submit = extern "system" fn(usize, u64, usize, u64, u64) -> usize;

/// A `cpu` call site.
pub extern "system" fn read_cpu(stream: usize, offset: u64, destination: usize, destination_offset: u64, length: u64) -> usize {
    count!(super::CPU_SITE_CALLS);
    let submit = SUBMIT.load(Ordering::Acquire);
    if submit == 0 {
        unresolved("queue-submit", &[("stream", hex(stream as u64)), ("offset", hex(offset)), ("destination", hex(destination as u64)), ("length", Value::U(length))]);
    }
    // SAFETY: the engine function inside the mapped image, decoded from the
    // verified call; its five-argument ABI.
    let original = unsafe { std::mem::transmute::<usize, Submit>(submit) };
    as_cpu_site(|| original(stream, offset, destination, destination_offset, length))
}

/// Address of the engine's locked page-list read the compressed-range fiDevice
/// read's only enqueue, decoded from its row.
static DEVICE_READ: AtomicUsize = AtomicUsize::new(0);

pub(super) fn set_device_read(address: usize) {
    DEVICE_READ.store(address, Ordering::Release);
}

/// The arguments pass through whole (8-byte slots).
type DeviceRead = extern "system" fn(usize, usize, usize, usize, usize, usize) -> usize;

// VINT, 2026-12-30. This measures the entire wrapped call. The lock
// acquisition inside the game is not visible at this interface.
#[inline]
fn measured_read(_site: u8, _offset: usize, _size: usize, body: impl FnOnce() -> usize) -> usize {
    #[cfg(feature = "telemetry")]
    let entered = enginehook_telemetry::stamp();
    let value = body();
    #[cfg(feature = "telemetry")]
    {
        use enginehook_telemetry::reload::{self, Event, Op};
        reload::record(Event {
            extra: _site, what: _offset as u64, a: _size as u64,
            d: enginehook_telemetry::stamp().saturating_sub(entered),
            ..Event::new(Op::ReadScope)
        });
    }
    value
}

pub extern "system" fn read_cpu_device(file: usize, offset: usize, buffer: usize, size: usize, ranges: usize, flag: usize) -> usize {
    count!(super::CPU_SITE_CALLS);
    let read = DEVICE_READ.load(Ordering::Acquire);
    if read == 0 {
        unresolved("device-read", &[("file", hex(file as u64)), ("offset", hex(offset as u64)), ("buffer", hex(buffer as u64)), ("size", Value::U(size as u64))]);
    }
    // SAFETY: the engine function inside the mapped image, decoded from the
    // verified call; its six-argument ABI.
    let original = unsafe { std::mem::transmute::<usize, DeviceRead>(read) };
    measured_read(1, offset, size, || as_cpu_site(|| pieces::at_site(pieces::Site::Device, || original(file, offset, buffer, size, ranges, flag))))
}

static HEADER_READ: AtomicUsize = AtomicUsize::new(0);

pub(super) fn set_header_read(address: usize) {
    HEADER_READ.store(address, Ordering::Release);
}

/// 16 bytes from `file` at `offset` into `destination` (the owner's slot
/// `0x228`, size 16 fixed).
type HeaderRead = extern "system" fn(usize, usize, usize) -> usize;

pub extern "system" fn read_cpu_header(file: usize, offset: usize, destination: usize) -> usize {
    count!(super::CPU_SITE_CALLS);
    let read = HEADER_READ.load(Ordering::Acquire);
    if read == 0 {
        unresolved("header-read", &[("file", hex(file as u64)), ("offset", hex(offset as u64)), ("destination", hex(destination as u64))]);
    }
    // SAFETY: the engine function inside the mapped image, decoded from the
    // verified call; its three-argument ABI.
    let original = unsafe { std::mem::transmute::<usize, HeaderRead>(read) };
    as_cpu_site(|| original(file, offset, destination))
}

/// Address of the engine's page-list read the streamer batch's page-list arm,
/// decoded from its row.
static PAGE_READ: AtomicUsize = AtomicUsize::new(0);

pub(super) fn set_page_read(address: usize) {
    PAGE_READ.store(address, Ordering::Release);
}

/// Six 8-byte slots pass through.
pub extern "system" fn read_cpu_pages(file: usize, offset: usize, size: usize, pages: usize, ranges: usize, kind: usize) -> usize {
    count!(super::CPU_SITE_CALLS);
    let read = PAGE_READ.load(Ordering::Acquire);
    if read == 0 {
        unresolved("page-read", &[("file", hex(file as u64)), ("offset", hex(offset as u64)), ("size", Value::U(size as u64)), ("kind", hex(kind as u64))]);
    }
    // SAFETY: the engine function inside the mapped image, decoded from the
    // verified call; its six-argument ABI.
    let original = unsafe { std::mem::transmute::<usize, DeviceRead>(read) };
    measured_read(2, offset, size, || as_cpu_site(|| pieces::at_site(pieces::Site::Pages, || original(file, offset, size, pages, ranges, kind))))
}

/// A `texture` call site. The texture-stream seam replaces that block completion whole
/// ([`crate::dstorage::textures::block::block`] issues the reads itself), so these calls are
/// unreachable: reaching one is a stop.
pub extern "system" fn read_texture(stream: usize, offset: u64, destination: usize, destination_offset: u64, length: u64) -> usize {
    refuse_with(
        SEAM_READ,
        TEXTURE_DESTINATION_UNPORTED,
        &[
            ("stream", hex(stream as u64)),
            ("offset", hex(offset)),
            ("destination", hex(destination as u64)),
            ("destination_offset", hex(destination_offset)),
            ("length", Value::U(length)),
        ],
    )
}

/// [`READ_UNRESOLVED`]: a `cpu` call site ran before its engine function
/// was decoded from the site table (install order).
#[cold]
#[inline(never)]
#[track_caller]
fn unresolved(site: &'static str, fields: &[Field<'_>]) -> ! {
    let mut all = Vec::with_capacity(fields.len() + 1);
    all.push(("site", Value::Name(site)));
    all.extend_from_slice(fields);
    refuse_with(SEAM_READ, READ_UNRESOLVED, &all)
}
