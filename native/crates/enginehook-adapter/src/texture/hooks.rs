//! The functions the patched sites call, and the process-wide state they read.
//! Every refusal is a `STRICT STOP`; nothing
//! falls back.

use std::sync::atomic::{AtomicUsize, Ordering};

use enginehook_contract::refusal::{Refusal, stop};
use enginehook_telemetry::count;

use super::native::{self, Released};
use super::{
    DEVICE_MISSING, LAZY_CREATE_REACHED, NOT_INSTALLED, SEAM_RELEASE,
};
use crate::device;

/// The engine's own release, set by the detour.
pub static ORIGINAL_RELEASE: AtomicUsize = AtomicUsize::new(0);

/// `rcx` record, `rdx` request or null; `al = 1` on success.
pub extern "system" fn texture_create(rec: *mut u8, req: *const u8) -> u8 {
    count!(super::CREATE_REQUESTS);
    let outcome = (|| -> Result<(), Refusal> {
        let owner = device::owner().ok_or(DEVICE_MISSING)?;
        // SAFETY: the engine's create call: a record `descriptor_init` just
        // filled and its request (or null).
        unsafe { native::create(owner, rec, req) }
    })();
    match outcome {
        Ok(()) => {
            count!(super::CREATE_APPLIED);
            1
        }
        Err(refusal) => {
            count!(super::CREATE_REFUSED);
            stop_create(rec, req, refusal)
        }
    }
}

/// The create stop with the record's decoded fields, so the shape is named in
/// the log alone. Cold: read again only on the failure path.
/// The two title frames above the create funnel (`returns_to`, `caller`)
/// close the line: the code that asked for the texture.
#[cold]
#[inline(never)]
fn stop_create(rec: *mut u8, req: *const u8, refusal: Refusal) -> ! {
    use enginehook_contract::refusal::Value;
    if rec.is_null() {
        super::call_sites::stop_located(refusal, &[]);
    }
    // SAFETY: the engine's create call: the record is readable during the call.
    let r = unsafe { super::record::Record::read(rec) };
    // SAFETY: as above, the request when given.
    let q = (!req.is_null()).then(|| unsafe { super::record::Request::read(req) });
    let arm = super::decode::decide_arm(&r, q.as_ref());
    let arm = format!("{arm:?}");
    super::call_sites::stop_located(
        refusal,
        &[
            ("format", Value::U(u64::from(r.format))),
            ("view_format", Value::U(u64::from(r.view_format))),
            ("kind", Value::U(u64::from(r.kind))),
            ("width", Value::U(u64::from(r.width))),
            ("height", Value::U(u64::from(r.height))),
            ("depth_or_array", Value::U(u64::from(r.depth_or_array))),
            ("mips", Value::U(u64::from(r.mips))),
            ("msaa", Value::U(u64::from(r.msaa))),
            ("bind", Value::Hex(u64::from(r.bind))),
            ("flags", Value::Hex(u64::from(r.flags))),
            ("class", Value::Hex(u64::from(r.alloc_class()))),
            ("selector", Value::Hex(u64::from(r.selector))),
            ("arm", Value::Show(&arm)),
            ("src", Value::Hex(q.map_or(0, |q| q.src))),
            ("window", Value::Hex(q.map_or(0, |q| q.window))),
        ],
    )
}

/// Books the retirement, then runs the engine's own release (COM `Release` of
/// the engine's reference).
pub extern "system" fn texture_release(release_rec: *const u64) {
    count!(super::RELEASE_REQUESTS);
    let outcome = (|| -> Result<Released, Refusal> {
        let owner = device::owner().ok_or(DEVICE_MISSING)?;
        // The book reads every engine queue's newest value itself.
        // SAFETY: the engine's release call passes its release record.
        unsafe { native::release(owner, release_rec) }
    })();
    match outcome {
        Ok(Released::Booked) => count!(super::RELEASE_APPLIED),
        Ok(Released::Nothing) => count!(super::RELEASE_SKIPPED),
        Err(refusal) => {
            count!(super::RELEASE_REFUSED);
            stop(SEAM_RELEASE, refusal)
        }
    }
    let original = ORIGINAL_RELEASE.load(Ordering::Acquire);
    if original == 0 {
        stop(SEAM_RELEASE, NOT_INSTALLED);
    }
    // SAFETY: the detour stored the address of the displaced entry plus the
    // rest of the function: the engine's own release, same signature.
    unsafe {
        let engine_release: extern "system" fn(*const u64) = std::mem::transmute(original);
        engine_release(release_rec);
    }
}

/// The device-slot `+0x428` call of the lazy create: natively every texture
/// has `+0x20` at create, so reaching it is a stop.
pub extern "system" fn lazy_create_tripwire() -> ! {
    count!(super::LAZY_CREATE);
    super::call_sites::stop_located(LAZY_CREATE_REACHED, &[])
}

/// A call in one of the 12 CPU texel readers (the row names it): the engine
/// asks the CPU address of a texture it will read on the CPU
/// (`rcx = [rec+0x18]`, `rdx = [rec+0x20]`). For a native texture the call
/// answers 0 and the reader would skip in silence; no readback seam exists for
/// these readers yet: a named stop naming the texture.
pub extern "system" fn cpu_texel_reader_tripwire(source: u64, resource: u64) -> ! {
    count!(super::CPU_TEXEL_READER_REACHED);
    super::call_sites::stop_at_call(super::CPU_TEXEL_READER_UNPORTED, source, resource)
}

/// The call of the engine's page-out loop: console page addresses of a
/// texture. A named stop naming the texture.
pub extern "system" fn page_out_cpu_address_tripwire(source: u64, resource: u64) -> ! {
    count!(super::PAGE_OUT_CPU_ADDRESS_REACHED);
    super::call_sites::stop_at_call(super::PAGE_OUT_CPU_ADDRESS_UNPORTED, source, resource)
}

