//! The view record and its cost.

use super::*;

const OPS: u64 = 1_000_000;

/// Ignored micro-benchmark: 1M view notes on one thread, then on 8 threads
/// at once (the title's descriptor workers), ns per note.
#[test]
#[ignore = "benchmark"]
fn bench_view_note() {
    let start = std::time::Instant::now();
    for i in 0..OPS {
        view(ViewKind::Srv, std::hint::black_box(i as usize), 28, 4);
    }
    eprintln!("removal::view 1 thread: {:.2} ns/op", start.elapsed().as_nanos() as f64 / OPS as f64);
    let start = std::time::Instant::now();
    std::thread::scope(|scope| {
        for t in 0..8u64 {
            scope.spawn(move || {
                for i in 0..OPS {
                    view(ViewKind::Uav, std::hint::black_box((t << 32 | i) as usize), 28, 4);
                }
            });
        }
    });
    eprintln!("removal::view 8 threads: {:.2} ns/op/thread", start.elapsed().as_nanos() as f64 / OPS as f64);
}

#[test]
fn a_thread_keeps_its_own_last_view_and_count() {
    let other = std::thread::spawn(|| {
        view(ViewKind::Rtv, 0xAAAA, 10, 4);
        RECORD.get()
    })
    .join()
    .expect("thread");
    view(ViewKind::Cbv, 0xBEEF, 0, 0);
    view(ViewKind::Srv, 0xCAFE, 28, 4);
    let mine = RECORD.get();
    // Past `VIEW_RECORDS` creating threads in this test process, the last
    // record is shared and its contents are any thread's.
    if mine == VIEW_RECORDS - 1 || other == VIEW_RECORDS - 1 {
        return;
    }
    assert_ne!(mine, other, "each thread writes its own record");
    let record = &RECORDS[mine];
    assert_eq!(record.target.load(Ordering::Relaxed), 0xCAFE);
    let shape = record.shape.load(Ordering::Relaxed);
    assert_eq!((ViewKind::name(shape >> 48), shape & 0xFFFF_FFFF, (shape >> 32) & 0xFFFF), ("srv", 28, 4));
    assert!(record.views.load(Ordering::Relaxed) >= 2);
    assert_eq!(RECORDS[other].target.load(Ordering::Relaxed), 0xAAAA);
}

#[test]
fn a_removed_device_is_asked_until_it_gives_its_reason() {
    let none = std::time::Duration::ZERO;
    let mut asked = 0;
    let late = || {
        asked += 1;
        if asked == 4 { -5 } else { 0 }
    };
    assert_eq!(settle(late, 10, none), -5);
    assert_eq!(asked, 4, "no question after the answer");
    let mut asked = 0;
    let silent = || {
        asked += 1;
        0
    };
    assert_eq!(settle(silent, 10, none), 0);
    assert_eq!(asked, 10, "the asking ends");
}

#[test]
fn a_removal_without_a_reason_is_still_said() {
    assert_eq!(reason_text(0), "none-given (every fence reads as removed)");
    assert!(reason_text(0x887A_0006_u32 as i32).starts_with("0x887a0006:"));
}

#[test]
fn thousands_of_reads_leave_a_handful_of_lines() {
    let reads = Tenfold(AtomicU64::new(0));
    let told: Vec<u64> = (0..3_313).filter_map(|_| reads.note()).collect();
    assert_eq!(told, [1, 10, 100, 1_000]);
}

#[test]
fn a_device_state_is_said_with_its_number() {
    assert_eq!(state_text(Some(5)), "device state 5 (out of memory)");
    assert_eq!(state_text(Some(42)), "device state 42 (a number without a name)");
    assert_eq!(state_text(None), "device state: this runtime does not tell it");
}

#[test]
fn only_a_lost_device_stops_a_present() {
    use windows::Win32::Foundation::{DXGI_STATUS_MODE_CHANGED, DXGI_STATUS_OCCLUDED, E_INVALIDARG, S_OK};
    use windows::Win32::Graphics::Dxgi::{
        DXGI_ERROR_DEVICE_HUNG, DXGI_ERROR_DEVICE_REMOVED, DXGI_ERROR_DEVICE_RESET,
        DXGI_ERROR_DRIVER_INTERNAL_ERROR, DXGI_ERROR_INVALID_CALL,
    };
    for code in [DXGI_ERROR_DEVICE_REMOVED, DXGI_ERROR_DEVICE_HUNG, DXGI_ERROR_DEVICE_RESET, DXGI_ERROR_DRIVER_INTERNAL_ERROR] {
        assert!(present_lost(code), "{code:?}");
    }
    for code in [S_OK, DXGI_STATUS_OCCLUDED, DXGI_STATUS_MODE_CHANGED, DXGI_ERROR_INVALID_CALL, E_INVALIDARG] {
        assert!(!present_lost(code), "{code:?}");
    }
}
