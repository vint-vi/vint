//! The engine builds the record (or rebuilds `existing` in place) and queues it on
//! the page-in queue 0 with a tag-2 node `(id0, id1)`; the page-in pass (run only
//! when the console pool exists) later gives it memory through the create. There is
//! no such pool natively, so the queue is never drained and the record would never
//! get `+0x20`.
//!
//! The in-place rebuild (`existing`) is create_common's own arm for it: release
//! (book retirement), descriptor init, the native create (a new book entry). No
//! page-in node, no queue.

use std::sync::atomic::{AtomicUsize, Ordering};

use enginehook_contract::refusal::{Refusal, Value, stop_with};
use enginehook_seam::stack::{describe, title_callers};
use enginehook_telemetry::count;

use super::{DIRECT_KEY_NULL, DIRECT_NO_SRV, NOT_INSTALLED, SEAM_CREATE};

/// The bind bit for a shader-resource view. create_common builds the record's
/// descriptors only with it, the engine always: a shape without it is not
/// proven equivalent.
const BIND_SRV: u32 = 0x08;

static CREATE_COMMON: AtomicUsize = AtomicUsize::new(0);

pub(super) fn set_create_common(address: usize) {
    CREATE_COMMON.store(address, Ordering::Release);
}

type CreateCommon = extern "system" fn(u64, u64, u64, u64, u64, u64, u64, u64, u64, u64) -> u64;

/// The engine's arguments, as named hex fields for a stop.
#[derive(Clone, Copy)]
struct Args {
    id0: u32,
    id1: u32,
    key: *const u64,
    desc: *const u8,
    usage: u32,
    bind: u32,
    view: *const u8,
    owner: *const i32,
    existing: u64,
}

#[allow(clippy::too_many_arguments)]
pub extern "system" fn queued_arm_create(
    id0: u32,
    id1: u32,
    key: *const u64,
    desc: *const u8,
    usage: u32,
    bind: u32,
    view: *const u8,
    owner: *const i32,
    existing: u64,
) -> u64 {
    count!(super::DIRECT_REQUESTS);
    let args = Args { id0, id1, key, desc, usage, bind, view, owner, existing };
    let create = CREATE_COMMON.load(Ordering::Acquire);
    if create == 0 {
        refuse(NOT_INSTALLED, &args);
    }
    if bind & BIND_SRV == 0 {
        refuse(DIRECT_NO_SRV, &args);
    }
    // The engine reads `*key` only for a new record (`existing == 0`).
    let key_value = if existing != 0 {
        0
    } else if key.is_null() {
        refuse(DIRECT_KEY_NULL, &args)
    } else {
        // SAFETY: the engine's own argument: a stack slot it reads the same way.
        unsafe { key.read_unaligned() }
    };
    // SAFETY: the address of the engine's create_common, verified at install
    // (row field `create` and its prologue); its ten-argument signature.
    let engine: CreateCommon = unsafe { std::mem::transmute::<usize, CreateCommon>(create) };
    let rec = engine(
        key_value,
        desc as u64,
        1,
        u64::from(usage),
        0,
        u64::from(bind),
        0,
        view as u64,
        owner as u64,
        existing,
    );
    count!(super::DIRECT_APPLIED);
    rec
}

/// The stop with every argument and the 14-byte descriptor decoded, so the
/// texture is named in the log alone. Cold.
#[cold]
#[inline(never)]
fn refuse(refusal: Refusal, a: &Args) -> ! {
    count!(super::DIRECT_REFUSED);
    // SAFETY: the engine's descriptor argument (14 bytes) when non-null.
    let d = (!a.desc.is_null()).then(|| unsafe { a.desc.cast::<[u8; 14]>().read_unaligned() });
    let d16 = |o: usize| d.map_or(0, |d| u64::from(u16::from_le_bytes([d[o], d[o + 1]])));
    let d8 = |o: usize| d.map_or(0, |d| u64::from(d[o]));
    // SAFETY: an existing record is engine memory through +0x28.
    let existing_resource =
        // SAFETY: `existing` is not zero here: an existing record is engine memory through +0x28.
        if a.existing == 0 { 0 } else { unsafe { (a.existing as *const u8).add(0x20).cast::<u64>().read_unaligned() } };
    let [call, above] = title_callers();
    let show = |pc: usize| if pc == 0 { "-".to_owned() } else { describe(pc) };
    let (call, above) = (show(call), show(above));
    stop_with(
        SEAM_CREATE,
        refusal,
        &[
            ("id0", Value::Hex(u64::from(a.id0))),
            ("id1", Value::Hex(u64::from(a.id1))),
            ("key_at", Value::Hex(a.key as u64)),
            ("desc", Value::Hex(a.desc as u64)),
            ("width", Value::U(d16(0))),
            ("height", Value::U(d16(2))),
            ("depth_or_array", Value::U(d16(4))),
            ("kind", Value::U(d8(6))),
            ("format", Value::U(d8(7))),
            ("selector", Value::Hex(d8(8))),
            ("msaa", Value::U(d8(9))),
            ("mips", Value::U(d8(10))),
            ("usage", Value::U(u64::from(a.usage))),
            ("bind", Value::Hex(u64::from(a.bind))),
            ("view", Value::Hex(a.view as u64)),
            ("owner", Value::Hex(a.owner as u64)),
            ("existing", Value::Hex(a.existing)),
            ("resource", Value::Hex(existing_resource)),
            ("returns_to", Value::Show(&call)),
            ("caller", Value::Show(&above)),
        ],
    )
}
