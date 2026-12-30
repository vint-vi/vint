//! Seams `create/page-pool`, `policy/placement-route` and
//! `policy/streaming-budget`: the title runs with no paged GPU memory pool.
//!
//! Three engine decisions are answered at their own site:
//!
//! - boot's "build the pool?" test never takes its branch (the pool is not
//!   created);
//! - the placement predicate answers "direct" to all of its callers;
//! - the two getters the streaming admission cap reads answer the real GPU
//!   budget (the OS budget less the margin) and the process's local video
//!   memory usage, read from the gauge the backend publishes
//!   ([`enginehook_core::budget::GAUGE`]).
//!
//! The functions that would only run with a pool are patched at their entry
//! with a tripwire: reaching one is a named refusal and `STRICT STOP`.
//! There is no fallback and no default number.

mod install;
#[cfg(test)]
mod tests;

use enginehook_contract::refusal::Refusal;
use enginehook_core::budget::{GAUGE, Gauge};
use enginehook_telemetry::count;

pub use install::{install, install_table};
pub use install::audit;

/// Seam of the boot test and the pool-init tripwire.
pub const SEAM_POOL: &str = "create/page-pool";
/// Seam of the placement predicate and the page-in tripwires.
pub const SEAM_ROUTE: &str = "policy/placement-route";
/// Seam of the budget getters.
pub const SEAM_BUDGET: &str = "policy/streaming-budget";
/// Seam of the DStorage arena tripwire.
pub const SEAM_ARENA: &str = "create/dstorage-arena";

enginehook_telemetry::counters! {
    pub BUDGET_QUERIES = "page-pool/budget-queries";
    pub USED_QUERIES = "page-pool/used-queries";
    pub USED_CLAMPED = "page-pool/used-clamped";
}

/// The gauge was not published yet: no default number is invented.
const BUDGET_UNAVAILABLE: Refusal = Refusal::new("budget-unavailable");
/// The pool initialiser ran although the pool is never created.
pub const POOL_INIT_REACHED: Refusal = Refusal::new("page-pool-reached");
/// A page-in enqueue ran although every placement answers "direct".
pub const ENQUEUE_REACHED: Refusal = Refusal::new("page-in-enqueue-reached");
/// The DStorage arena (`+0x268` users) was asked for a block: it carves from
/// the page pool, which does not exist, so it would answer a silent null.
pub const ARENA_UNPORTED: Refusal = Refusal::new("dstorage-arena-unported");

/// The tripwires by their `tripwire` field in the site rows: the refusal and
/// the seam each one reports.
///
/// Index 2 (the arena) also reports its caller ([`arena_tripwire`]).
pub const TRIPWIRES: [(&str, Refusal); 3] =
    [(SEAM_POOL, POOL_INIT_REACHED), (SEAM_ROUTE, ENQUEUE_REACHED), (SEAM_ARENA, ARENA_UNPORTED)];

/// The title image base, recorded at install: the arena stop names its
/// caller as an RVA.
pub(crate) static IMAGE_BASE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// A published budget, or the refusal. 0 means the backend has not
/// published yet (it publishes once at backend creation, then per frame).
pub fn published_budget(budget: u64) -> Result<u64, Refusal> {
    if budget == 0 {
        return Err(BUDGET_UNAVAILABLE);
    }
    Ok(budget)
}

/// The usage the engine's cap sees: only meaningful once the budget is
/// published, so an unpublished gauge refuses here too.
///
/// Never above the budget: the engine computes `size - used` unsigned, and its
/// own pool's `used` never exceeded its size. Over-subscription
/// (`used > budget`, e.g. other processes shrinking the DXGI budget) answers
/// `budget` (no headroom), never a wrapped ~2^64.
pub fn published_used(budget: u64, used: u64) -> Result<Used, Refusal> {
    published_budget(budget).map(|budget| Used { value: used.min(budget), clamped: used > budget })
}

/// [`published_used`]'s answer: the value the engine sees and whether it was
/// clamped to the budget.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Used {
    pub value: u64,
    pub clamped: bool,
}

/// The bytes the process may keep resident in local video memory.
pub extern "system" fn budget_size() -> u64 {
    size_of_gauge(&GAUGE)
}

fn size_of_gauge(gauge: &Gauge) -> u64 {
    match published_budget(gauge.budget()) {
        Ok(budget) => {
            count!(BUDGET_QUERIES);
            budget
        }
        Err(refusal) => stop_budget(refusal, "size", gauge.budget(), 0),
    }
}

/// The bytes the process holds in local video memory (OS `CurrentUsage`, moved
/// by the allocator's heap growth between two OS readings), less the free room
/// in the heaps its next textures go to
/// ([`enginehook_core::budget::Gauge::title_used`]).
pub extern "system" fn budget_used() -> u64 {
    used_of_gauge(&GAUGE)
}

fn used_of_gauge(gauge: &Gauge) -> u64 {
    match published_used(gauge.budget(), gauge.title_used()) {
        Ok(used) => {
            count!(USED_QUERIES);
            if used.clamped {
                count!(USED_CLAMPED);
            }
            used.value
        }
        Err(refusal) => stop_budget(refusal, "used", gauge.budget(), gauge.used()),
    }
}

/// The budget stop with the query, the gauge values it was asked over and
/// the title chain from here.
#[cold]
#[inline(never)]
fn stop_budget(refusal: Refusal, query: &'static str, budget: u64, used: u64) -> ! {
    use enginehook_contract::refusal::{Value, hex, stop_with};
    let frames = enginehook_seam::stack::title_chain_here(8);
    stop_with(
        SEAM_BUDGET,
        refusal,
        &[
            ("query", Value::Name(query)),
            ("budget", hex(budget)),
            ("used", hex(used)),
            ("title_frames", Value::Show(&frames)),
        ],
    )
}

/// The arena entry tripwire. Entered by the entry's jump with the caller's
/// return address at `[rsp]` (the arena is reached by tail jumps from its
/// vtable slots, so that is the engine site that asked the arena) and the
/// request record in `rdx`: hands both to [`arena_stop`], the stack as at a
/// call entry.
#[unsafe(naked)]
pub extern "system" fn arena_tripwire() -> ! {
    core::arch::naked_asm!("mov rcx, [rsp]", "jmp {stop}", stop = sym arena_stop)
}

/// Byte 0 the count of class-A entries, byte 1 the count of class-B entries,
/// then 24-byte entries from `+0x18` whose size is at entry `+8` (record
/// `+0x20 + 24 * i`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ArenaRequest {
    pub class_a: u8,
    pub class_b: u8,
    /// The first entries' sizes (at most four; 0 past the count).
    pub sizes: [u64; 4],
}

impl ArenaRequest {
    /// Reads the record.
    ///
    /// # Safety
    /// `record` is the engine's live request record (on the asking stack).
    pub unsafe fn read(record: *const u8) -> ArenaRequest {
        // SAFETY: by this function's contract; the engine reads the same bytes.
        unsafe {
            let class_a = record.read();
            let class_b = record.add(1).read();
            let count = (usize::from(class_a) + usize::from(class_b)).min(4);
            let mut sizes = [0; 4];
            for (i, size) in sizes.iter_mut().enumerate().take(count) {
                *size = record.add(0x20 + 24 * i).cast::<u64>().read_unaligned();
            }
            ArenaRequest { class_a, class_b, sizes }
        }
    }
}

/// [`ARENA_UNPORTED`] with the asking site and its request (the `extern`
/// face of [`arena_refusal`]).
pub extern "system" fn arena_stop(return_address: usize, record: *const u8) -> ! {
    // SAFETY: `rdx` at the arena entry, the engine's request record.
    let request = (!record.is_null()).then(|| unsafe { ArenaRequest::read(record) });
    arena_refusal(return_address, request)
}

/// The arena stop line: `caller_rva` is the return address minus the image base;
/// the request's class counts and sizes; `title_frames` the engine chain
/// above it (this stop may not be the one that prints the backtrace).
#[track_caller]
pub fn arena_refusal(return_address: usize, request: Option<ArenaRequest>) -> ! {
    use enginehook_contract::refusal::{Value, hex};
    let base = IMAGE_BASE.load(std::sync::atomic::Ordering::Relaxed);
    let frames = enginehook_seam::stack::title_chain_here(8);
    let request = request.map_or_else(
        || "-".to_owned(),
        |r| format!("a={} b={} sizes={:#x},{:#x},{:#x},{:#x}", r.class_a, r.class_b, r.sizes[0], r.sizes[1], r.sizes[2], r.sizes[3]),
    );
    enginehook_contract::refusal::stop_with(
        SEAM_ARENA,
        ARENA_UNPORTED,
        &[
            ("caller_rva", hex(return_address.wrapping_sub(base) as u64)),
            ("return_address", hex(return_address as u64)),
            ("request", Value::Show(&request)),
            ("title_frames", Value::Show(&frames)),
        ],
    )
}

/// The entry tripwire `N` (index into [`TRIPWIRES`]): stops by name.
pub extern "system" fn tripwire<const N: usize>() -> ! {
    let (seam, refusal) = TRIPWIRES[N];
    let frames = enginehook_seam::stack::title_chain_here(8);
    enginehook_contract::refusal::stop_with(
        seam,
        refusal,
        &[
            ("tripwire", enginehook_contract::refusal::Value::U(N as u64)),
            ("title_frames", enginehook_contract::refusal::Value::Show(&frames)),
        ],
    )
}
