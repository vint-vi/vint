//! The instance list of a map object on the card, sent again before a fire
//! draw reads it.
//!
//! The load makes one GPU-only buffer from the list and never again; on the console both are the
//! same memory, so an instance the title moves later is seen by the fire shaders. Here the
//! title's own mark of a moved instance and its hide shift (on the calls that shift an instance)
//! set one bit per object, and the one place that hands the buffer to shaders sends the list if
//! the bit is set. Objects without such a fire cost one bit; there is no copy per frame.

mod install;
#[cfg(test)]
mod tests;

use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

use enginehook_contract::plan::Purpose;
use enginehook_contract::refusal::{Field, Refusal, hex, stop_with};
use enginehook_core::resources::Dst;
use enginehook_telemetry::count;

use crate::buffer::record::off;
use crate::device;

pub use install::{audit, install, install_table};

/// Seam of the refresh.
pub const SEAM: &str = "submit/map-instance-refresh";

enginehook_telemetry::counters! {
    pub MOVED = "submit/map-instance-refresh/marks-moved";
    pub SHIFTED = "submit/map-instance-refresh/marks-hidden-or-shown";
    pub FIRES = "submit/map-instance-refresh/fire-draws";
    pub SENT = "submit/map-instance-refresh/lists-sent";
}

/// A marked object is not an element of the title's object pool.
pub const OUTSIDE_POOL: Refusal = Refusal::new("map-instances-object-outside-pool");
/// The list and its buffer differ in length: an instance was added after the load.
pub const LENGTH: Refusal = Refusal::new("map-instances-list-length");
/// The buffer's record names no GPU-only buffer of the book.
pub const UNKNOWN_BUFFER: Refusal = Refusal::new("map-instances-unknown-buffer");
const DEVICE_MISSING: Refusal = Refusal::new("map-instances-device-missing");

/// Bytes of one instance.
const INSTANCE: usize = 64;
/// The title's handle has 17 bits of index, the last value meaning "none".
const OBJECTS: usize = 0x1_FFFF;

/// Fire node: handle of its object; element count of its own instance fires.
const NODE_OBJECT: usize = 0x270;
const NODE_FIRES: usize = 0x238;
/// Object: the object it is an instance of (hidden and shown with it); its list data.
const OBJECT_PARENT: usize = 0x80;
const OBJECT_LIST: usize = 0x110;
/// Object: what kind of entity it is (0Ch: a map object with a list, the only
/// kind in the pool); two flags of how it and its parent hang together.
const OBJECT_KIND: usize = 0x30;
const OBJECT_FLAGS: usize = 0x94;
/// The object stands for instances of its parent's list.
const FLAG_STANDS: u8 = 1;
/// Instances of the object's list have objects that stand for them.
const FLAG_STOOD_FOR: u8 = 2;
/// List data: for each part of the object the number of its instance in the
/// parent's list (`i16`, below 0: none), and how many parts.
const LIST_PLACES: usize = 0x80;
const LIST_PARTS: usize = 0x88;
/// List data: instances, their number, the holder of the card's buffer record.
const LIST_INSTANCES: usize = 0x90;
const LIST_COUNT: usize = 0x98;
const LIST_BUFFER: usize = 0x158;

/// The engine functions and the pool pointer's address, set by `install`.
static MARK: AtomicUsize = AtomicUsize::new(0);
static SHIFT: AtomicUsize = AtomicUsize::new(0);
static DRAW: AtomicUsize = AtomicUsize::new(0);
static OBJECT: AtomicUsize = AtomicUsize::new(0);
static POOL: AtomicUsize = AtomicUsize::new(0);

/// One bit per object of the title's pool: its list changed since it was last
/// sent. An object that leaves keeps its bit at worst for the next one in its
/// place, which then sends its list once for nothing.
struct Marks([AtomicU32; OBJECTS.div_ceil(32)]);

static MARKS_SET: Marks = Marks::new();

impl Marks {
    const fn new() -> Self {
        Self([const { AtomicU32::new(0) }; OBJECTS.div_ceil(32)])
    }

    /// After the title's write of the instance.
    fn set(&self, object: usize) {
        self.0[object / 32].fetch_or(1 << (object % 32), Ordering::Release);
    }

    fn is_set(&self, object: usize) -> bool {
        self.0[object / 32].load(Ordering::Acquire) & 1 << (object % 32) != 0
    }

    /// Before the list is read: a write during the read sets it again.
    fn clear(&self, object: usize) {
        self.0[object / 32].fetch_and(!(1 << (object % 32)), Ordering::AcqRel);
    }
}

/// The title's object pool: first element and element size.
#[derive(Clone, Copy, Debug)]
struct Pool {
    first: usize,
    stride: usize,
}

impl Pool {
    /// The object's number, as the title's own mark computes it.
    fn number(self, object: usize) -> Option<usize> {
        let at = object.checked_sub(self.first)?;
        (self.stride != 0 && at.is_multiple_of(self.stride) && at / self.stride < OBJECTS).then(|| at / self.stride)
    }
}

/// Reads a field of the title's memory.
///
/// # Safety
/// `base + offset` is a live, readable `T`.
unsafe fn read<T: Copy>(base: usize, offset: usize) -> T {
    // SAFETY: by contract.
    unsafe { ((base + offset) as *const T).read_unaligned() }
}

/// One list to send: its bytes and the resource they go to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Plan {
    bytes: usize,
    len: usize,
    resource: usize,
}

/// The list of `object` and its buffer; `None` when it has no buffer, and the
/// fire draw binds none.
///
/// # Safety
/// `object` is a live object of the title.
unsafe fn plan(object: usize) -> Result<Option<Plan>, Refusal> {
    // SAFETY: by contract; the pointers are the ones the engine's own reader follows.
    unsafe {
        let list = read::<usize>(object, OBJECT_LIST);
        let holder = if list == 0 { 0 } else { read::<usize>(list, LIST_BUFFER) };
        let record = if holder == 0 { 0 } else { read::<usize>(holder, 0) };
        if record == 0 {
            return Ok(None);
        }
        let len = usize::from(read::<u16>(list, LIST_COUNT)) * INSTANCE;
        let held = read::<u32>(record, off::ELEM_SIZE) as usize * usize::from(read::<u16>(record, off::COUNT));
        if len != held || len == 0 {
            return Err(LENGTH);
        }
        Ok(Some(Plan { bytes: read(list, LIST_INSTANCES), len, resource: read(record, off::RESOURCE) }))
    }
}

/// Sends the list of `object` if it changed since it was last sent.
///
/// # Safety
/// `object` is a live object of the title.
unsafe fn refresh(marks: &Marks, pool: Pool, object: usize, send: impl FnOnce(Plan) -> Result<(), Refusal>) -> Result<(), Refusal> {
    // Only an object of the pool can carry a mark.
    let Some(number) = pool.number(object).filter(|&n| marks.is_set(n)) else { return Ok(()) };
    // SAFETY: by contract.
    let Some(plan) = (unsafe { plan(object) })? else { return Ok(()) };
    marks.clear(number);
    send(plan)
}

/// Uploads a list into its buffer. The copy runs on the upload queue; every
/// submission after it waits for it, none before it is waited for.
fn send(plan: Plan) -> Result<(), Refusal> {
    let owner = device::owner().ok_or(DEVICE_MISSING)?;
    let entry = owner.keys().entry(plan.resource).filter(|e| e.purpose == Some(Purpose::GpuOnly)).ok_or(UNKNOWN_BUFFER)?;
    // SAFETY: the title's live list, whose length the plan checked.
    let bytes = unsafe { std::slice::from_raw_parts(plan.bytes as *const u8, plan.len) };
    owner.book().upload(entry.key, bytes, Dst::Buffer { offset: 0 })?;
    count!(SENT, plan.len);
    Ok(())
}

/// The title's pool now.
fn pool() -> Pool {
    // SAFETY: `install` stored the address the title's own mark reads; the
    // pool is live whenever an object is.
    unsafe {
        let pool = read::<usize>(POOL.load(Ordering::Acquire), 0);
        Pool { first: read(pool, 0), stride: read::<u32>(pool, 8) as usize }
    }
}

/// Marks the list of `object` as changed; the stop's fields when it is not an
/// element of the pool.
///
/// # Safety
/// `object` is a live object of the title, of any kind.
unsafe fn changed(marks: &Marks, pool: Pool, object: usize) -> Result<(), [Field<'static>; 2]> {
    let Some(number) = pool.number(object) else {
        // SAFETY: by contract; every entity has its kind there.
        let kind = unsafe { read::<u8>(object, OBJECT_KIND) };
        return Err([("object", hex(object as u64)), ("kind", hex(u64::from(kind)))]);
    };
    marks.set(number);
    Ok(())
}

/// The object whose list the hide shift of part `part` of `object` changes, by
/// the title's own conditions; `None` when it changes nothing. The parent may
/// be an entity of any kind: only the flags say that it has such a list.
///
/// # Safety
/// `object` is a live object with a list, the shift's own argument.
unsafe fn shifted(object: usize, part: u32) -> Option<usize> {
    // SAFETY: by contract; the reads and their order are the shift's own.
    unsafe {
        let parent = read::<usize>(object, OBJECT_PARENT);
        if parent == 0 || read::<u8>(object, OBJECT_FLAGS) & FLAG_STANDS == 0 || read::<u8>(parent, OBJECT_FLAGS) & FLAG_STOOD_FOR == 0 {
            return None;
        }
        let list = read::<usize>(object, OBJECT_LIST);
        if part >= u32::from(read::<u16>(list, LIST_PARTS)) {
            return None;
        }
        (read::<i16>(read(list, LIST_PLACES), part as usize * 2) >= 0).then_some(parent)
    }
}

/// An instance of `object` was moved.
extern "system" fn mark(object: usize, instance: usize) -> usize {
    // SAFETY: the object whose list the title has just written.
    if let Err(fields) = unsafe { changed(&MARKS_SET, pool(), object) } {
        stop_with(SEAM, OUTSIDE_POOL, &fields);
    }
    count!(MOVED);
    // SAFETY: `install` stored the detoured function.
    let run = unsafe { std::mem::transmute::<usize, extern "system" fn(usize, usize) -> usize>(MARK.load(Ordering::Acquire)) };
    run(object, instance)
}

/// The instance of its parent that part `part` of `object` stands for is
/// hidden below the map or shown again. The conditions are read before the
/// call, as it reads them first; the mark follows its write.
extern "system" fn shift(object: usize, part: usize, down: usize) -> usize {
    // SAFETY: the shift's own arguments; it takes 32 bits of the part.
    let parent = unsafe { shifted(object, part as u32) };
    // SAFETY: `install` stored the detoured function.
    let run = unsafe { std::mem::transmute::<usize, extern "system" fn(usize, usize, usize) -> usize>(SHIFT.load(Ordering::Acquire)) };
    let result = run(object, part, down);
    if let Some(parent) = parent {
        // SAFETY: the object whose list the title has just written.
        if let Err(fields) = unsafe { changed(&MARKS_SET, pool(), parent) } {
            stop_with(SEAM, OUTSIDE_POOL, &fields);
        }
        count!(SHIFTED);
    }
    result
}

/// The call of an engine function: the fire draw data of `node` is built, with
/// its object's instance buffer when instances of it burn.
extern "system" fn draw(node: usize, data: usize) -> usize {
    // SAFETY: `install` stored the call's own target and the handle lookup
    // that target starts with; `node` is the live node it is called for.
    let (run, object) = unsafe {
        let object = std::mem::transmute::<usize, extern "system" fn(u32) -> usize>(OBJECT.load(Ordering::Acquire));
        let object = if read::<u32>(node, NODE_FIRES) != 0 { object(read(node, NODE_OBJECT)) } else { 0 };
        (std::mem::transmute::<usize, extern "system" fn(usize, usize) -> usize>(DRAW.load(Ordering::Acquire)), object)
    };
    if object != 0 {
        count!(FIRES);
        // SAFETY: the object the title reads next.
        if let Err(refusal) = unsafe { refresh(&MARKS_SET, pool(), object, send) } {
            stop_with(SEAM, refusal, &[("object", hex(object as u64)), ("node", hex(node as u64))]);
        }
    }
    run(node, data)
}
