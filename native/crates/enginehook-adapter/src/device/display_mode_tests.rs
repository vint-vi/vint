//! The display-mode answer: store decoding, the 120 Hz test, the refresh
//! word, and (on a machine with a monitor) the real output.

use super::*;

#[test]
fn the_engine_stores_reach_the_row_fields() {
    let flag = [0xc6, 0x05, 0xa2, 0xc9, 0x18, 0x05, 0x00];
    let refresh = [0x48, 0x89, 0x0d, 0x9e, 0x1a, 0x4c, 0x08];
    assert_eq!(rip_store_target(0x2481cb7, &flag, FLAG_STORE.0, FLAG_STORE.1), Some(0x760e660));
    assert_eq!(rip_store_target(0x2481e2f, &refresh, REFRESH_STORE.0, REFRESH_STORE.1), Some(0xa9438d4));
    assert_eq!(rip_store_target(0x2481e2f, &refresh, FLAG_STORE.0, FLAG_STORE.1), None, "another opcode");
    assert_eq!(rip_store_target(0x2481cb7, &flag[..6], FLAG_STORE.0, FLAG_STORE.1), None, "short");
}

#[test]
fn capable_means_a_mode_of_at_least_120_hz() {
    assert!(!capable([(60, 1), (60000, 1001), (100, 1)]));
    assert!(capable([(60, 1), (120000, 1001)]), "119.88 Hz");
    assert!(capable([(144, 1)]));
    assert!(!capable([(240, 0)]), "a zero denominator is no rate");
    assert!(!capable([]));
}

#[test]
fn the_refresh_word_is_numerator_low_denominator_high() {
    assert_eq!(refresh_word(120, 1), 0x1_0000_0078, "the console's own 120 Hz value");
    assert_eq!(refresh_word(60, 1), 0x1_0000_003C);
}

/// The real output of a desktop window on this machine.
#[test]
#[ignore = "needs a monitor"]
fn a_desktop_window_has_an_output_with_a_rate() {
    use windows::Win32::UI::WindowsAndMessaging::GetDesktopWindow;
    // SAFETY: a query with no arguments.
    let hwnd = unsafe { GetDesktopWindow() }.0 as usize;
    let answer = output_answer(hwnd).unwrap_or_else(|(r, d)| panic!("{r} {d:#x}"));
    eprintln!("{answer:?}");
    assert!(answer.hz > 1 && answer.highest_hz >= answer.hz);
    assert_eq!(answer.capable, answer.highest_hz >= 120);
}
