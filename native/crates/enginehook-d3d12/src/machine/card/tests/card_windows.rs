//! The windows' lines and limits, and that the kernel answers here; no device.

use super::*;

const GIB: u64 = 1 << 30;

fn window(id: u32, committed: u64, limit: u64) -> Window {
    Window { id, limit, committed, own: committed / 2, evicted: 0 }
}

#[test]
fn the_line_names_every_window_and_the_resets_since_the_start() {
    let card = Card { windows: vec![window(1, GIB, 16 * GIB), window(2, 2 * GIB, 2 * GIB)], resets: 5, ..Card::default() };
    assert_eq!(
        text(&card, Some(4)),
        "card windows onto system memory: #1 1.00 of 16.00 GiB (game 0.50); #2 2.00 of 2.00 GiB (game 1.00); \
         card not responding (TDR) since the start: 1"
    );
    assert_eq!(text(&Card::default(), None), "card windows onto system memory: none");
}

#[test]
fn the_fullest_window_is_the_one_with_the_largest_share() {
    let card = Card { windows: vec![window(1, 6 * GIB, 16 * GIB), window(2, GIB, 2 * GIB)], ..Card::default() };
    assert_eq!(card.fullest().map(|w| w.id), Some(2), "not the one with the most bytes");
    assert_eq!(Card::default().fullest(), None);
}

#[test]
fn nine_tenths_is_nearly_full() {
    assert!(window(2, 9 * GIB, 10 * GIB).nearly_full());
    assert!(!window(2, 9 * GIB - 1, 10 * GIB).nearly_full());
    assert!(!window(2, GIB, 0).nearly_full(), "a window without a size is no answer");
}

#[test]
fn the_places_split_the_allocations_by_choice() {
    let mut choices = [(0, 0); 5];
    (choices[1], choices[2]) = ((95, 582 << 20), (1646, 1640 << 20));
    let outside = Held { bytes: 2222 << 20, choices };
    let held = vec![Held { bytes: 3 << 20, choices: [(3, 3 << 20), (0, 0), (0, 0), (0, 0), (0, 0)] }];
    let card = Card { windows: vec![window(1, GIB, 2 * GIB)], held, outside, ..Card::default() };
    assert_eq!(
        places(&card),
        "allocations through no window 2222 MiB, 95 of 582 MiB as choice 2, 1646 of 1640 MiB as choice 3; \
         in window #1 3 MiB, 3 of 3 MiB as choice 1"
    );
}

/// The kernel's counters of the adapters of this PC: what Task Manager reads.
/// No device is made and no work is given to a card.
#[test]
fn the_kernel_answers_for_an_adapter() {
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, IDXGIFactory6};
    // SAFETY: plain creation and queries.
    let factory: IDXGIFactory6 = unsafe { CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)) }.expect("DXGI");
    for at in 0.. {
        // SAFETY: as above.
        let Ok(adapter) = (unsafe { factory.EnumAdapters1(at) }) else { break }; // card-check: allow(reads the kernel counters, makes no device)
        // SAFETY: as above.
        let desc = unsafe { adapter.GetDesc1() }.expect("a description");
        let start = std::time::Instant::now();
        let card = read(desc.AdapterLuid);
        let took = start.elapsed();
        let said = card.as_ref().map_or("no answer".into(), |c| format!("{} {}", text(c, Some(0)), places(c)));
        eprintln!("vendor={:04x} device={:04x} {took:?} {said}", desc.VendorId, desc.DeviceId);
    }
    assert_eq!(read(LUID { LowPart: 1, HighPart: -1 }), None, "no such adapter");
}
