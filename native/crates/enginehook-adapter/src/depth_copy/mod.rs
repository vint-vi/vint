//! The title's copy of a cached light map into the frame's map.
//!
//! Two engine functions, a direct one and its deferred twin, dispatch one 1:1
//! copy between two D16 depth targets. Each is called in one place, hooked here: the arguments
//! name the copy, the title's function runs unchanged, and the console list
//! records its dispatch as a native depth copy
//! (`enginehook_d3d12::console::list::depth_copy`).
//!
//! The size arguments are the source's. The target is larger when the title ran out of small
//! frame maps: that copy goes through one buffer, booked at the first of them.

mod install;
#[cfg(test)]
mod tests;

use std::ffi::c_void;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};

use enginehook_contract::plan::{BufferFlags, BufferPlan, Plan, Purpose};
use enginehook_contract::refusal::Refusal;
use enginehook_d3d12::console::list::depth_copy::{DepthCopy, THROUGH_BYTES, with};

pub use install::{audit, install, install_table};

/// Seam of the light-map copies.
pub const SEAM: &str = "texture/depth-copy";

/// A view or texture record without its native texture.
const UNBUILT: Refusal = Refusal::new("depth-copy-unbuilt");
/// A copy into a larger target before the device owner exists.
const NO_OWNER: Refusal = Refusal::new("depth-copy-no-device-owner");
/// A copy before the install stored the title's function.
const UNRESOLVED: Refusal = Refusal::new("depth-copy-unresolved");

/// The texture record of a view, and the record's native texture.
const VIEW_TEXTURE: usize = 8;
const TEXTURE_NATIVE: usize = 0x20;
/// The texture record's width and height, 16 bits each.
const TEXTURE_SIZE: usize = 0x38;

/// The engine functions (absolute), set by `install`.
static DIRECT: AtomicUsize = AtomicUsize::new(0);
static DEFERRED: AtomicUsize = AtomicUsize::new(0);

/// `(context, source view, target view, width, height, slices, masked, mask)`;
/// the deferred twin's context is a 32-bit index.
type Copy = extern "system" fn(u64, usize, usize, u32, u32, u32, u8, u8) -> u64;

/// The native texture behind a view, and its width and height.
///
/// # Safety
/// `view` is null or a live engine view of a live texture record.
unsafe fn native(view: usize) -> Option<(*mut c_void, [u16; 2])> {
    if view == 0 {
        return None;
    }
    // SAFETY: by contract.
    unsafe {
        let texture = ((view + VIEW_TEXTURE) as *const usize).read();
        if texture == 0 {
            return None;
        }
        let native = ((texture + TEXTURE_NATIVE) as *const *mut c_void).read();
        (!native.is_null()).then(|| (native, ((texture + TEXTURE_SIZE) as *const [u16; 2]).read()))
    }
}

/// The buffer of the copies into a larger target, booked at the first of them.
/// One for the process: the lists that use it run one after the other.
fn through() -> *mut c_void {
    static BUFFER: OnceLock<usize> = OnceLock::new();
    let plan = BufferPlan { size: THROUGH_BYTES, stride: 0, flags: BufferFlags::default(), purpose: Purpose::GpuOnly };
    let book = || Ok(crate::device::owner().ok_or(NO_OWNER)?.book().create(Plan::Buffer(plan))?.1.resource);
    *BUFFER.get_or_init(|| book().unwrap_or_else(|refusal| enginehook_contract::refusal::stop(SEAM, refusal))) as *mut c_void
}

/// The copy a call's arguments name; `through` gives the buffer when the
/// target is not the source's size.
///
/// # Safety
/// As [`native`], for both views.
unsafe fn named(views: [usize; 2], size: [u32; 3], masked: u8, mask: u8, through: impl FnOnce() -> *mut c_void) -> Option<DepthCopy> {
    let [width, height, slices] = size;
    // SAFETY: by contract.
    let ((source, _), (target, at)) = unsafe { (native(views[0])?, native(views[1])?) };
    let through = if at.map(u32::from) == [width, height] { std::ptr::null_mut() } else { through() };
    Some(DepthCopy { source, target, width, height, slices, mask: (masked != 0).then_some(mask), through })
}

fn run(title: &AtomicUsize, context: u64, views: [usize; 2], size: [u32; 3], masked: u8, mask: u8) -> u64 {
    // SAFETY: the title passes its two live views.
    let Some(copy) = (unsafe { named(views, size, masked, mask, through) }) else {
        enginehook_contract::refusal::stop(SEAM, UNBUILT);
    };
    // SAFETY: the original call target, stored before the call was redirected.
    let title = match title.load(Ordering::Acquire) {
        0 => enginehook_contract::refusal::stop(SEAM, UNRESOLVED),
        // SAFETY: as above.
        at => unsafe { std::mem::transmute::<usize, Copy>(at) },
    };
    with(copy, || title(context, views[0], views[1], size[0], size[1], size[2], masked, mask))
}

/// The call of an engine function, on the caller's context.
extern "system" fn direct(context: u64, source: usize, target: usize, w: u32, h: u32, slices: u32, masked: u8, mask: u8) -> u64 {
    run(&DIRECT, context, [source, target], [w, h, slices], masked, mask)
}

/// The call of an engine function, from the queued callback.
extern "system" fn deferred(context: u64, source: usize, target: usize, w: u32, h: u32, slices: u32, masked: u8, mask: u8) -> u64 {
    run(&DEFERRED, context, [source, target], [w, h, slices], masked, mask)
}
