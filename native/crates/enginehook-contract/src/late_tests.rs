use super::*;

#[test]
fn nothing_is_late_before_ten_frames() {
    assert_eq!(usual(&mut [8_000; 9]), 0);
    assert!(!is_late(900_000, 0));
}

#[test]
fn one_missed_refresh_is_late_at_every_cap_and_jitter_is_not() {
    for fps in [30, 60, 120, 144] {
        let refresh = 1_000_000 / fps;
        let usual = usual(&mut [refresh; BEFORE]);
        assert_eq!(usual, refresh);
        assert!(!is_late(refresh, usual) && !is_late(refresh * 14 / 10, usual), "{fps}");
        assert!(is_late(refresh * 19 / 10, usual), "{fps}");
    }
}

#[test]
fn a_few_long_frames_do_not_move_the_usual() {
    let mut walls = [14_000; BEFORE];
    walls[..20].fill(90_000);
    assert_eq!(usual(&mut walls), 14_000);
}
