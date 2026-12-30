//! Seam `policy/photo-delete`: tells who asked for a phone photo to leave the
//! gallery.
//!
//! The title has one request for it, made by the player's confirmation in the
//! gallery and by the camera when it makes room for a new photo. The two
//! differ only in the script functions the thread is in, which the title
//! keeps in the thread's TLS block. The hook stands in for the two calls that
//! queue the request, reads that list, lets the title's own call through and
//! tells the listener when the request was queued and is the player's. In
//! every other case nobody is told, and the picture file stays.

mod install;
#[cfg(test)]
mod tests;

use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};

use enginehook_contract::refusal::{Refusal, stop};
use enginehook_seam::title_tls;

pub use install::{audit, install};

/// Seam of the photo deletion.
pub const SEAM: &str = "policy/photo-delete";

const UNRESOLVED: Refusal = Refusal::new("photo-delete-hook-without-install");

/// A script function: its program's name hash and its code offset.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Frame {
    pub(crate) script: u32,
    pub(crate) function: u32,
}

/// How many functions the player's request is told by, the innermost first.
pub(crate) const FRAMES: usize = 3;

/// Where the title keeps a thread's script calls, and the calls of the
/// player's request (`sites/photo-delete-callers.toml`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Callers {
    pub(crate) entries: usize,
    pub(crate) depth: usize,
    pub(crate) beyond: usize,
    pub(crate) limit: usize,
    pub(crate) player: [Frame; FRAMES],
}

/// Who asked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Asked {
    /// The player, in the gallery.
    Player,
    /// Not a thread of the title's.
    NoTitleThread,
    /// More script calls than the title's list holds: the innermost are not in it.
    TooDeep,
    /// Fewer calls than the player's request has, or a count out of the list.
    Short,
    /// Other functions: the camera's room for a new photo, or anything else.
    Other,
}

impl Asked {
    fn name(self) -> &'static str {
        match self {
            Asked::Player => "the player",
            Asked::NoTitleThread => "no thread of the title's",
            Asked::TooDeep => "more script calls than the title lists",
            Asked::Short => "fewer script calls than the player's request has",
            Asked::Other => "the game itself",
        }
    }
}

/// The innermost script functions of the thread whose TLS block is `tls`,
/// the innermost first, and who that makes the asker.
///
/// # Safety
/// `tls` is 0 or a live title TLS block of this thread.
pub(crate) unsafe fn asked(tls: usize, callers: &Callers) -> (Asked, [Frame; FRAMES]) {
    let mut inner = [Frame { script: 0, function: 0 }; FRAMES];
    if tls == 0 {
        return (Asked::NoTitleThread, inner);
    }
    // SAFETY: by contract; both counts lie inside the block.
    let (depth, beyond) = unsafe { (((tls + callers.depth) as *const i32).read(), ((tls + callers.beyond) as *const i32).read()) };
    if beyond != 0 {
        return (Asked::TooDeep, inner);
    }
    let Some(depth) = usize::try_from(depth).ok().filter(|depth| (FRAMES..=callers.limit).contains(depth)) else {
        return (Asked::Short, inner);
    };
    for (back, frame) in inner.iter_mut().enumerate() {
        let at = (tls + callers.entries + 8 * (depth - 1 - back)) as *const u32;
        // SAFETY: an entry in use, inside the block.
        *frame = unsafe { Frame { script: at.read(), function: at.add(1).read() } };
    }
    (if inner == callers.player { Asked::Player } else { Asked::Other }, inner)
}

/// Told the number and the kind of a save of a photo the player took out of
/// the gallery. Called on a thread of the title's: it must return at once.
pub type Listener = fn(u32, u32);

static LISTENER: OnceLock<Listener> = OnceLock::new();
static CALLERS: OnceLock<Callers> = OnceLock::new();
/// The function the two calls named, set by `install`.
static QUEUE: AtomicUsize = AtomicUsize::new(0);

/// Who hears of the player's deletions. Without one, or with a second one,
/// nothing changes.
pub fn tell(listener: Listener) -> bool {
    LISTENER.set(listener).is_ok()
}

/// `id` is the photo's number and its kind; `out` gets them back, or -1 and 0
/// when the request was not queued.
type Queue = unsafe extern "system" fn(*mut [i32; 2], *const [u32; 2], u8) -> u64;

unsafe extern "system" fn queue_delete(out: *mut [i32; 2], id: *const [u32; 2], keep: u8) -> u64 {
    let (queue, Some(callers)) = (QUEUE.load(Ordering::Acquire), CALLERS.get()) else { stop(SEAM, UNRESOLVED) };
    if queue == 0 {
        stop(SEAM, UNRESOLVED);
    }
    // SAFETY: the caller's id, two numbers on its stack.
    let [number, kind] = unsafe { id.read() };
    // SAFETY: this thread's own block, or 0.
    let (who, inner) = unsafe { asked(title_tls::block(), callers) };
    // SAFETY: `install` stored the function the calls named, of this
    // signature; the title's own arguments.
    let answer = unsafe { std::mem::transmute::<usize, Queue>(queue)(out, id, keep) };
    // SAFETY: the caller's answer, which the call just wrote.
    let queued = unsafe { (*out)[0] } != -1;
    let calls = format_args!("{:08x}:{:x} {:08x}:{:x} {:08x}:{:x}", inner[0].script, inner[0].function, inner[1].script, inner[1].function, inner[2].script, inner[2].function);
    tracing::info!(number, kind = format_args!("{kind:#x}"), queued, asked_by = who.name(), %calls, "photos: a photo leaves the gallery");
    if queued && who == Asked::Player && let Some(listener) = LISTENER.get() {
        listener(number, kind);
    }
    answer
}
