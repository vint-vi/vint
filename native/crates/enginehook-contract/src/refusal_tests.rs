use super::*;
use std::cell::Cell;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Counts allocations made by the current thread, so a test measures only its
/// own path.
struct Counting;

thread_local! {
    static ALLOCS: Cell<usize> = const { Cell::new(0) };
}
static ANY: AtomicUsize = AtomicUsize::new(0);

// SAFETY: every call is passed to the system allocator unchanged; this type only
// counts.
unsafe impl std::alloc::GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: std::alloc::Layout) -> *mut u8 {
        let _ = ALLOCS.try_with(|n| n.set(n.get() + 1));
        ANY.fetch_add(1, Ordering::Relaxed);
        // SAFETY: the call is forwarded to the system allocator with the layout the caller gave.
        unsafe { std::alloc::System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: std::alloc::Layout) {
        // SAFETY: the pointer and layout came from `alloc` above, which is the system allocator.
        unsafe { std::alloc::System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static COUNTING: Counting = Counting;

fn allocs() -> usize {
    ALLOCS.with(Cell::get)
}

const SHAPE: Refusal = Refusal::new("test-shape");

/// The shape of every guarded call site: the fields are written in the cold
/// arm only.
#[inline(never)]
fn guarded(code: i32, slot: usize) -> u32 {
    if code < 0 {
        stop_with("test/seam", SHAPE, &[("slot", hex(slot as u64)), ("hr", hresult(code))]);
    }
    code as u32 + 1
}

#[test]
fn the_success_path_allocates_nothing() {
    let before = allocs();
    let mut sum = 0;
    for i in 0..1000 {
        sum += guarded(std::hint::black_box(i), 0x2b0);
    }
    assert!(sum > 0);
    assert_eq!(allocs(), before, "a guarded stop costs no allocation until it fires");
}

#[test]
fn the_stop_line_carries_its_context() {
    let stopped = std::panic::catch_unwind(|| guarded(0x8007_0057_u32 as i32, 0x2b0)).unwrap_err();
    let text = stopped.downcast_ref::<String>().cloned().unwrap_or_default();
    assert!(
        text.starts_with("STRICT STOP seam=test/seam refusal=test-shape slot=0x2b0 hr=0x80070057:E_INVALIDARG at="),
        "{text}"
    );
    assert!(text.contains("refusal_tests.rs:"), "the caller's place: {text}");
}

#[test]
fn values_format_by_kind() {
    let error: &dyn fmt::Display = &"pipeline: host call \"failed\"";
    let fields: [Field<'_>; 6] = [
        ("n", 7u32.into()),
        ("i", (-3i32).into()),
        ("name", "pso-create".into()),
        ("ok", false.into()),
        ("error", error.into()),
        ("hr", hresult(0x887A_0005_u32 as i32)),
    ];
    let at = std::panic::Location::caller();
    let line = line("s", SHAPE, &fields, at);
    assert!(line.contains(
        " n=7 i=-3 name=pso-create ok=false error=\"pipeline: host call 'failed'\" hr=0x887a0005:DXGI_ERROR_DEVICE_REMOVED at="
    ), "{line}");
    assert_eq!(hresult_name(0x1234), "unnamed");
}

/// `debug!`/`trace!` are compiled out of the product build: the arguments are
/// never evaluated there.
#[test]
fn debug_and_trace_follow_the_build() {
    let evaluated = Cell::new(0);
    let touch = || {
        evaluated.set(evaluated.get() + 1);
        1
    };
    crate::debug!(value = touch(), "debug line");
    crate::trace!("trace line {}", touch());
    if !crate::log::DIAGNOSTICS {
        assert_eq!(evaluated.get(), 0, "the product build never evaluates a debug line");
    }
}

#[test]
fn only_hex_fields_that_can_be_addresses_reach_the_memory_report() {
    let fields: [Field<'_>; 4] =
        [("rec", hex(0x1d2f_3a40_0010u64)), ("slot", 3u32.into()), ("flags", hex(0x20u64)), ("req", hex(0x7ff6_0000u64))];
    assert_eq!(addresses(&fields), vec![("rec", 0x1d2f_3a40_0010), ("req", 0x7ff6_0000)]);
}
